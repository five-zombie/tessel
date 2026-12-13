# Audit: Fase AR3.1–AR3.2 — GPU Culling, Arena, Skinning, Cascades & SSAO/Dissolve/Planar/DoF/LUT (au-007, au-008, au-014, au-015, au-016, au-020)

- **Audit Date**: `2026-12-13`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-closure-and-enhancements-plan.md` (`AR3.1`, `AR3.2`)
- **Severity**: `P3` (zero open P0/P1/P2 findings; all AR3.1–AR3.2 scope deliverables verified across 687/687 workspace tests including 34/34 `gpu_smoke` and 24/24 Naga-validated WGSL shaders; minor operational notes: GPU indirect multi-draw gracefully falls back from `multi_draw_indexed_indirect` to `draw_indexed_indirect` on adapters without `Features::MULTI_DRAW_INDIRECT` such as llvmpipe/software Vulkan, and software Hi-Z runs conservatively at `64×32` with 6 mip levels so sub-cell thin cracks fail open to prevent false occlusion)
- **Class**: `PERF` | `QUALITY` | `ARCH`
- **Contract Change**: `false` (strictly additive `#[serde(default)]` fields with backward-compatible defaults in `tessel-core`; zero breaking changes to `tessel-io`, `tessel-ai`, `tessel-app`)

---

## 1. Scope

- **AR3.1 — GPU Culling, Arena & Skinning (`au-007`, `au-008`, `au-020`)**:
  - `crates/tessel-core/src/scene/culling.rs` (`SoftwareHiZBuffer` `64×32` 6-mip max-depth pyramid, `rasterize_convex_poly_inner_conservative` inner-conservative convex-quad near-clipped rasterizer with zero internal quad-diagonal cracks & fail-open boundary guards, Stage 5 multi-wall combined occlusion culling when `>= 2` occluders, `WorldAabb3`, `compute_cascade_shadow_bounds` Near `0–10m` / Mid `0–45m` cascade split)
  - `crates/tessel-core/src/scene/state.rs` (`LightingSettings::{shadow_cascade_enabled, shadow_cascade_split_m}` with `#[serde(default)]`, validated/clamped `4.0..=30.0`)
  - `crates/tessel-render/src/arena.rs` (`recommended_device_features` requesting `Features::MULTI_DRAW_INDIRECT` when supported by adapter, `DrawIndexedIndirectArgs`, `SlabAllocator` unified slab sub-allocation with free-list coalescing, `GroupArenaPool` unified vertex/structural/index slabs + GPU-to-GPU `copy_buffer_to_buffer` compaction `compact()`, `IndirectDrawPool` `multi_draw_indexed_indirect` with `draw_indexed_indirect` / `draw_indexed` fallback)
  - `crates/tessel-render/src/skinning.rs` & `assets/shaders/gpu_skinning.wgsl` (`GpuRestSkinVertex`, `GpuSkinMeshUniform`, `GpuSkinningPool` compute shader LBS skinning directly into GPU `StudioVertex3D` + `StructuralVertex` buffers with zero CPU vertex re-upload during pose changes, `compute_skinned_world_aabb`)
  - `crates/tessel-render/src/mesh_pass.rs`, `viewport.rs`, `vertex.rs`, `lib.rs` (2-layer `Depth32Float` `D2Array` directional shadow map Near Cascade 0 `0–10m` + Mid Cascade 1 `0–45m`, per-arena frustum culling `FrustumPlanes::intersects_aabb`, indirect multi-draw across opaque/clay/shadow/prepass/planar passes, `ShadowMapUniform` updated with `light_view_proj_mid`, `cascade_params`, `planar_plane`)
  - `assets/shaders/common/shadow_map_uniform.wgsl` & `assets/shaders/common/mesh_bindings_and_shadow.wgsl` (cascade selection & cross-fade)
