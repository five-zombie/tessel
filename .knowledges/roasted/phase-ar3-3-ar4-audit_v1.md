# Audit: Fase AR3.3 & AR4.1–AR4.3 — Decals, Local Triplanar, Live Modifiers, HDR Lightmap, ORM/LOD Normals, Scatter/CSG/QEF & Rayon Parallelization (au-020–au-028)

- **Audit Date**: `2026-12-13`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-closure-and-enhancements-plan.md` (`AR3.3`, `AR4.1`, `AR4.2`, `AR4.3`)
- **Severity**: `P3` (zero open P0/P1/P2 findings; all AR3.3 & AR4.1–AR4.3 scope deliverables verified across 699/699 workspace tests including 35/35 `gpu_smoke` and 24/24 Naga-validated WGSL shaders; minor operational notes: HDR RGBM lightmap encoding uses a configurable `hdr_max_range` default `8.0` before `Rgba16Float` GPU decode, optional `rayon` parallelization in `tessel-core` is gated behind the `parallel` feature so `tessel-core --no-default-features` remains strictly headless `glam`/`serde`/`thiserror`, and `AR5` remains `PENDING`)
- **Class**: `PERF` | `QUALITY` | `ARCH`
- **Contract Change**: `true` (strictly additive `#[serde(default)]` fields on `DecalNode`, `SceneState`, `MeshMaterial`, `LowPolyMesh`, `GiBakeParams`, `ScatterParams`, `VoxelRemeshParams`, `AutoUnwrapParams`, `SceneBudgetReport`, `GlbExportOptions`, plus undoable `Command::{SetDecalTexture, SetMeshRoughnessMap, SetMeshInstanceTints}` and additive optional MCP arguments in `tessel-ai`; zero breaking changes to existing serialized `.tessel`/`.tesselstudio` scenes)

---

## 1. Scope

- **AR3.3 — Decals, Local-Space Triplanar, Live Modifiers & HDR Lightmap (`au-020`, `au-021`, `au-023`, `au-027`)**:
  - **Custom Decal Texture Upload & Normal-Map Blending (`au-020`)**:
    - `crates/tessel-core/src/scene/{decal.rs, state.rs}` & `command/bus/{mod.rs, scene_cmd.rs, revert.rs}` (`DecalNode::{custom_texture, normal_map, normal_strength}`, `SceneState::{decal_textures, decal_normal_maps, resolve_decal_textures}`, undoable `Command::SetDecalTexture` / `UndoDelta::RestoreDecalTexture`).
    - `crates/tessel-render/src/{decal_pass.rs, shaders.rs, viewport.rs}` & `assets/shaders/decal_3d.wgsl` (`DecalPass::sync_scene_textures` uploading `@group(1)` `Rgba8UnormSrgb` albedo + `Rgba8Unorm` tangent-space normal maps with `(blend_mode, tex_key)` batching and `GpuDecalEntry` 192B, plus tangent-space normal-map + procedural finite-difference bump blending in `decal_3d.wgsl`).
  - **Local-Space Triplanar Mapping (`au-021`)**:
    - `crates/tessel-core/src/mesh/lowpoly.rs`, `command/bus/mesh_cmd.rs`, `crates/tessel-render/src/{mesh_pass.rs, static_batch.rs, viewport.rs}`, & `assets/shaders/{common/material_uniform.wgsl, mesh_3d.wgsl, glass_3d.wgsl}` (`MeshMaterial::triplanar_local_space` packed into `MaterialUniform.billboard_params[1]`, local-space position/normal projection + cofactor `local_axis_{x,y,z}` normal re-transform, static-batch hash update + exclusion from world-baked static batching so moving/animated meshes avoid texture swimming).
  - **Live Non-Destructive Modifier Stack Preview (`au-023`)**:
    - `crates/tessel-core/src/command/bus/mesh_cmd.rs` & `crates/tessel-render/src/viewport.rs` (`Command::{AddMeshModifier, RemoveMeshModifier}` calling `mark_dirty()`, `hash_mesh_modifiers` into `local_geo_fp`, and non-mutating `tessel_core::evaluate_modifier_stack` evaluation in `run_lp_task` when `has_active_modifiers(mesh)` is true).
  - **HDR RGBM / `Rgba16Float` Lightmap (`au-027`)**:
    - `crates/tessel-core/src/mesh/{bake_gi.rs, bake.rs, lowpoly.rs}` & `crates/tessel-render/src/mesh_pass.rs` (`encode_rgbm_hdr`, `decode_rgbm_hdr`, `DEFAULT_HDR_LIGHTMAP_RANGE = 8.0`, `dilate_hdr_linear`, `GiBakeParams::{hdr_lightmap, hdr_max_range}`, `BakedMaps::lightmap_hdr_range`, `MeshMaterial::lightmap_hdr_range`, and `upload_optional_hdr_rgbm_lightmap_texture` decoding RGBM into f16 linear HDR mipmaps uploaded as `wgpu::TextureFormat::Rgba16Float`).
