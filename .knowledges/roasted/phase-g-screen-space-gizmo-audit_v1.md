# Audit: Phase G — Screen-Space Constant Move & Scale Gizmo, Group Bounds Anchor, & Light Gizmo Parity (G1–G6)

- **Audit Date**: `2026-12-13`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-screen-space-move-scale-gizmo-plan.md` (`G1–G6`)
- **Severity**: `P3` (All core gizmo scaling, screen-space constancy, group bounds anchoring, and light origin/target 3D move gizmo parity requirements fully implemented and verified; clean pass with zero blocking regressions)
- **Class**: `DEBT` | `PROCESS`

---

## 1. Scope

- **Inspected Files**:
  - `crates/tessel-render/src/camera.rs` (`gizmo_world_axis_len` helper for perspective & orthographic camera scaling)
  - `crates/tessel-render/src/lib.rs` (module/helper exports)
  - `crates/tessel-render/src/overlay_pass.rs` (dynamic scale integration in `OverlayPass::update_lines`, `push_move_gizmo`, `push_scale_gizmo`, group bounds world origin anchoring)
  - `crates/tessel-render/src/viewport.rs` (camera distance / zoom change invalidation trigger for overlay rebuilds)
  - `crates/tessel-app/src/ui/viewport.rs` (screen-space gizmo rendering, ray picking, planar handles, oriented scale shaft, Sun & Key Light / Spot & Rim `SceneLight` Origin & Target 3D Move Gizmo parity)
  - `crates/tessel-app/src/app.rs` (light and node selection gizmo command handling)
  - `crates/tessel-render/tests/gpu_smoke.rs` (headless GPU render smoke tests including 32/32 gizmo and overlay render passes)

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| **G1**: Helper `gizmo_world_axis_len` for Perspective & Orthographic camera scaling | `crates/tessel-render/src/camera.rs` (`gizmo_world_axis_len(camera, world_origin)`) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` |
| **G2**: Dynamic scale in `OverlayPass` & viewport camera cache invalidation | `crates/tessel-render/src/overlay_pass.rs`, `crates/tessel-render/src/viewport.rs` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render` |
| **G3**: Viewport UI overlay sync & ray picking for move/scale gizmos | `crates/tessel-app/src/ui/viewport.rs` (`draw_move_plane_handles_overlay`, `pick_move_gizmo`, `pick_scale_handle_screen`, etc.) | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-app` |
| **G4**: Group item gizmo anchor at child world bounds center | `crates/tessel-render/src/overlay_pass.rs`, `crates/tessel-app/src/ui/viewport.rs` (`selected_node_world_bounds` aggregation) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` |
| **G5**: Sun & Spot/Rim Light Origin/Target 3D Move Gizmo Parity | `crates/tessel-render/src/overlay_pass.rs`, `crates/tessel-app/src/ui/viewport.rs` (`ShowcaseCameraHandle::Position/Target` parity for Sun/Spot/Rim) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` |
| **G6**: Unit tests & verification gates across `tessel-render` and `tessel-app` | `crates/tessel-render/tests/gpu_smoke.rs` & workspace tests (`677/677` passed) | `VERIFIED_IN_SCOPE` | `cargo test --workspace` (677/677 PASS including 32/32 `gpu_smoke`) |

---

## 3. Findings

- **Phase G Implementation & Parity Closure (`G1–G6`)**: All six sub-tasks defined in the roadmap plan have been fully delivered and verified:
  1. **Constant Screen-Space Scaling (`G1 & G2`)**: `gizmo_world_axis_len` accurately computes world-space axis length based on camera distance / FOV for perspective cameras and viewport height for orthographic cameras. `OverlayPass` and `viewport.rs` consume this to maintain uniform visual size and pickability on objects scaled from `1m` to `100m+`. (`VERIFIED`)
  2. **Group Bounds Gizmo Anchor (`G4`)**: For `Group` nodes containing child elements, the active gizmo world origin is anchored at the center of the aggregated world bounds (`selected_node_world_bounds`), while transformation updates continue to commit correctly via `Command::SetNodeTransform`. (`VERIFIED`)
  3. **Light Origin & Target 3D Move Gizmo Parity (`G5`)**: Sun / Key Light and Spot/Rim `SceneLight` now feature full **Origin & Target 3D Move Gizmo** parity matching `ShowcaseCameraHandle::Position` & `Target`, with azimuth/elevation and direction/rotation derived correctly and committed via `Command::SetLightDirection` and `Command::SetNodeTransform`. (`VERIFIED`)
- **Operational Note (`P3` / `DEBT`)**: Codebase structure adheres strictly to SRP, KISS, and YAGNI. No unsafe code or production `unwrap()`/`expect()` was introduced.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit 0)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit 0, 0 warnings)
- `cargo test --workspace`: **PASS** (**677/677** passed, including 32/32 `gpu_smoke` tests)
- `knl-view sources sync`: **PASS**

---

## 5. Assumptions and Remaining Risks

- Headless and GUI test suites execute successfully in the workspace environment with full WGPU renderer and viewport integration. No remaining blockers or risks identified for Phase G.
