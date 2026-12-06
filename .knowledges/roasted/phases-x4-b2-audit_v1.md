# Audit: Phase X4 (Character Timeline via Command Bus) & Phase B2 (MCP Viewport Background) (2026-12-02)

- **Overall Status:** `CLOSED` (`3` findings `F-01`, `F-03`, `F-04` fixed & regression-tested; `F-02` verified clean)
- **Severity / Class Summary:** `F-01` (`P2 | BUG`), `F-03` (`P2 | BUG`), `F-04` (`P3 | DEBT`) — all `CLOSED`

---

## 1. Scope

- **Inspected**:
  - **Phase X4 (`tessel-core`, `tessel-app`)**:
    - `crates/tessel-core/src/scene/state.rs` (`SceneState::advance_animation_playback`)
    - `crates/tessel-core/src/command/bus/mod.rs` (`UndoDelta::RestoreAnimationPlayback`)
    - `crates/tessel-core/src/command/bus/character_cmd.rs` (`Command::SetAnimationPlaybackTime`)
    - `crates/tessel-core/src/command/bus/revert.rs` (`UndoDelta::RestoreAnimationPlayback::revert`)
    - `crates/tessel-core/src/command/bus/tests.rs`
    - `crates/tessel-app/src/input.rs` (`step_character_frame`, `rewind_character`, `toggle_character_playback`)
    - `crates/tessel-app/src/ui/timeline.rs` (`show_timeline`, `show_timeline_row1`, `show_timeline_canvas`, `dispatch_timeline_actions`)
    - `crates/tessel-app/src/ui/mod.rs` (`PendingDebounceEntry`, `commit_debounced_command`, `flush_debounced_commands`)
  - **Phase B2 (`tessel-ai`)**:
    - `crates/tessel-ai/src/tools/scene.rs` (`viewport_set_background`, extended `scene_set_environment`)
    - `crates/tessel-ai/src/tools/mod.rs` (`tool_definitions` = 207 unique tools, parity & B2 regression tests)
    - `crates/tessel-ai/src/translator/mod.rs` (`viewport_set_background` routing)
    - `crates/tessel-ai/src/translator/scene.rs` (`apply_environment_background_args`, `viewport_set_background`, `scene_set_environment`)
    - `crates/tessel-ai/src/mcp/mod.rs` (MCP instructions discoverability)
  - **Skills used**: `api-contracts-and-integrations`, `business-logic-and-input-validation`, `architecture-and-config-hygiene`, `data-integrity-and-lifecycle`.
- **Out of scope**:
  - `application-security-and-isolation` (`OUT_OF_SCOPE` — no new filesystem, network, auth, or secret boundaries introduced by X4/B2).
  - `evidence-led-concurrency-and-delivery`, `observability-and-audit-trail`, `performance-and-resource-efficiency`, `resilience-and-error-handling` (`OUT_OF_SCOPE` — synchronous pure scene commands and UI input handlers only).
  - `blender`, `browser-app-delivery`, `browser-game`, `game-3d-visuals`, `web3d` (`OUT_OF_SCOPE` — Pure Rust desktop studio).
  - Phase `B4` (`post-v5-9-viewport-background-options-plan.md` cross-crate serde/render verification suite) remains separate.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Zero direct `rig.playback_time`, `rig.playing`, or `rig.apply_active_animation()` mutations remain in `crates/tessel-app/src/` outside `#[cfg(test)]` | `grep -rn "playback_time\|apply_active_animation\|\.playing\s*=" crates/tessel-app/src/` | `VERIFIED_IN_SCOPE` | Re-run grep across `crates/tessel-app/src/` |