- **AR4.1 — Material Bake & glTF Export (`au-021`, `au-028`)**:
  - **Per-Texel ORM Roughness Map Export (`au-021`)**: `SmartMaterialOutput::roughness_map` generated when `roughness_variation > 0` (`crates/tessel-core/src/mesh/smart_material.rs`), `LowPolyMesh::roughness_map` + undoable `Command::SetMeshRoughnessMap`, companion roughness atlas packing (`crates/tessel-io/src/gltf/optimize.rs`), glTF 2.0 ORM (`R=AO, G=Roughness, B=Metallic`) export via `pack_orm_texture` binding `pbrMetallicRoughness.metallicRoughnessTexture` (`roughnessFactor: 1.0`) and sharing `occlusionTexture` when `ao_map` matches dimensions (`crates/tessel-io/src/gltf/{writer.rs, helpers.rs}`), plus auto-attach in `tessel-ai` `mesh_fill_smart_material`.
  - **LOD Tangent-Space Normal Map Re-Baking (`au-028`)**: `rebake_lod_tangent_normal_map` (`crates/tessel-core/src/mesh/ops/lod.rs`) with bidirectional BVH cage raycasts onto high-poly LOD0, barycentric smooth normal interpolation (`sample_high_poly_smooth_normal`), TBN tangent-space projection, and `dilate_normal_rgb`, wired into `GlbExportOptions::{rebake_lod_normals, lod_normal_resolution}` -> `build_lod_scene_with_options` -> LOD `normalTexture` (`crates/tessel-io/src/gltf/{optimize.rs, writer.rs}`, `crates/tessel-ai/src/translator/project.rs`).
  - **VRAM Target Preset Warning in `mesh_preflight` (`au-028`)**: `PreflightVramPreset` (`Mobile` 64 MiB, `Godot`/`Unity` 256 MiB, `Unreal`/`Desktop` 512 MiB), `SceneBudgetReport::vram_budget_bytes`, `preflight_check_scene_with_options` emitting `TEXTURE_VRAM_BUDGET` warning (`crates/tessel-core/src/mesh/pipeline.rs`), exposed via `vram_preset` / `max_vram_mb` in `tessel-ai` `mesh_preflight`.
