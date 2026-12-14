# Audit: Fase PV1–PV4 — Dedicated 2D Pixel Preview & Voxel-Native View Renderer (`au-040`–`au-043`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-pixel-2d-preview-and-voxel-view-renderer-plan.md` (`PV1–PV4`)
- **Implementation Commits**: `13af66a` (`PV1`), `fd5d53c` (`PV2`), `af81a1f` (`PV3`), `de391ea` (`PV4`), plus post-audit fix in `crates/tessel-app/src/ui/pixel_preview.rs`
- **Severity**: `P3` (zero open P0/P1/P2 findings; 1 P1 stale-texture cache key defect and 1 P3 unculled checkerboard backdrop draw found during Track 2 audit and fixed + verified across **748/748** workspace tests including **36/36** `gpu_smoke`; `PV1–PV4: DONE`)
- **Class**: `ARCH` | `DATA` | `PERF` | `QUALITY`
- **Contract Change**: `false` (strictly additive UI/render capabilities; zero breaking changes to `tessel-core` schema or `Command` bus)

---

## 1. Scope

- **Crates & Files Inspected / Modified (2 crates)**:
  - `crates/tessel-app/src/ui/{pixel_preview.rs, view_renderer_bar.rs, top_bar.rs, command_palette.rs, mod.rs}`
  - `crates/tessel-app/src/app.rs`
  - `crates/tessel-render/src/{voxel_character.rs, human_clay.rs, mesh_pass.rs, overlay_pass.rs, viewport.rs, lib.rs}`
  - `crates/tessel-render/tests/gpu_smoke.rs`
- **PV1–PV4 Deliverables Covered**:
  1. **PV1 — Dedicated 2D Pixel Preview (`au-040`)**:
     - Read-only `show_pixel_preview(&SceneState)` with `TextureOptions::NEAREST`, zoom presets (`1:1`, `2x`, `4x`, `Fit`), local playback, `1×1` vs `3×3` tile wrap with primary-outlined center tile, `Checkerboard`/`Dark`/`Light` backdrops, zero-dim clamping, and strict `AppMode::Pixel` standalone isolation (`PixelPreviewState::is_visible_for`).
  2. **PV2 — Voxel Character Proxy (`au-041`)**:
     - `WalkthroughHelperVisual::VoxelCharacter`, `VOXEL_CHAR_PART_COUNT = 7` articulated voxel-block humanoid (`y in [0.0, 1.0]`, facing `-Z`, orthogonal normals, outward CCW winding, `STRUCTURAL_FLAG_VOXEL`), `MeshPass` GPU buffers & `draw_voxel_character`, `OverlayPass` wall-ring parity, and `ViewportRenderer` dispatch.
  3. **PV3 — Voxel View Renderer Mode (`au-042`)**:
     - `ViewRendererWorkspaceKind::VoxelStandalone` toggling strictly between `VoxelCharacter` and `WireframeCapsule` (never exposing `HumanClay`), look-dev bar controls (`Az`, `El`, `Shadows: ON/OFF`), auto-selection of `VoxelCharacter` on entry, and non-destructive lighting restore on exit.
  4. **PV4 — Verification, Quality Gates & Regression Coverage (`au-043`)**:
     - Unit tests across `pixel_preview.rs`, `voxel_character.rs`, `view_renderer_bar.rs`, `app.rs`, and `smoke_pv4_voxel_character_view_renderer_proxy` in `gpu_smoke.rs`.
