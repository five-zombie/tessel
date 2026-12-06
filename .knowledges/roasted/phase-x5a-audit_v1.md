# Audit: Phase X5a (`tessel-core` Minor Bug Fixes) (2026-12-02)

- **Severity**: `P3`
- **Class**: `BUG`
- **Status**: `CLOSED` (`445/445` tests passing)

## 1. Scope
Inspected:
- `crates/tessel-core/src/command/bus/pixel_cmd.rs` (`Command::AddPixelLayer`, `Command::AddPixelFrame`)
- `crates/tessel-core/src/command/bus/scene_cmd.rs` (`Command::ClearScene`)
- `crates/tessel-core/src/command/bus/character_cmd.rs` (`apply_rig_template`, `Command::ApplyBipedRig`, `Command::ApplyHumanoidRig`)
- `crates/tessel-core/src/command/bus/revert.rs` (`UndoDelta::Transaction`, `UndoDelta::RestoreCharacterRig`, `UndoDelta::RestoreSelectedBone`)
- `crates/tessel-core/src/command/bus/tests.rs` (`add_pixel_layer_succeeds_at_128_frames`, `clear_scene_and_apply_rig_templates_clear_and_restore_selected_bone`)
- Skills used: `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `architecture-and-config-hygiene`.

Out of scope:
- `X4` (Character Timeline via Command Bus across `tessel-core` & `tessel-app`) — tracked separately as `PENDING`.
- `tessel-render`, `tessel-io`, `tessel-ai`, `tessel-app` production code (not modified in X5a).

## 2. Evidence ledger
| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `AddPixelLayer` no longer blocks adding a layer when `canvas.frames.len() == 128`, while preserving the 32-layer-per-frame limit | `pixel_cmd.rs:183-218`, `tests.rs:1511-1547` | `VERIFIED_IN_SCOPE` | `add_pixel_layer_succeeds_at_128_frames` passes |
| `AddPixelFrame` still enforces the 128-frame limit | `pixel_cmd.rs:242-259`, `tests.rs:1527-1534` | `VERIFIED_IN_SCOPE` | `add_pixel_layer_succeeds_at_128_frames` asserts `Err(CoreError::OutOfBounds)` |
| `ClearScene` clears `selected_bone` and restores `character_rig` + `selected_bone` on undo | `scene_cmd.rs:311-327`, `revert.rs:387-398, 439-441, 801-805`, `tests.rs:1570-1577` | `VERIFIED_IN_SCOPE` | `clear_scene_and_apply_rig_templates_clear_and_restore_selected_bone` passes |
| `ApplyBipedRig` and `ApplyHumanoidRig` share `apply_rig_template`, clear stale `selected_bone`, and restore rig + `selected_bone` on undo | `character_cmd.rs:22-36, 119-120`, `tests.rs:1549-1570` | `VERIFIED_IN_SCOPE` | `clear_scene_and_apply_rig_templates_clear_and_restore_selected_bone` passes |
| `tessel-core` remains headless with zero `unwrap()`/`expect()` in production code | `cargo tree -p tessel-core`, `git diff crates/` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core` shows only `glam`, `serde`, `thiserror` |

## 3. Findings

### `business-logic-and-input-validation`
- **Initial `edit_file` collision on `AddPixelFrame` (Fixed & Closed)**: During initial implementation, removing `if canvas.frames.len() >= 128` also matched `Command::AddPixelFrame` in `pixel_cmd.rs`. Caught via `git diff` audit, restored on `Command::AddPixelFrame`, and locked with a regression assertion in `add_pixel_layer_succeeds_at_128_frames`.

### `data-integrity-and-lifecycle`
- **No remaining findings**: `UndoDelta::Transaction` reverts deltas in reverse order (`deltas.iter().rev()`), so `RestoreSelectedBone` executes before `RestoreCharacterRig`, ensuring dangling `selected_bone` values are sanitized if `prev_rig` was `None`.

### `architecture-and-config-hygiene`
- **No remaining findings**: Extracted `apply_rig_template` in `character_cmd.rs` to eliminate duplication between `ApplyBipedRig` and `ApplyHumanoidRig`.

## 4. Validation performed
- `cargo fmt --check` -> exit `0`
- `cargo clippy --workspace --all-targets -- -D warnings` -> exit `0` (0 warnings, 0 errors)
- `cargo test --workspace` -> exit `0` (`445 passed; 0 failed; 0 ignored`: `tessel-ai` 105+3+1, `tessel-app` 116, `tessel-core` 132, `tessel-io` 56+1, `tessel-render` 18+13)
- `cargo tree -p tessel-core` -> exit `0` (no `wgpu`, `winit`, `egui`, `tokio`, `reqwest`)
- `knl-view sources sync` -> exit `0`

## 5. Assumptions and remaining risks
- `X4` (Character Timeline via Command Bus) remains `PENDING` in `post-v5-9-audit-v5-remediation-plan.md` and is out of scope for X5a.