- **AR4.2 — Scatter, CSG & Voxel Remesh (`au-022`, `au-024`, `au-025`)**:
  - **Scatter Color Tint Jitter + Spatial-Grid Poisson-Disc `> 512` (`au-022`)**: `MAX_SCATTER_COUNT = 4096`, `PoissonSpatialGrid` (`(-1..=1)^3` O(1) amortized spacing lookup), `ScatterParams::color_tint_jitter`, `ScatterResult::color_tints` (`crates/tessel-core/src/scene/scatter.rs`), `SceneState::mesh_instance_tints` + undoable `Command::SetMeshInstanceTints`, forwarded to `InstanceRaw::inst_color_tint` (`crates/tessel-render/src/viewport.rs`), exposed in `tessel-ai` `scene_scatter`.
  - **CSG Coplanar Quad Re-Merging (`au-024`)**: `remerge_coplanar_quads` (`crates/tessel-core/src/mesh/ops/csg.rs`) dissolving interior coplanar (`dot >= 0.9995`), opposite-half-edge, same-material diagonals into strictly convex high-regularity manifold quads automatically at the end of CSG Boolean.
  - **QEF Sharp-Feature Dual Contouring (`au-025`)**: `VoxelRemeshParams::{sharp_features, qef_threshold}` and 3x3 symmetric Jacobi eigendecomposition QEF solver (`solve_qef_sharp_feature`) with truncated pseudo-inverse regularization and `[0, 1]^3` clamping (`crates/tessel-core/src/mesh/ops/voxel_remesh.rs`, `crates/tessel-ai/src/translator/voxel.rs`).
- **AR4.3 — Rayon Parallelization & UV/GI Quality (`au-026`, `au-027`)**:
  - **Optional `parallel` Feature (`rayon`)**: `crates/tessel-core/Cargo.toml` adds `default = []`, `parallel = ["dep:rayon"]` (enabled by consumer crates `tessel-io`, `tessel-render`, `tessel-ai`, `tessel-app`; `cargo tree -p tessel-core --depth 1` stays strictly `glam`, `serde`, `thiserror`).
  - **LSCM Rayon Parallelization & `margin_px` (`au-026`)**: `PARALLEL_LSCM_TRIANGLE_THRESHOLD = 30_000` (`flatten_charts_maybe_parallel` via `rayon::prelude::*` under `#[cfg(feature = "parallel")]`) and `AutoUnwrapParams::{margin_px, target_texture_size, effective_island_margin}` (`crates/tessel-core/src/mesh/ops/auto_unwrap.rs`, `crates/tessel-ai/src/translator/mesh_d2.rs`).
  - **GI Bake Rayon Parallelization & 2nd Bounce (`au-027`)**: 2-stage deterministic UV G-buffer rasterization + row-parallel `par_chunks_mut` when `res >= PARALLEL_GI_LIGHTMAP_MIN_RES` (`512px`) under `#[cfg(feature = "parallel")]`, plus `GiBakeParams::bounces` (`1..=2`) triggering `eval_second_bounce_irradiance` (`crates/tessel-core/src/mesh/bake_gi.rs`, `crates/tessel-ai/src/translator/mesh.rs`).
- **Verification Tests Added**:
  - `tessel-core`: 10 new unit tests (`234 -> 244`):
    - `ar3_3_decal_texture_command_resolve_and_undo_roundtrip`
    - `ar3_3_hdr_rgbm_lightmap_codec_and_bake_preserve_irradiance_above_one`
    - `ar4_1_roughness_variation_generates_per_texel_roughness_map`
    - `ar4_1_rebake_lod_tangent_normal_map_transfers_highpoly_normals`
    - `ar4_1_preflight_warns_when_texture_memory_exceeds_vram_preset`
    - `ar4_2_spatial_grid_poisson_disc_scales_above_512_with_color_tint_jitter`
    - `ar4_2_csg_boolean_remerges_coplanar_quads_for_clean_topology`
    - `ar4_2_qef_sharp_feature_dual_contouring_preserves_crisp_cube_corners`
    - `ar4_3_margin_px_and_target_texture_size_resolve_exact_margin_without_overlap`
    - `ar4_3_second_bounce_gi_propagates_indirect_energy_deterministically`
  - `tessel-io`: 1 new unit test (`80 -> 81`): `ar4_1_glb_exports_orm_roughness_map_and_rebaked_lod_normals`
  - `tessel-render`: 1 new GPU smoke test (`92 -> 93`, `34 -> 35` in `tests/gpu_smoke.rs`): `smoke_ar3_3_decal_custom_tex_normal_blend_local_triplanar_live_modifiers_and_hdr_lightmap`
