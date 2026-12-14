# Audit: Fase ARP3 — Viewport Ergonomics, Edit Mode & Light Gizmos Wiring (`au-031`, `au-033`, `au-034`, `au-035`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md` (`ARP3`)
- **Implementation Commit**: `d76893d`
- **Severity**: `P3` (zero open P0/P1/P2 findings; all 4 `ARP3` deliverables and all 4 Audit 2 defect fixes verified across **734/734** workspace tests including **35/35** `gpu_smoke`; `ARP4` remains `PENDING`)
- **Class**: `ARCH` | `QUALITY` | `UX`
- **Contract Change**: `false` (strictly additive viewport ergonomics, Edit Mode selection/poly-handle overlays, and render visibility toggles across `crates/tessel-app` and `crates/tessel-render`; zero serialized schema or `tessel-core` contract changes)

---

## 1. Scope

- **Crates & Files Inspected / Modified (2 crates)**:
  - `crates/tessel-render/src/{overlay_pass.rs, viewport.rs, lib.rs}`
  - `crates/tessel-app/src/{app.rs, ui/viewport.rs, ui/view_renderer_bar.rs, ui/shortcuts_dialog.rs}`
- **ARP3 Deliverables Covered**:
  1. **`FirstPersonEye` Relative Mouse Pointer Lock (`au-031`)**:
     - `app.rs` & `ui/view_renderer_bar.rs` & `ui/viewport.rs`: Added `walkthrough_pointer_lock`, `should_engage_first_person_pointer_lock`, `should_forward_window_event_to_egui`, `GpuState::sync_cursor_lock` (`CursorGrabMode::Locked` with `Confined` fallback + cursor hiding), `ApplicationHandler::device_event(DeviceEvent::MouseMotion)` -> `apply_first_person_relative_mouse_look`, toggle button `"Mouse Lock (L)"` in `show_view_renderer_bar`, shortcut `L`, two-stage `Esc` (unlock pointer lock first, exit View Renderer second), fail-closed disarm on focus loss / modal / view switch / tab switch, and center reticle HUD (`draw_first_person_pointer_lock_overlay`).
  2. **Edit Mode Marquee Box/Lasso (`B`), Edge-Loop (`Alt+Click`), & Scroll-Wheel Proportional Radius (`au-033`)**:
     - `ui/viewport.rs`: Added `EditMarqueeMode::{Box, Lasso}`, `EditMarqueeRegion`, `point_in_polygon_2d`, `segment_hits_marquee_region`, `cycle_edit_marquee_mode`, `cancel_edit_marquee`, `apply_edit_mode_marquee_selection` (`Shift` add, `Ctrl/Cmd` subtract), `handle_edit_mode_marquee_input`, `draw_edit_mode_marquee_overlay`, and `Box`/`Lasso` quick buttons in `show_lowpoly_edit_mode_bar`.
     - Added quad/boundary topology walkers `compute_mesh_edge_loop` & `compute_mesh_face_loop` wired to `Alt+Click` (`Alt+Shift+Click` toggle) in `handle_edit_mode_sub_element_click` across `Vertex`, `Edge`, and `Face` modes.
     - Added live scroll-wheel proportional falloff radius adjustment (`adjust_proportional_radius_from_scroll`) during active `SubElementMove`, `SubElementRotate`, and `SubElementScale` drags in `handle_gizmo_drag_input`.
  3. **Normal Face Drag Handle (`Extrude`/`Inset`) & Scroll-Wheel `Loop Cut` Cuts (`au-034`)**:
     - `crates/tessel-render/src/{overlay_pass.rs, viewport.rs, lib.rs}`: Added `PolyFaceHandleOverlay`, `push_poly_face_normal_handle` (3D normal shaft + 4-fin arrowhead for `Extrude`; shorter stem + tangent diamond frame + inward ticks for `Inset`), and `ViewportRenderer::set_poly_face_handle`.
     - `crates/tessel-app/src/ui/viewport.rs`: Added `compute_selected_faces_anchor_and_normals`, `compute_active_poly_face_handle`, `compute_inset_handle_drag_factor`, 2D tactile normal handle knob & hover highlight in `draw_poly_tool_overlay`, direct handle drag grabbing & click-to-reanchor face selection in `handle_poly_tool_input`, and `step_loop_cut_scroll_accum` (raw scroll delta + trackpad accumulator with camera zoom suppression when `LoopCut` is active).
  4. **`UiVisibilitySettings::light_gizmos` End-to-End Wiring (`au-035`)**:
     - `crates/tessel-render/src/{overlay_pass.rs, viewport.rs}`: Added `show_light_gizmos: bool` gating `append_scene_light_gizmos` in `OverlayPass::update_lines` and `ViewportRenderer::set_show_light_gizmos` (invalidating `overlay_generation`).
     - `crates/tessel-app/src/{app.rs, ui/viewport.rs}`: Wired `studio.settings.ui_visibility.light_gizmos` to `viewport_renderer.set_show_light_gizmos(...)`, `light_target_override`, `handle_scene_light_target_gizmo_input`, `draw_scene_light_and_decal_badges`, `pick_viewport_light_or_decal_badge`, and 3D `pick_scene_node`.