- **AR3.2 — SSAO, Dissolve, Reflections, DoF & Post-Process (`au-014`, `au-015`, `au-016`)**:
  - `crates/tessel-core/src/scene/lut3d.rs`, `lib.rs`, `scene/mod.rs` (`ColorGradingLut3D`: strict `.cube` parser/serializer, `2..=65` dimension validator, finite domain checks, CPU trilinear sampler, FNV-1a fingerprint)
  - `crates/tessel-core/src/scene/state.rs`, `palette/entry.rs`, `mesh/lowpoly.rs`, `command/bus/mesh_cmd.rs`, `command/bus/scene_cmd.rs`, `command/bus/tests.rs` (`PostProcessSettings::{ssao_half_res, dof_half_res, lut_intensity}`, `EnvironmentSettings::{planar_reflection_normal, planar_reflection_blur}`, `SceneState::color_grading_lut: Option<Arc<ColorGradingLut3D>>`, `PaletteEntry`/`MeshMaterial`/`NodeMaterialOverride` dissolve burn-edge fields `dissolve_edge_width`/`dissolve_edge_color`/`dissolve_edge_intensity`, undoable `Command::SetColorGradingLut`, `UndoDelta::RestoreColorGradingLut`)
  - `crates/tessel-render/src/ssao_pass.rs` + `assets/shaders/ssao.wgsl`, `ssao_blur.wgsl`, `ssao_gbuffer_cutout.wgsl`, `ssao_upsample.wgsl` (half-resolution SSAO with joint depth/normal bilateral upsample `ssao_upsample.wgsl`, alpha-mask cutout & 3D noise dissolve discard in SSAO depth+normal prepass `ssao_gbuffer_cutout.wgsl`, separated ambient/IBL-only SSAO modulation in `mesh_3d.wgsl` leaving direct sun & specular un-darkened)
  - `assets/shaders/shadow_depth_dissolve.wgsl`, `common/material_uniform.wgsl`, `common/wrap_sss_and_dissolve.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`, `crates/tessel-render/src/mesh_pass.rs`, `static_batch.rs` (noise dissolve & alpha-mask cutout evaluation in directional shadow depth pass `shadow_depth_dissolve.wgsl`, Palette Material LUT Row 3 & `MaterialUniform::dissolve_edge_params` 192B, HDR emissive dissolve burn-edge VFX `eval_dissolve_burn_edge`)
  - `crates/tessel-render/src/reflection_pass.rs` + `assets/shaders/planar_mip_blur.wgsl` + `assets/shaders/common/ibl_and_hemisphere.wgsl` (arbitrary/tilted-plane Householder reflection `compute_arbitrary_planar_reflection_matrix`, multi-mip `PLANAR_REFL_MAX_MIPS = 5` alpha-weighted Kawase/tent roughness blur `planar_mip_blur.wgsl`, roughness-driven mip sampling)
  - `crates/tessel-render/src/post_process_pass.rs` + `assets/shaders/dof_half.wgsl` + `assets/shaders/post_composite.wgsl` + `crates/tessel-render/src/shaders.rs` (half-resolution bokeh DoF gather `dof_half.wgsl` with depth-aware bilateral upsample in `post_composite.wgsl`, 3D `.cube` `texture_3d<f32>` color grading LUT upload & blending `lut_intensity`, Draft/Clay/NPR bypass parity, Naga validation across all 24 WGSL shaders)
- **Verification Tests Added**:
  - `tessel-core`: 9 new unit tests (`225 -> 234`) covering `SoftwareHiZBuffer` multi-wall seam occlusion without false culling, `compute_cascade_shadow_bounds`, `ColorGradingLut3D` `.cube` parsing/validation/sampling/serialization, serde backward-compatibility, and `Command::SetColorGradingLut` undo/redo.
  - `tessel-render`: 9 new unit tests (`49 -> 58`) covering `SlabAllocator` sub-allocation & compaction, `GpuSkinningPool` uniform/vertex layouts, `compute_arbitrary_planar_reflection_matrix` involution, `ShadowMapUniform`/`MaterialUniform`/`PostProcessUniform` WGSL alignment, Naga validation of all 24 shaders + 2 new end-to-end GPU smoke tests (`32 -> 34` in `tests/gpu_smoke.rs`):
    - `smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows`
    - `smoke_ar3_2_ssao_halfres_cutout_ambient_split_dissolve_shadow_burn_edge_tilted_planar_halfres_dof_and_cube_lut`
