# Audit: Phase B3 — Viewport Background Options (GUI Quick-Switcher, Inspector Sync & Default Settings) (2026-12-02)

- **Severity:** `P3` (Low — resolved; `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `PROCESS` / `BUG` (resolved)

---

## 1. Scope

- **Plan Reference**: [`roadmap/post-v5-9-viewport-background-options-plan.md`](../roadmap/post-v5-9-viewport-background-options-plan.md) — **Phase B3 (`DONE`)**.
- **Inspected Files (`tessel-app`)**:
  - `crates/tessel-app/src/settings.rs` (`DefaultStudioBgPreset`, `DefaultViewportBackground`, `AppSettings.default_viewport_background`, `AppSettings::apply_default_environment`, `default_viewport_background_roundtrip_and_apply`)
  - `crates/tessel-app/src/ui/mod.rs` (`color_edit_srgb_f32`, `show_background_controls`)
  - `crates/tessel-app/src/ui/viewport.rs` (`show_viewport_hud` `BG` quick-switcher `menu_button` popover)
  - `crates/tessel-app/src/ui/inspector.rs` (Environment section synced to `show_background_controls`)
  - `crates/tessel-app/src/ui/settings_dialog.rs` (`Default Viewport Background (New Scene)` controls inside `ScrollArea::vertical()`, persisted on Save)
  - `crates/tessel-app/src/app.rs` (`StudioState::default()`, `new_tab`, `QuickStartAction::NewCharacter`, and `pending_new_project`)
- **Out of scope**:
  - **Phases `B2` (MCP `viewport_set_background` & `scene_set_environment` extension) and `B4` (Cross-crate Parity & Regression Suite)** — remain `PENDING` in [`roadmap/post-v5-9-viewport-background-options-plan.md`](../roadmap/post-v5-9-viewport-background-options-plan.md).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `DefaultStudioBgPreset`, `DefaultViewportBackground`, `AppSettings.default_viewport_background` (`#[serde(default)]`), and `AppSettings::apply_default_environment` support legacy `settings.json` backward-compat and produce validated `EnvironmentSettings` | `crates/tessel-app/src/settings.rs:98-163, 178-179, 289-291, 799-841` (`default_viewport_background_roundtrip_and_apply`) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (`tessel-app`: `116 passed`) |
| Shared `color_edit_srgb_f32` and `show_background_controls` handle `Solid`/`Gradient`/`Checkerboard`/`Sky` modes, Sky presets (`Pagi`/`Siang`/`Sore`/`Senja`/`Malam`/`Custom` + `Sky Horizon`/`Zenith`/`Sun Glow`), and Studio presets (`Dark Studio`/`Slate`/`Neutral Gray`/`Washi Paper` + Primary/Secondary color pickers) through undoable `Command::SetEnvironmentSettings` via `exec_history` / `commit_debounced_command` | `crates/tessel-app/src/ui/mod.rs:128-311` | `VERIFIED_IN_SCOPE` | `cargo clippy --workspace --all-targets -- -D warnings` + `cargo test --workspace` (`tessel-app`: `116 passed`) |
| Viewport HUD includes a `BG` quick-switcher `menu_button` popover with mode-accurate hover tooltip (excluding `Sky` in `AppMode::Pixel`) | `crates/tessel-app/src/ui/viewport.rs:1733-1760` (`show_viewport_hud`) | `VERIFIED_IN_SCOPE` | `cargo clippy --workspace --all-targets -- -D warnings` |
| Inspector Environment section delegates background controls to `show_background_controls` and avoids duplicating Sky Horizon/Zenith controls when `Sky` mode is active in non-Pixel modes | `crates/tessel-app/src/ui/inspector.rs:3970-3998` | `VERIFIED_IN_SCOPE` | `cargo clippy --workspace --all-targets -- -D warnings` |
| Settings dialog exposes `Default Viewport Background (New Scene)` controls inside `ScrollArea::vertical()` and persists `default_viewport_background` on Save | `crates/tessel-app/src/ui/settings_dialog.rs:335-398, 425-426` | `VERIFIED_IN_SCOPE` | `cargo clippy --workspace --all-targets -- -D warnings` |
| `apply_default_environment` runs across all new-scene entry points (`StudioState::default()`, `new_tab`, `QuickStartAction::NewCharacter`, and `pending_new_project`) | `crates/tessel-app/src/app.rs:1542, 2563, 2700, 3436` | `VERIFIED_IN_SCOPE` | `cargo clippy --workspace --all-targets -- -D warnings` |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |

---

## 3. Audit Findings & Resolution Summary

- **Initial / Residual Open Findings**: `0` open (`P3` scope calibration & duplicate-control/sRGB-picker hygiene resolved cleanly during B3 implementation):
  1. **`ui/mod.rs` + `ui/inspector.rs` (`BUG` / `ARCH_HYGIENE` — resolved)**: Extracted shared `color_edit_srgb_f32` (using `color_edit_button_srgb` to prevent double gamma encoding) and `show_background_controls` so Viewport HUD and Inspector stay 1:1 synchronized and route all mutations through `exec_history` / `commit_debounced_command` (`Command::SetEnvironmentSettings`).
  2. **`settings.rs` (`PROCESS` / Backward-Compat — resolved)**: Guarded `AppSettings.default_viewport_background` with `#[serde(default)]` and added unit test `default_viewport_background_roundtrip_and_apply` verifying roundtrip serialization, legacy `settings.json` compatibility, and `EnvironmentSettings::validated()` across all `DefaultStudioBgPreset::ALL`.
  3. **`knl-view` & Roadmap Calibration (`PROCESS` — resolved)**: Updated `.knowledges/roadmap/post-v5-9-viewport-background-options-plan.md` (`B3: DONE`), `.knowledges/README.md`, `.knowledges/roadmap/README.md`, `.knowledges/roadmap/tini-plan.md`, and `.knowledges/map.json`, and synchronized `knl-view sources sync`.

---

## 4. Validation Performed

All workspace verification gates passed after Phase B3 completion with zero errors and zero warnings:

1. `cargo fmt --check` -> **PASS** (exit `0`)
2. `cargo clippy --workspace --all-targets -- -D warnings` -> **PASS** (exit `0`, `0` warnings)
3. `cargo test --workspace` -> **PASS** (**443 passed, 0 failed, 0 ignored**):
   - `tessel-core`: `130 passed`
   - `tessel-render`: `31 passed` (`18` unit + `13` `gpu_smoke`)
   - `tessel-io`: `57 passed` (`56` unit + `1` `parser_fuzz_smoke`)
   - `tessel-ai`: `109 passed` (`105` unit + `3` `direct_ai_e2e` + `1` `mcp_http_fuzz_smoke`)
   - `tessel-app`: `116 passed`
4. `cargo tree -p tessel-core --depth 1` -> **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` — headless invariant preserved)

---

## 5. Tessel Pre-Merge Checklist

- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] All scene mutations go through `Command` (`Command::SetEnvironmentSettings`, undoable & deterministic).
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`443/443`), and `cargo tree -p tessel-core --depth 1` all pass; findings closed (`0` open).