| `Command::SetAnimationPlaybackTime` uses lightweight `UndoDelta::RestoreAnimationPlayback` (O(bones)) and preserves manual unkeyed `bone.pose_local` on Undo/Redo | `crates/tessel-core/src/command/bus/character_cmd.rs:1170-1210`, `revert.rs:399-430`, `tests.rs::set_animation_playback_time_undo_redo_and_ephemeral_tick` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` |
| Ephemeral live playback tick (`SceneState::advance_animation_playback`) advances `playback_time` and sets `dirty_viewport = true` without bumping `revision` or polluting `HistoryStack` | `crates/tessel-core/src/scene/state.rs:1047-1071`, `tests.rs::set_animation_playback_time_undo_redo_and_ephemeral_tick` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-core` |
| Timeline playhead scrub drag collapses into 1 `HistoryStack` entry and preserves pre-drag manual unkeyed `bone.pose_local` via `UndoDelta` revert | `crates/tessel-app/src/ui/mod.rs:381-540`, `crates/tessel-app/src/ui/timeline.rs:1745-1770`, `timeline_scrub_and_jump_dispatch_through_command_bus` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-app` |
| `viewport_set_background` & extended `scene_set_environment` share `apply_environment_background_args`, maintain backward compatibility, and register 207 MCP / 202 Direct AI tools | `crates/tessel-ai/src/tools/scene.rs:289-340`, `translator/scene.rs:1281-1352, 2099-2216`, `tools/mod.rs:234-245, 1225-1380` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-ai` |
| `tessel-core` remains strictly headless (`glam`, `serde`, `thiserror` only) | `cargo tree -p tessel-core` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core` |

---

## 3. Findings

### `business-logic-and-input-validation`
- **F-01 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: In `crates/tessel-ai/src/translator/scene.rs` (`apply_environment_background_args`), applying a studio `preset` (`dark_studio`, `slate`, `neutral_gray`, `washi_paper`) while the scene was in `ViewportBackgroundMode::Sky` left `background_mode == Sky` and retained the stale `sky_preset` (e.g. `Sunset`) even though `sky_horizon_color`/`sky_zenith_color` were overwritten by the studio preset.
  - **Fix**: Reset `env.sky_preset = preset_env.sky_preset` and switch `env.background_mode = ViewportBackgroundMode::Solid` when `preset` is applied from `Sky` mode (still overridable if `sky_preset` or `mode: "sky"` is also explicitly passed in the same call). Added regression test in `crates/tessel-ai/src/tools/mod.rs`.

### `data-integrity-and-lifecycle`
- **F-03 (`PARTIAL` -> `CLOSED` | `Severity: P2 | Class: BUG`)**:
  - **Finding**: In `crates/tessel-app/src/ui/timeline.rs` (`dispatch_timeline_actions`), debounced playhead scrub drags originally restored via `Command::SetAnimationPlaybackTime`, which re-evaluated `apply_active_animation()` on drag stop and overwrote any manual unkeyed `bone.pose_local` edits before recording the `HistoryStack` entry.
  - **Fix**: Extended `PendingDebounceEntry` in `crates/tessel-app/src/ui/mod.rs` with `restore_delta: Option<tessel_core::UndoDelta>` so when `restore_cmd` returns `None`, the first `new_cmd.apply(scene)` delta is preserved and reverted on `drag_stopped` / `flush_debounced_commands`, restoring the exact pre-drag unkeyed bone poses before committing one single Undo entry. Added regression assertion in `timeline_scrub_and_jump_dispatch_through_command_bus`.

### `api-contracts-and-integrations`
- **F-04 (`PARTIAL` -> `CLOSED` | `Severity: P3 | Class: DEBT`)**:
  - **Finding**: `crates/tessel-ai/src/mcp/mod.rs` server instructions listed `viewport_set_shading_mode` and screenshot tools but omitted `viewport_set_background`.
  - **Fix**: Added `viewport_set_background` to MCP server instructions in `crates/tessel-ai/src/mcp/mod.rs:36`.

---

## 4. Validation Performed

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | Exit `0` (clean) |
| Static Analysis | `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (0 warnings/errors) |
| Unit & Integration Tests | `cargo test --workspace` | Exit `0` — **447 passed, 0 failed, 0 ignored** (`tessel-core`: 133, `tessel-app`: 117, `tessel-ai`: 109, `tessel-io`: 57, `tessel-render`: 31) |
| Headless Invariant | `cargo tree -p tessel-core` | Exit `0` — `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` only |

---

## 5. Assumptions and Remaining Risks

- **Live GUI interactive drag/blur**: Debounced scrub-drag collapse and manual-pose preservation are verified via `dispatch_timeline_actions` unit tests (`egui::Context::default()`), not live OS windowing pointer events. Impact: low; `egui::Response` drag lifecycle is already covered by existing debounced sliders (`commit_debounced_command`).
- **Phase B4 cross-crate verification**: Serde backward-compatibility and GPU render smoke tests for `ViewportBackgroundMode` remain tracked under Phase `B4` in `.knowledges/roadmap/post-v5-9-viewport-background-options-plan.md`.