- **Out of Scope (`PENDING` for AR3.3)**: `DecalNode::texture_id` custom decal texture + normal-map blending, local-space triplanar mapping, live non-destructive modifier preview, and HDR lightmap remain `PENDING` under **AR3.3**.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `SoftwareHiZBuffer` multi-wall combined occlusion culling & Near/Mid cascade shadow split (`0–10m` / `0–45m`) | `crates/tessel-core/src/scene/culling.rs` (`SoftwareHiZBuffer`, `rasterize_convex_poly_inner_conservative`, `WorldAabb3`, `compute_cascade_shadow_bounds`), `state.rs` (`LightingSettings::{shadow_cascade_enabled, shadow_cascade_split_m}`) | `VERIFIED_IN_SCOPE` | `tessel-core` unit tests (`234/234`) + `smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows` |
| Unified `SlabAllocator` + GPU `compact()`, `IndirectDrawPool` (`multi_draw_indexed_indirect` with fallback), & `FrustumPlanes::intersects_aabb` per-arena culling | `crates/tessel-render/src/arena.rs` (`recommended_device_features`, `DrawIndexedIndirectArgs`, `SlabAllocator`, `GroupArenaPool`, `IndirectDrawPool`), `mesh_pass.rs`, `viewport.rs` | `VERIFIED_IN_SCOPE` | `tessel-render` unit tests (`58/58`) + `smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows` |
| Compute-shader LBS `GpuSkinningPool` zero-CPU-reupload skinning & 2-layer `Depth32Float` `D2Array` cascade shadow map | `crates/tessel-render/src/skinning.rs` (`GpuRestSkinVertex`, `GpuSkinMeshUniform`, `GpuSkinningPool`, `compute_skinned_world_aabb`), `assets/shaders/gpu_skinning.wgsl`, `common/shadow_map_uniform.wgsl`, `common/mesh_bindings_and_shadow.wgsl` | `VERIFIED_IN_SCOPE` | `tessel-render` unit tests + Naga validation (24/24 shaders) + `smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows` |
| Half-res SSAO bilateral upsample, alpha-mask/dissolve SSAO cutout, & ambient/IBL-only SSAO modulation | `crates/tessel-render/src/ssao_pass.rs`, `assets/shaders/{ssao,ssao_blur,ssao_gbuffer_cutout,ssao_upsample,mesh_3d}.wgsl`, `crates/tessel-core/src/scene/state.rs` (`ssao_half_res`) | `VERIFIED_IN_SCOPE` | `smoke_ar3_2_ssao_halfres_cutout_ambient_split_dissolve_shadow_burn_edge_tilted_planar_halfres_dof_and_cube_lut` + Naga validation |
| Directional shadow depth dissolve/cutout & HDR emissive dissolve burn-edge VFX | `assets/shaders/{shadow_depth_dissolve,common/material_uniform,common/wrap_sss_and_dissolve,mesh_3d,glass_3d}.wgsl`, `crates/tessel-render/src/{mesh_pass,static_batch}.rs`, `crates/tessel-core/src/{palette/entry,mesh/lowpoly}.rs` | `VERIFIED_IN_SCOPE` | `MaterialUniform` 192B alignment test + `smoke_ar3_2_*` GPU smoke + Naga validation |
| Arbitrary/tilted-plane Householder reflection, multi-mip roughness blur, half-res DoF bilateral upsample, & 3D `.cube` LUT color grading | `crates/tessel-render/src/{reflection_pass,post_process_pass,shaders}.rs`, `assets/shaders/{planar_mip_blur,dof_half,post_composite,common/ibl_and_hemisphere}.wgsl`, `crates/tessel-core/src/scene/lut3d.rs`, `command/bus/{mesh_cmd,scene_cmd,tests}.rs` | `VERIFIED_IN_SCOPE` | `ColorGradingLut3D` & undo/redo unit tests + `compute_arbitrary_planar_reflection_matrix` involution test + `smoke_ar3_2_*` GPU smoke |
| Zero `unwrap()`/`expect()` in production code, `tessel-core` headless invariant, & full workspace gate parity | Static scan of all 21 modified/added production `.rs` files in `tessel-core` & `tessel-render` (0 violations outside `#[cfg(test)]`), `cargo tree -p tessel-core --depth 1`, & `687/687` tests | `VERIFIED_IN_SCOPE` | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1` |

---

## 3. Findings

- **AR3.1 & AR3.2 Backlog Closure (`au-007`, `au-008`, `au-014`, `au-015`, `au-016`, `au-020`)**:
  1. **`au-007` (GPU Arena, Indirect Multi-Draw & GPU Skinning — `FIXED`)**: Added `SlabAllocator` sub-allocation with free-list coalescing and GPU-to-GPU `copy_buffer_to_buffer` `compact()` in `GroupArenaPool`, `IndirectDrawPool` across opaque/clay/shadow/prepass/planar passes, and compute-shader LBS `GpuSkinningPool` (`gpu_skinning.wgsl`) eliminating CPU vertex re-uploads during character pose updates.
  2. **`au-008` (Multi-Wall Hi-Z Occlusion & Cascade Shadow Split — `FIXED`)**: Added `SoftwareHiZBuffer` (`64×32` 6-mip max-depth pyramid with inner-conservative near-clipped quad rasterization and zero internal quad-diagonal cracks for `>= 2` combined wall occluders), per-arena `FrustumPlanes::intersects_aabb` culling, and 2-layer `Depth32Float` `D2Array` Near (`0–10m`) / Mid (`0–45m`) directional shadow cascades with cross-fade and `LightingSettings::{shadow_cascade_enabled, shadow_cascade_split_m}`.
  3. **`au-020` (Indirect Multi-Draw Portion — `FIXED`; Custom Decal Texture/Normal Blend — `PENDING` AR3.3)**: Closed the indirect multi-draw item via `IndirectDrawPool`; `DecalNode::texture_id` custom image upload and normal-map blending in `DecalPass` remain queued for **AR3.3**.
  4. **`au-014` (Half-Res SSAO, Alpha Cutout Prepass & Ambient/IBL Split — `FIXED`)**: Implemented `ssao_half_res` with joint depth/normal bilateral upsampling (`ssao_upsample.wgsl`), alpha-mask cutout & 3D noise dissolve discard in `ssao_gbuffer_cutout.wgsl`, and separated ambient/IBL-only SSAO modulation in `mesh_3d.wgsl` preserving direct sunlight and specular highlights.
  5. **`au-015` (Shadow Depth Dissolve & Burn-Edge VFX — `FIXED`)**: Implemented `shadow_depth_dissolve.wgsl` for directional shadow depth alpha-cutout and procedural noise dissolve, plus `MaterialUniform::dissolve_edge_params` (192B), Palette Material LUT Row 3, and HDR emissive `eval_dissolve_burn_edge` VFX across `mesh_3d.wgsl` and `glass_3d.wgsl`.
  6. **`au-016` (Tilted Planar Reflections, Mip Roughness Blur, Half-Res DoF & 3D `.cube` LUT — `FIXED`)**: Implemented arbitrary-plane Householder reflection (`compute_arbitrary_planar_reflection_matrix`) with `PLANAR_REFL_MAX_MIPS = 5` alpha-weighted Kawase/tent blur (`planar_mip_blur.wgsl`), half-res bokeh DoF (`dof_half.wgsl`) with depth-aware bilateral upsample in `post_composite.wgsl`, and undoable `ColorGradingLut3D` `.cube` parsing, validation (`2..=65`), GPU `texture_3d<f32>` upload, and `lut_intensity` blending with Draft/Clay/NPR bypass parity.
- **Operational Notes (`P3` / `PERF` / `QUALITY`)**:
  - **Adapter Indirect Multi-Draw Fallback**: Adapters without `Features::MULTI_DRAW_INDIRECT` (e.g., llvmpipe / software Vulkan) gracefully fall back from `multi_draw_indexed_indirect` to `draw_indexed_indirect` / `draw_indexed` inside `IndirectDrawPool`.
  - **Conservative Software Hi-Z Resolution**: `SoftwareHiZBuffer` intentionally operates at `64×32` with 6 mip levels and inner-conservative rasterization so sub-cell thin cracks fail open, preventing false occlusion culling.
  - **AR3.3 Scope Remains `PENDING`**: `DecalNode::texture_id` custom decal texture + normal-map blending, local-space triplanar mapping, live non-destructive modifier preview, and HDR lightmap are untouched and remain queued for **AR3.3**.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**687/687** passed, 0 failed, 0 ignored — `tessel-core`: 234 lib, `tessel-render`: 92 [58 lib + **34/34 `gpu_smoke`**], `tessel-app`: 149 bin, `tessel-ai`: 132 [128 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 80 [79 lib + 1 `parser_fuzz_smoke`])
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `unwrap()`/`expect(` scan across all 21 modified/added production `.rs` files in `crates/tessel-core/src` and `crates/tessel-render/src`: **PASS** (0 violations outside `#[cfg(test)]`)
- `knl-view sources sync`: **PASS** (`77387 files, 4384 symbols, 11276 edges`)

---

## 5. Assumptions and Remaining Risks

- On GPU drivers/adapters lacking `Features::MULTI_DRAW_INDIRECT` (such as software Vulkan / llvmpipe), `IndirectDrawPool` falls back to `draw_indexed_indirect` / `draw_indexed`, trading batching draw-call reduction for universal adapter compatibility while keeping identical rendered output.
- Software Hi-Z occlusion culling uses a conservative `64×32` 6-mip grid that fails open on sub-cell openings to guarantee zero false-positive occlusion; extreme high-density scenes with sub-pixel slits rely on frustum and static-batching culling.
- **AR3.3** (`DecalNode::texture_id` custom decal texture + normal-map blending, local-space triplanar mapping, live non-destructive modifier preview, HDR lightmap), **AR4**, and **AR5** remain `PENDING`.