- **Out of Scope**: `ARP4` (`Command::MoveMeshModifier` in `tessel-core`).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `FirstPersonEye` relative pointer lock engages/releases fail-closed and applies finite clamped mouse deltas | `crates/tessel-app/src/{app.rs, ui/view_renderer_bar.rs, ui/viewport.rs}` (`should_engage_first_person_pointer_lock`, `should_forward_window_event_to_egui`, `sync_cursor_lock`, `device_event`, `apply_first_person_relative_mouse_look`) | `VERIFIED_IN_SCOPE` | `arp3_first_person_pointer_lock_guards_mode_helper_focus_and_modals`, `arp3_first_person_relative_mouse_look_updates_yaw_pitch_and_guards_non_finite` |
| Edit Mode marquee Box/Lasso (`B`), `Alt+Click` edge/face loops, & scroll-wheel proportional radius work deterministically | `crates/tessel-app/src/ui/viewport.rs` (`EditMarqueeMode`, `compute_mesh_edge_loop`, `compute_mesh_face_loop`, `apply_edit_mode_marquee_selection`, `adjust_proportional_radius_from_scroll`) | `VERIFIED_IN_SCOPE` | `arp3_edit_mode_marquee_box_lasso_edge_loop_and_scroll_proportional_radius` |
| 3D+2D normal face drag handle (`Extrude`/`Inset`) & scroll-wheel `Loop Cut` cuts (`1..=MAX_LOOP_CUTS`) work without decay runaway | `crates/tessel-render/src/overlay_pass.rs` (`PolyFaceHandleOverlay`, `push_poly_face_normal_handle`), `crates/tessel-app/src/ui/viewport.rs` (`compute_active_poly_face_handle`, `step_loop_cut_scroll_accum`) | `VERIFIED_IN_SCOPE` | `arp3_poly_face_normal_handle_emits_extrude_and_inset_wireframes`, `arp3_poly_normal_handle_and_loop_cut_scroll_wheel_adjust_cuts` |
| `UiVisibilitySettings::light_gizmos` gates 3D wireframes, 2D badges, 3D raycast picking, and target gizmo handles | `crates/tessel-render/src/{overlay_pass.rs, viewport.rs}` (`append_scene_light_gizmos`, `set_show_light_gizmos`), `crates/tessel-app/src/{app.rs, ui/viewport.rs}` (`pick_viewport_light_or_decal_badge`, `pick_scene_node`) | `VERIFIED_IN_SCOPE` | `arp3_light_gizmos_toggle_gates_scene_light_wireframes`, `arp3_light_gizmos_visibility_gates_picking_and_badges` |
| Zero `.unwrap(` / `.expect(` in production across all 7 modified files | Static audit of `overlay_pass.rs`, `viewport.rs` (render), `lib.rs` (render), `app.rs`, `ui/viewport.rs`, `ui/view_renderer_bar.rs`, `ui/shortcuts_dialog.rs` | `VERIFIED_IN_SCOPE` | Audit 1 & Audit 2 scans (0 violations outside `#[cfg(test)]`) |
| Workspace fmt, clippy (`-D warnings`), tests, headless core, & source graph sync | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`, `cargo tree -p tessel-core --depth 1`, `knl-view sources sync` | `VERIFIED_IN_SCOPE` | All 5 gates PASS (**734/734** tests, **35/35** `gpu_smoke`, 0 warnings) |

---

## 3. Audit 1 & Audit 2 Findings

### Audit 1 (`rules <root>/audit.md` + `knl-view`)
1. **Baseline Gaps Identified & Implemented (`NOT_FOUND_IN_SCOPE` / `PARTIAL` -> `FIXED`)**:
   - Missing relative mouse pointer lock (`DeviceEvent::MouseMotion` + `CursorGrabMode`) for `FirstPersonEye` (`au-031`).
   - Missing Edit Mode marquee Box/Lasso (`B`), `Alt+Click` edge-loop/face-loop selection, and mid-drag scroll-wheel proportional radius adjustment (`au-033`).
   - Missing 3D/2D visual normal face drag handle for `Extrude`/`Inset` and scroll-wheel `Loop Cut` cuts adjustment (`au-034`).
   - Missing `show_light_gizmos` plumbing from `UiVisibilitySettings::light_gizmos` to `OverlayPass` / `ViewportRenderer` and 2D light badge gating (`au-035`).
2. **Clippy & Type-Hygiene Fixes (`FIXED`)**:
   - Replaced 5-tuple `show_viewport` return type with named `ViewportFrameOutput` struct (`clippy::type_complexity`), fixed explicit `f32` stroke literals, removed unused wrapper functions to keep zero dead-code warnings, and aligned test command variants to `Command::AddLightNode`.

### Audit 2 (Raw Independent Audit without `audit.md` and without `knl-view`)
1. **`A2-1` (P1 BUG — `LoopCut` multi-frame scroll decay runaway, `FIXED`)**:
   - Reading `egui`'s `smooth_scroll_delta.y` caused a single physical wheel notch to remain `> 0.01` across ~10–15 decay frames, jumping `LoopCut` cuts straight to `MAX_LOOP_CUTS`.
   - **Fix**: Switched `viewport_scroll_delta_y` to exact per-frame `raw_scroll_delta.y` and added `step_loop_cut_scroll_accum` (discrete notch `>= 15 px` steps `+/- 1`, fine trackpad deltas accumulate to `20 px` threshold) with regression assertions.
2. **`A2-2` (P1 BUG — Hidden cursor UI clicks & stale pointer-lock re-engagement, `FIXED`)**:
   - Under `CursorGrabMode::Confined` fallback, `WindowEvent::CursorMoved` and `MouseInput` still leaked into `egui` widgets while pointer-locked, risking accidental clicks on hidden toolbar/menu buttons; closing a modal or switching tabs could also re-grab the cursor if `walkthrough_pointer_lock` stayed `true`; `Focused(false)` did not cancel active marquee or poly-tool drags.
   - **Fix**: Added `should_forward_window_event_to_egui` to block pointer/wheel events while `cursor_locked == true`, cleared `walkthrough_pointer_lock = false` fail-closed inside `sync_cursor_lock` whenever `!desired`, and added `cancel_edit_marquee` + `cancel_poly_tool_drag` on `WindowEvent::Focused(false)`.
3. **`A2-3` (P2 BUG — Non-unit scale normal handle drift & missing face-click re-anchoring in `Extrude`/`Inset`, `FIXED`)**:
   - Active `Extrude` drags shifted the 3D handle by `origin + world_normal * dist` without node world scale, drifting on scaled meshes; clicking another face while `Extrude`/`Inset` was active did not move the normal handle.
   - **Fix**: Stored `handle_local_normal` and displaced the active handle via `node_world_matrix.transform_vector3(local_n * current_value)`, plus enabled plain click (`Shift+Click` toggle) on mesh faces in `Extrude`/`Inset` mode to re-anchor the normal handle immediately.
4. **`A2-4` (P2 BUG — 3D raycast picking still selected hidden light spheres when `light_gizmos == false`, `FIXED`)**:
   - Even with 3D wireframes and 2D light badges hidden, `pick_scene_node` still tested `intersect_ray_sphere` against hidden `SceneLight` nodes.
   - **Fix**: Gated `pick_scene_node` light sphere raycasting on `include_lights: bool` (`ui_vis.light_gizmos`) and added regression test assertions for both 2D badge and 3D raycast suppression.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings, 0 errors)
- `cargo test --workspace -- --test-threads=1`: **PASS** (exit `0`, **734/734** passed — `tessel-ai`: `134` lib + `3` `direct_ai_e2e` + `1` `mcp_http_fuzz_smoke` = `138`; `tessel-app`: `159`; `tessel-core`: `259`; `tessel-io`: `80` lib + `1` `parser_fuzz_smoke` = `81`; `tessel-render`: `62` lib + `35/35` `gpu_smoke` = `97`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap(` / `.expect(` check across all 7 modified files: **PASS** (0 violations outside `#[cfg(test)]`)
- `knl-view sources sync`: **PASS** (`81681 files, 5130 symbols, 13253 edges, +242 linked, -2 unlinked, 1959 records saved, 1553 tombstoned, 6 labels written`)

---

## 5. Assumptions and Remaining Risks

- **OS Pointer-Lock Runtime Variance**: Headless unit tests verify `should_engage_first_person_pointer_lock`, `should_forward_window_event_to_egui`, and `apply_first_person_relative_mouse_look`, while actual OS `CursorGrabMode::Locked` vs `Confined` behavior depends on the windowing compositor (Wayland, X11, macOS, Windows); `sync_cursor_lock` falls back to `Confined` and fails closed cleanly if OS grab is rejected.
- **Remaining `ARP4` Scope (`PENDING`)**: Native `Command::MoveMeshModifier { node_id, from_index, to_index }` + `UndoDelta` (`au-034`, `crates_touched: 2` [`tessel-core`, `tessel-app`], `contract_change: true`) remains `PENDING` in `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md`.
- **Workspace Test Threading**: `cargo test --workspace -- --test-threads=1` remains recommended to avoid pre-existing concurrent software-Vulkan/wgpu `SIGSEGV` interference noted in `au-034`.