- **Out of Scope**: `TesselStudio` unified 3D `ViewRenderer` (`HumanClay`) behavior outside standalone `AppMode::Pixel` / `AppMode::Voxel` routing.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Standalone `AppMode::Pixel` toggles 2D Pixel Preview without entering 3D `ViewRenderer` | `crates/tessel-app/src/ui/{pixel_preview.rs, top_bar.rs}`, `crates/tessel-app/src/app.rs` | `VERIFIED_IN_SCOPE` | `pv1_mode_gating_allows_only_standalone_pixel`, `pv4_pixel_standalone_toggles_2d_preview_not_3d_view_renderer` |
| 2D Pixel Preview invalidates texture on `scene.revision`, `active_pixel_node()`, frame, or dimension changes | `crates/tessel-app/src/ui/pixel_preview.rs` (`ensure_texture`, `last_upload_key`) | `VERIFIED_IN_SCOPE` | `pv4_pixel_preview_invalidates_texture_on_revision_change` |
| `WalkthroughHelperVisual::VoxelCharacter` has exact `y in [0.0, 1.0]` bounds, `-Z` facing, orthogonal normals, and CCW winding | `crates/tessel-render/src/voxel_character.rs` | `VERIFIED_IN_SCOPE` | `pv2_voxel_character_mesh_has_exact_bounds_facing_orthogonal_normals_and_ccw_winding`, `pv4_voxel_character_box_face_counts_proportions_and_world_transform_scale` |
| `MeshPass`, `OverlayPass`, and `ViewportRenderer` render `VoxelCharacter` cleanly on GPU | `crates/tessel-render/src/{mesh_pass.rs, overlay_pass.rs, viewport.rs}`, `crates/tessel-render/tests/gpu_smoke.rs` | `VERIFIED_IN_SCOPE` | `smoke_pv4_voxel_character_view_renderer_proxy` (**36/36** `gpu_smoke` PASS) |
| `VoxelStandalone` auto-selects `VoxelCharacter`, hides `HumanClay`, and restores scene lighting on exit | `crates/tessel-app/src/ui/view_renderer_bar.rs`, `crates/tessel-app/src/app.rs` | `VERIFIED_IN_SCOPE` | `pv4_voxel_standalone_bar_visual_toggle_and_look_dev_controls`, `pv4_voxel_standalone_view_renderer_auto_selects_voxel_character` |
| Zero `.unwrap(` / `.expect(` in production across all 12 PV1–PV4 production files | Static scan outside `#[cfg(test)]` | `VERIFIED_IN_SCOPE` | 0 violations |
| All 5 verification gates PASS (`fmt`, `clippy -D warnings`, `test`, headless `tessel-core`, `knl-view sources sync`) | Workspace CI gates | `VERIFIED_IN_SCOPE` | **748/748** tests PASS (**36/36** `gpu_smoke`), 0 warnings |

---

## 3. Audit 1 & Audit 2 Findings

### Audit 1 (`rules <root>/audit.md` + `knl-view`)
- Traced `crates/tessel-render/src/voxel_character.rs` and `crates/tessel-app/src/ui/pixel_preview.rs` via `knl-view sources trace`.
- Verified headless `tessel-core` invariant (`glam`, `serde`, `thiserror` only), `Command` bus mutation discipline, zero production `.unwrap()`/`.expect()`, and right-handed `+Y` up / `-Z` facing conventions.

### Audit 2 (Raw Independent Audit without `audit.md` and without `knl-view`)
1. **`A2-1` (P1 BUG — `PixelPreviewState::ensure_texture` stale texture cache on pixel/palette/node edits in `pixel_preview.rs`, `FIXED`)**:
   - `last_upload_key` only stored `(scene.scene_uid(), frame_idx, w, h)`. Because `scene_uid()` is constant per `SceneState` and 2D Pixel Preview is non-locking, painting pixels, toggling layers, editing palette colors, undoing/redoing, or switching to another `PixelCanvas` of identical `(w, h)` never invalidated the cached `TextureHandle`.
   - **Fix**: Updated `last_upload_key` to `(scene.scene_uid(), scene.revision, scene.active_pixel_node(), frame_idx, w, h)` and added regression test `pv4_pixel_preview_invalidates_texture_on_revision_change`.
2. **`A2-2` (P3 PERF — Unculled checkerboard loop in `paint_backdrop` in `pixel_preview.rs`, `FIXED`)**:
   - `paint_backdrop` iterated over the full `rect` width/height inside `ScrollArea` without intersecting `painter.clip_rect()`.
   - **Fix**: Intersected `rect` with `painter.clip_rect()` (`visible`) and restricted row/column iteration to `r_start..r_end` and `c_start..c_end` while preserving checkerboard phase anchored at `rect.min`.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings, 0 errors)
- `cargo test --workspace -- --test-threads=1`: **PASS** (exit `0`, **748/748** passed — `tessel-ai`: `138` [`134` lib + `3` `direct_ai_e2e` + `1` `mcp_http_fuzz_smoke`]; `tessel-app`: `168`; `tessel-core`: `260`; `tessel-io`: `81` [`80` lib + `1` `parser_fuzz_smoke`]; `tessel-render`: `101` [`65` lib + `36/36` `gpu_smoke`])
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap(` / `.expect(` scan across all 12 PV1–PV4 production files: **PASS** (0 violations)
- `knl-view sources sync`: **PASS** (run after edits)

---

## 5. Assumptions and Remaining Risks

- **PV1–PV4 Closure (`au-040`–`au-043: DONE`)**: All phases in `.knowledges/roadmap/post-v5-9-pixel-2d-preview-and-voxel-view-renderer-plan.md` are audited and verified.
- **Workspace Test Threading**: `cargo test --workspace -- --test-threads=1` remains recommended to avoid pre-existing concurrent software-Vulkan/wgpu `SIGSEGV` interference noted in `au-034`.