- **Out of Scope (`PENDING` for AR5)**: `au-013` (`tessel_change` server-side paginated session token & `TesselChangeHistory` MCP inspect/undo) and `au-019` (lossy WebP `quality 1..=100` in `encode_rgba_image` & optional SSE export progress streaming) remain `PENDING` under **AR5**.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Custom decal texture upload, `(blend_mode, tex_key)` batching, & tangent-space normal-map blending | `crates/tessel-core/src/scene/{decal,state}.rs`, `command/bus/{mod,scene_cmd,revert}.rs`, `crates/tessel-render/src/{decal_pass,shaders,viewport}.rs`, `assets/shaders/decal_3d.wgsl` | `VERIFIED_IN_SCOPE` | `ar3_3_decal_texture_command_resolve_and_undo_roundtrip` + `smoke_ar3_3_*` + Naga WGSL validation |
| Local-space triplanar mapping without world-space texture swimming | `crates/tessel-core/src/mesh/lowpoly.rs` (`triplanar_local_space`), `crates/tessel-render/src/{mesh_pass,static_batch,viewport}.rs`, `assets/shaders/{common/material_uniform,mesh_3d,glass_3d}.wgsl` | `VERIFIED_IN_SCOPE` | `smoke_ar3_3_decal_custom_tex_normal_blend_local_triplanar_live_modifiers_and_hdr_lightmap` + Naga validation |
| Live non-destructive modifier stack preview before `mesh_apply_modifiers` | `crates/tessel-core/src/command/bus/mesh_cmd.rs` (`mark_dirty`), `crates/tessel-render/src/viewport.rs` (`has_active_modifiers`, `hash_mesh_modifiers`, `evaluate_modifier_stack`) | `VERIFIED_IN_SCOPE` | `smoke_ar3_3_decal_custom_tex_normal_blend_local_triplanar_live_modifiers_and_hdr_lightmap` |
| HDR RGBM lightmap codec & `Rgba16Float` GPU mipmap upload for GI `> 1.0` | `crates/tessel-core/src/mesh/{bake_gi,bake,lowpoly}.rs` (`encode_rgbm_hdr`, `decode_rgbm_hdr`, `dilate_hdr_linear`), `crates/tessel-render/src/mesh_pass.rs` (`upload_optional_hdr_rgbm_lightmap_texture`) | `VERIFIED_IN_SCOPE` | `ar3_3_hdr_rgbm_lightmap_codec_and_bake_preserve_irradiance_above_one` + `smoke_ar3_3_*` |
| Per-texel ORM roughness export, LOD tangent-space normal re-bake, & VRAM preset preflight warning | `crates/tessel-core/src/mesh/{smart_material,ops/lod,pipeline}.rs`, `crates/tessel-io/src/gltf/{optimize,writer,helpers}.rs`, `crates/tessel-ai/src/translator/{mesh,project}.rs` | `VERIFIED_IN_SCOPE` | `ar4_1_roughness_variation_generates_per_texel_roughness_map`, `ar4_1_rebake_lod_tangent_normal_map_transfers_highpoly_normals`, `ar4_1_preflight_warns_when_texture_memory_exceeds_vram_preset`, `ar4_1_glb_exports_orm_roughness_map_and_rebaked_lod_normals` |
| Scatter tint jitter + `PoissonSpatialGrid` (`> 512`), CSG coplanar quad re-merge, & QEF Dual Contouring | `crates/tessel-core/src/scene/scatter.rs`, `mesh/ops/{csg,voxel_remesh}.rs`, `crates/tessel-render/src/viewport.rs`, `crates/tessel-ai/src/translator/{scene,voxel}.rs` | `VERIFIED_IN_SCOPE` | `ar4_2_spatial_grid_poisson_disc_scales_above_512_with_color_tint_jitter`, `ar4_2_csg_boolean_remerges_coplanar_quads_for_clean_topology`, `ar4_2_qef_sharp_feature_dual_contouring_preserves_crisp_cube_corners` |
| Optional `parallel` Rayon feature (`tessel-core`), LSCM `margin_px`, & GI `>= 512px` + 2nd bounce | `crates/tessel-core/Cargo.toml`, `mesh/ops/auto_unwrap.rs`, `mesh/bake_gi.rs`, consumer `Cargo.toml`s, `crates/tessel-ai/src/translator/{mesh,mesh_d2}.rs` | `VERIFIED_IN_SCOPE` | `cargo check -p tessel-core --no-default-features --all-targets`, `cargo tree -p tessel-core --depth 1`, `ar4_3_margin_px_and_target_texture_size_resolve_exact_margin_without_overlap`, `ar4_3_second_bounce_gi_propagates_indirect_energy_deterministically` |
| Zero `unwrap()`/`expect()` in production code & full workspace gate parity | Static scan across all 35 modified production `.rs` files (0 violations outside `#[cfg(test)]`) & `699/699` tests | `VERIFIED_IN_SCOPE` | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1` |

---

## 3. Findings

- **AR3.3 & AR4.1–AR4.3 Backlog Closure (`au-020`–`au-028`)**:
  1. **`au-020` (Custom Decal Texture Upload & Normal-Map Blending — `FIXED`)**: Added `DecalNode::{custom_texture, normal_map, normal_strength}`, `SceneState::{decal_textures, decal_normal_maps, resolve_decal_textures}`, undoable `Command::SetDecalTexture` / `UndoDelta::RestoreDecalTexture`, `(blend_mode, tex_key)` batched `@group(1)` texture upload in `DecalPass::sync_scene_textures`, `GpuDecalEntry` 192B, and tangent-space normal-map + procedural finite-difference bump blending in `decal_3d.wgsl`.
  2. **`au-021` (Local-Space Triplanar & Per-Texel ORM Roughness Export — `FIXED`)**: Added `MeshMaterial::triplanar_local_space` packed in `MaterialUniform.billboard_params[1]` with cofactor `local_axis_{x,y,z}` normal re-transform and exclusion from world-baked static batching, plus `SmartMaterialOutput::roughness_map`, `LowPolyMesh::roughness_map`, undoable `Command::SetMeshRoughnessMap`, companion atlas packing, and glTF 2.0 ORM (`R=AO, G=Roughness, B=Metallic`) export sharing `occlusionTexture` when dimensions match.
  3. **`au-022` (Scatter Color Tint Jitter & Spatial-Grid Poisson-Disc `> 512` — `FIXED`)**: Raised `MAX_SCATTER_COUNT = 4096`, added O(1)-amortized `PoissonSpatialGrid`, `ScatterParams::color_tint_jitter`, `ScatterResult::color_tints`, `SceneState::mesh_instance_tints`, undoable `Command::SetMeshInstanceTints`, and `InstanceRaw::inst_color_tint` viewport forwarding.
  4. **`au-023` (Live Non-Destructive Modifier Stack Preview — `FIXED`)**: Wired `Command::{AddMeshModifier, RemoveMeshModifier}` `mark_dirty()`, `hash_mesh_modifiers` into `local_geo_fp`, and non-mutating `evaluate_modifier_stack` evaluation in `run_lp_task` when `has_active_modifiers(mesh)` is true.
  5. **`au-024` (CSG Coplanar Quad Re-Merging — `FIXED`)**: Added `remerge_coplanar_quads` at the end of CSG Boolean to dissolve interior coplanar (`dot >= 0.9995`), opposite-half-edge, same-material diagonals into strictly convex manifold quads.
  6. **`au-025` (QEF Sharp-Feature Dual Contouring — `FIXED`)**: Added `VoxelRemeshParams::{sharp_features, qef_threshold}` and 3x3 symmetric Jacobi eigendecomposition QEF solver (`solve_qef_sharp_feature`) with truncated pseudo-inverse regularization and `[0, 1]^3` clamping.
  7. **`au-026` (LSCM Rayon Parallelization & `margin_px` — `FIXED`)**: Added optional `parallel` feature (`rayon`) in `tessel-core` (`default = []`), parallelized LSCM chart flattening at `>= 30_000` triangles (`PARALLEL_LSCM_TRIANGLE_THRESHOLD`), and added `AutoUnwrapParams::{margin_px, target_texture_size, effective_island_margin}`.
  8. **`au-027` (HDR RGBM/`Rgba16Float` Lightmap, GI Rayon Parallelization & 2nd Bounce — `FIXED`)**: Added `encode_rgbm_hdr`/`decode_rgbm_hdr` (`DEFAULT_HDR_LIGHTMAP_RANGE = 8.0`), `dilate_hdr_linear`, `GiBakeParams::{hdr_lightmap, hdr_max_range, bounces}` (`1..=2` via `eval_second_bounce_irradiance`), 2-stage deterministic UV G-buffer + row-parallel `par_chunks_mut` (`>= 512px`), and `upload_optional_hdr_rgbm_lightmap_texture` decoding into `Rgba16Float` mipmaps.
  9. **`au-028` (LOD Tangent-Space Normal Map Re-Bake & VRAM Preset Preflight Warning — `FIXED`)**: Added bidirectional BVH cage raycast `rebake_lod_tangent_normal_map` wired into `GlbExportOptions::{rebake_lod_normals, lod_normal_resolution}` -> LOD `normalTexture`, plus `PreflightVramPreset` (`Mobile` 64 MiB, `Godot`/`Unity` 256 MiB, `Unreal`/`Desktop` 512 MiB) & `TEXTURE_VRAM_BUDGET` warning in `preflight_check_scene_with_options`.
- **Operational Notes (`P3` / `PERF` / `QUALITY`)**:
  - **Headless `tessel-core` Feature Boundary**: `rayon` is strictly behind optional `parallel = ["dep:rayon"]` (`default = []`) in `crates/tessel-core/Cargo.toml`, enabled by consumer crates (`tessel-io`, `tessel-render`, `tessel-ai`, `tessel-app`), preserving the 3-dependency headless core (`glam`, `serde`, `thiserror`).
  - **AR5 Scope Remains `PENDING`**: `au-013` (`tessel_change` server-side paginated session token & `TesselChangeHistory` MCP inspect/undo) and `au-019` (lossy WebP `quality 1..=100` in `encode_rgba_image` & SSE export progress streaming) remain queued for **AR5**.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**699/699** passed, 0 failed, 0 ignored — `tessel-core`: 244, `tessel-render`: 93 [58 lib + **35/35 `gpu_smoke`**], `tessel-app`: 149, `tessel-ai`: 132 [128 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 81 [80 lib + 1 `parser_fuzz_smoke`])
- `cargo check -p tessel-core --no-default-features --all-targets`: **PASS** (exit `0`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap()` / `.expect(` scan across all 35 modified production `.rs` files: **PASS** (0 violations outside `#[cfg(test)]`)
- Naga WGSL validation: **PASS** (all workspace WGSL shaders validated headlessly)
- `knl-view sources sync`: **PASS** (`80102 files, 4435 symbols, 11445 edges`)

---

## 5. Assumptions and Remaining Risks

- HDR RGBM lightmap textures serialize deterministically as 8-bit RGBA with `hdr_max_range` (default `8.0`) and decode to linear `Rgba16Float` on GPU; baked irradiance values above `hdr_max_range` clamp smoothly at the configured ceiling unless `hdr_max_range` is raised.
- QEF sharp-feature Dual Contouring clamps vertex solutions to `[0, 1]^3` per voxel cell with truncated pseudo-inverse regularization (`qef_threshold`) so near-singular planar regions stay well-conditioned without cell-escape artifacts.
- **AR5** (`au-013` paginated `tessel_change` session token + `TesselChangeHistory` MCP inspect/undo, `au-019` lossy WebP & SSE export progress streaming) remains `PENDING`.
