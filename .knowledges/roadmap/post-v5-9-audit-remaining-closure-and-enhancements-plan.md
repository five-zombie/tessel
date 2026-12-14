# Post-v5.9 Audit Remaining Closure & Enhancements Plan

**Status:** `DONE` (`AR1–AR5: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Catatan Routing per Sub-Fase**:
> - **`AR1`**: Cukup **`hydrogen`** (`crates_touched: 0` [audit & dokumentasi `.knowledges/`], `contract_change: false`, `complexity: low`, `risk: low` — eksekusi audit formal atas 27 entri `au-001`–`au-003` & `au-005`–`au-028` di `.knowledges/audit-remaining.md` serta sinkronisasi `knl-view sources sync`).
> - **`AR2`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-io`, `tessel-app`], `contract_change: true`, `complexity: medium`, `risk: high` — hardening keamanan *legacy converter* `.tessel` v1/v2 [symlink `.bak`, ZIP path traversal, *flattening* scene besar], flag CLI `--format asset|studio`, serta uji interop `.glb` & *clean-machine* rilis).
> - **`AR3`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-render`, `tessel-core`], `contract_change: false`, `complexity: high`, `risk: high` — *indirect multi-draw* & Hi-Z occlusion culling, GPU skinning, *half-res* SSAO/DoF, *shadow-dissolve*, *tilted planar reflection*, 3D LUT `.cube`, *custom decal texture* + normal blending, *local-space triplanar*, *live modifier preview*, dan HDR lightmap).
> - **`AR4`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-io`], `contract_change: true`, `complexity: high`, `risk: medium` — ORM roughness map glTF, *scatter tint jitter* + spatial grid, *coplanar quad re-merge* CSG, QEF Dual Contouring, paralelisasi Rayon LSCM & GI bake + 2nd bounce, LOD normal re-bake, dan warning VRAM di `mesh_preflight`).
> - **`AR5`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-ai`, `tessel-app`], `contract_change: true`, `complexity: medium`, `risk: medium` — *server-side paginated session token* untuk `tessel_change`, ekspos `TesselChangeHistory` per-grup via MCP, *lossy WebP* di `encode_rgba_image`, dan SSE progress streaming untuk ekspor besar).

---

## 1. Konteks & Pemetaan dari `.knowledges/audit-remaining.md`

Dokumen ini mengangkat seluruh item belum tuntas (`rules <root>/audit.md: 0`, `raw audit & no knl-view: 0`, serta `potensi` peningkatan) dari [`.knowledges/audit-remaining.md`](../audit-remaining.md) (`au-001`–`au-028`) yang belum tercakup oleh 3 plan `PENDING` lainnya:
- Item GUI *organizer* & *drag-and-drop import* (`au-011`, `au-012`) telah digabungkan ke [`post-v5-9-studio-organizer-and-strict-group-import-plan.md`](./post-v5-9-studio-organizer-and-strict-group-import-plan.md) (`SO3`).
- Item *viewport gizmo*, kamera, & kontrol edit interaktif (`au-009`, `au-012`, `au-020`, `au-023`–`au-026`) telah digabungkan ke [`post-v5-9-human-friendly-gui-ergonomics-plan.md`](./post-v5-9-human-friendly-gui-ergonomics-plan.md) (`UX1`, `UX2`, `UX4`).
- Item panel Inspector, Timeline, Status Bar, & Export Dialog (`au-011`, `au-015`, `au-017`, `au-020`–`au-022`, `au-027`–`au-028`) telah digabungkan ke [`post-v5-9-studio-ui-layout-and-view-menu-plan.md`](./post-v5-9-studio-ui-layout-and-view-menu-plan.md) (`UL3`, `UL4`).
- Catatan: `au-004` (*pending scope* `MF3–MF6`) telah diselesaikan dan digantikan oleh `au-005`–`au-013`.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **AR1** | Audit Formal (`au-001`–`au-003`, `au-005`–`au-028`: `rules audit.md` + `raw audit`) & `knl-view sources sync` | 0 (docs) | `false` | `low` | `low` | **`hydrogen`** | **`medium`** | `DONE` |
| **AR2** | Security Hardening Converter v1/v2 (`au-003`), `tessel batch --format`, Interop `.glb` & Clean-Machine QA (`au-018`) | 2 (`io`, `app`) | `true` | `medium` | `high` | **`neon`** | **`medium`** | `DONE` |
| **AR3** | Rendering, Shader & GPU Pipeline Enhancements (`au-007`, `au-008`, `au-014`–`au-016`, `au-020`, `au-021`, `au-023`, `au-027`) | 2 (`render`, `core`) | `true` | `high` | `high` | **`neon`** | **`xhigh`** | `DONE` |
| **AR4** | Geometry, Baking & glTF I/O Enhancements (`au-021`, `au-022`, `au-024`–`au-028`) | 2 (`core`, `io`) | `true` | `high` | `medium` | **`neon`** | **`xhigh`** | `DONE` |
| **AR5** | MCP Server Session Token, History Inspect/Undo, Lossy WebP & Export SSE (`au-013`, `au-019`) | 4 (`core`, `render`, `ai`, `app`) | `true` | `medium` | `medium` | **`neon`** | **`medium`** | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase AR1 — Formal Audit Closure & `knl-view` Sync (`DONE`)
1. Audit formal (`rules <root>/audit.md` dan `raw audit & no knl-view`) telah dijalankan untuk seluruh 27 entri aktif `au-001`–`au-003` & `au-005`–`au-028` di [`.knowledges/audit-remaining.md`](../audit-remaining.md), seluruh flag diperbarui `0` → `1`, dan temuan diringkas di `notes` (0 `unwrap()`/`expect()` di kode produksi 5 crate, `tessel-core` headless `glam`/`serde`/`thiserror`, determinisme glTF & `DeltaJournal`, guard `ViewRendererReadOnly` & `-32001` `TIMEOUT`, budget arena `<= 32 ref/frame`, `OutlinerRowCache`; catatan `PARTIAL` pada `au-003` converter v1/v2 diteruskan ke `AR2`, serta catatan minor `scene_batch(dry_run: true)` di `au-013` & `active_decals` di `draft_mode` di `au-020`).
2. Daemon AnchorDB lokal aktif dan `knl-view sources sync` selesai sinkron (`75049 files, 4146 symbols, 10697 edges`), menutup catatan tertunda pada `au-009`, `au-010`, `au-022`–`au-028`.

### Fase AR2 — Legacy Converter Security Hardening & Batch/Interop QA (`DONE`)
1. **Security & Adversarial Edge-Cases (`au-003`, `tessel-io`)**:
   - Lindungi `convert_legacy_tessel` terhadap *symlinked `.bak` destination*, *path traversal* pada entri ZIP legacy, dan *edge-case flattening* grup *mixed-scene* berukuran besar (`VERIFIED` via `ar2_converter_skips_dangling_bak_symlink_and_rejects_dangling_output_symlink`, `ar2_converter_rejects_zip_traversal_oversized_manifest_and_bad_thumbnail`, `ar2_converter_mixed_scene_topological_flattening_and_world_transform_preservation`).
2. **CLI & Release Interop QA (`au-018`, `tessel-app`, `tester-kit`)**:
   - Tambah flag eksplisit `--format asset|studio` pada `tessel batch --save` untuk membuat bundel direktori v3 `.tessel` tanpa mengandalkan ekstensi (`verify_t3.py` 13/13).
   - Integrasikan uji interop `.glb` *headless* (Godot 4.7.2 headless import `PASS` via `verify_glb_interop.py`) dan *smoke test clean-machine* Windows/macOS di pipeline rilis `.github/workflows/cd.yml` (recorded in `.knowledges/roasted/phase-ar2-audit_v1.md`).

### Fase AR3 — Rendering, Shader & GPU Pipeline Enhancements (`DONE`)
1. **GPU Culling, Arena & Skinning (`AR3.1`, `au-007`, `au-008`, `au-020` — `DONE`)**:
   - `IndirectDrawPool` (`multi_draw_indexed_indirect` dengan fallback `draw_indexed_indirect`/`draw_indexed`), per-arena frustum culling (`FrustumPlanes::intersects_aabb`), dan `SoftwareHiZBuffer` (`64×32` 6-mip max-depth pyramid dengan `rasterize_convex_poly_inner_conservative`) untuk multi-wall combined occlusion culling (`>= 2` occluders).
   - Compute-shader LBS `GpuSkinningPool` (`gpu_skinning.wgsl`) tanpa *re-upload* vertex CPU, `SlabAllocator` sub-allocation + GPU-to-GPU `compact()` pada `GroupArenaPool`, serta 2-layer `Depth32Float` `D2Array` directional cascade shadow map Near (`0–10m`) / Mid (`0–45m`) dengan `LightingSettings::{shadow_cascade_enabled, shadow_cascade_split_m}` (terverifikasi via `smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows`, dicatat di [`.knowledges/roasted/phase-ar3-1-2-audit_v1.md`](../roasted/phase-ar3-1-2-audit_v1.md)).
2. **SSAO, Dissolve, Reflections, DoF & Post-Process (`AR3.2`, `au-014`–`au-016` — `DONE`)**:
   - Half-resolution SSAO (`ssao_half_res`) dengan joint depth/normal bilateral upsample (`ssao_upsample.wgsl`), alpha-mask cutout & 3D noise dissolve discard pada prepass SSAO (`ssao_gbuffer_cutout.wgsl`), serta pemisahan modulasi ambient/IBL-only di `mesh_3d.wgsl`.
   - Evaluasi alpha cutout & noise dissolve di `shadow_depth_dissolve.wgsl` serta HDR emissive dissolve burn-edge VFX (`eval_dissolve_burn_edge`, `MaterialUniform` 192B, Palette Material LUT Row 3).
   - Arbitrary/tilted-plane Householder reflection (`compute_arbitrary_planar_reflection_matrix`) + multi-mip (`PLANAR_REFL_MAX_MIPS = 5`) roughness blur (`planar_mip_blur.wgsl`), half-res bokeh DoF (`dof_half.wgsl`) dengan depth-aware bilateral upsample (`post_composite.wgsl`), serta undoable `ColorGradingLut3D` (`.cube` parser/validator `2..=65` & `texture_3d<f32>` `lut_intensity`) dengan parity bypass Draft/Clay/NPR (terverifikasi via `smoke_ar3_2_ssao_halfres_cutout_ambient_split_dissolve_shadow_burn_edge_tilted_planar_halfres_dof_and_cube_lut`, dicatat di [`.knowledges/roasted/phase-ar3-1-2-audit_v1.md`](../roasted/phase-ar3-1-2-audit_v1.md)).
3. **Decals, Triplanar, Live Modifiers & HDR Lightmap (`AR3.3`, `au-020`, `au-021`, `au-023`, `au-027` — `DONE`)**:
   - Upload *custom image texture* & *tangent-space normal map* (`DecalNode::{custom_texture, normal_map, normal_strength}`, `SceneState::{decal_textures, decal_normal_maps, resolve_decal_textures}`, undoable `Command::SetDecalTexture`) dengan `(blend_mode, tex_key)` batching di `DecalPass::sync_scene_textures`, `GpuDecalEntry` 192B, dan *normal-map + finite-difference bump blending* di `decal_3d.wgsl` (`ar3_3_decal_texture_command_resolve_and_undo_roundtrip`).
   - *Local-space triplanar mapping* (`MeshMaterial::triplanar_local_space` pada `MaterialUniform.billboard_params[1]`, proyeksi lokal + re-transform normal `local_axis_{x,y,z}`, dan eksklusi dari *world-baked static batching* untuk mencegah *texture swimming*), *live non-destructive modifier stack preview* di `viewport.rs` (`hash_mesh_modifiers`, `evaluate_modifier_stack` saat `has_active_modifiers`), serta HDR RGBM/`Rgba16Float` *lightmap* (`encode_rgbm_hdr`, `decode_rgbm_hdr`, `DEFAULT_HDR_LIGHTMAP_RANGE = 8.0`, `dilate_hdr_linear`, `upload_optional_hdr_rgbm_lightmap_texture`) untuk intensitas GI `> 1.0` (`ar3_3_hdr_rgbm_lightmap_codec_and_bake_preserve_irradiance_above_one` & `smoke_ar3_3_decal_custom_tex_normal_blend_local_triplanar_live_modifiers_and_hdr_lightmap`, dicatat di [`.knowledges/roasted/phase-ar3-3-ar4-audit_v1.md`](../roasted/phase-ar3-3-ar4-audit_v1.md)).

### Fase AR4 — Geometry, Baking & glTF I/O Enhancements (`DONE`)
1. **Material Bake & glTF Export (`AR4.1`, `au-021`, `au-028` — `DONE`)**:
   - Ekspor *roughness map* per-texel (`ORM`: `R=AO, G=Roughness, B=Metallic` via `pack_orm_texture` + shared `occlusionTexture`) pada `tessel-io` glTF 2.0 saat `roughness_variation > 0` (`SmartMaterialOutput::roughness_map`, `LowPolyMesh::roughness_map`, undoable `Command::SetMeshRoughnessMap`, `ar4_1_roughness_variation_generates_per_texel_roughness_map`).
   - *Re-baking* normal map ruang tangen untuk mesh LOD rendah (`rebake_lod_tangent_normal_map` dengan bidirectional BVH cage raycasts + `GlbExportOptions::{rebake_lod_normals, lod_normal_resolution}` -> `normalTexture`, `ar4_1_rebake_lod_tangent_normal_map_transfers_highpoly_normals`, `ar4_1_glb_exports_orm_roughness_map_and_rebaked_lod_normals`) serta peringatan VRAM preset (`PreflightVramPreset`, `SceneBudgetReport::vram_budget_bytes`, `TEXTURE_VRAM_BUDGET` via `preflight_check_scene_with_options`, `ar4_1_preflight_warns_when_texture_memory_exceeds_vram_preset`).
2. **Scatter, CSG & Voxel Remesh (`AR4.2`, `au-022`, `au-024`, `au-025` — `DONE`)**:
   - *Per-instance color tint jitter* (`ScatterParams::color_tint_jitter`, `SceneState::mesh_instance_tints`, undoable `Command::SetMeshInstanceTints` -> `InstanceRaw::inst_color_tint`) + akselerasi *spatial grid* `PoissonSpatialGrid` untuk `> 512` *instance* (`MAX_SCATTER_COUNT = 4096`, `ar4_2_spatial_grid_poisson_disc_scales_above_512_with_color_tint_jitter`).
   - *Coplanar quad re-merging* pada hasil CSG Boolean (`remerge_coplanar_quads`, `ar4_2_csg_boolean_remerges_coplanar_quads_for_clean_topology`) dan opsi QEF *sharp-feature* Dual Contouring (`VoxelRemeshParams::{sharp_features, qef_threshold}`, `solve_qef_sharp_feature`, `ar4_2_qef_sharp_feature_dual_contouring_preserves_crisp_cube_corners`).
3. **Rayon Parallelization & UV/GI Quality (`AR4.3`, `au-026`, `au-027` — `DONE`)**:
   - Fitur opsional `parallel = ["dep:rayon"]` (`default = []`) di `tessel-core` dengan menjaga *headless invariant* (`glam`, `serde`, `thiserror`), paralelisasi LSCM *chart flattening* (`PARALLEL_LSCM_TRIANGLE_THRESHOLD = 30_000`) + `AutoUnwrapParams::{margin_px, target_texture_size, effective_island_margin}` (`ar4_3_margin_px_and_target_texture_size_resolve_exact_margin_without_overlap`).
   - Paralelisasi rasterisasi & *raytrace texel* `bake_gi.rs` (`>= 512px`) serta opsi GI *2nd bounce* (`GiBakeParams::bounces` `1..=2`, `eval_second_bounce_irradiance`, `ar4_3_second_bounce_gi_propagates_indirect_energy_deterministically`; seluruh AR4.1–AR4.3 dicatat di [`.knowledges/roasted/phase-ar3-3-ar4-audit_v1.md`](../roasted/phase-ar3-3-ar4-audit_v1.md)).

### Fase AR5 — MCP Server & Streaming Enhancements (`DONE`)
1. **Scalable `tessel_change` Session Token & Per-Group `TesselChangeHistory` MCP (`au-013`, `tessel-core`, `tessel-ai`, `tessel-app` — `DONE`)**:
   - `TesselChangeSessionStore` (`crates/tessel-ai/src/change_session_store.rs`) dengan TTL `300s`, batas `16_384` target, `16` sesi global / `4` per owner, `8 MiB` / `32 MiB` byte cap, token `getrandom` `tchg_<seq>_<16hex>`, serta isolasi workspace `constant_time_eq` dengan pesan not-found identik (`ar5_change_session_store_creates_resumes_advances_retires_and_isolates_owners`).
   - Parameter `session_token` (zero-clone `Arc<Vec<Value>>`, auto-tracking `next_cursor`, auto-retire saat selesai) dan `persist_session` pada `tessel_change`, terhubung lewat `McpServer::change_sessions`, `McpDispatchOptions::change_sessions`, dan `TabSession::mcp_change_sessions` (`ar5_tessel_change_session_token_paginates_without_resending_targets_and_isolates_workspaces`).
   - `TurnSummary`, `GroupChangeSummary`, dan `TesselChangeHistory::{clear, record_committed_turn, inspect_groups, undo_group, redo_group}` tertanam di `HistoryStack` (`tessel-core`) dengan global `undo()` melompati blok `SceneBurst` kosong, serta tool MCP baru `tessel_change_history` (`inspect` diizinkan di `View Renderer`, `undo`/`redo` diblokir `VIEW_RENDERER_READ_ONLY`, total **233 MCP tools** / **228 Direct AI** via `tool_definitions_has_233_unique_tools`, `ar5_per_group_undo_redo_and_inspect_isolate_groups_cleanly`, `ar5_tessel_change_history_mcp_inspect_undo_redo_per_group_and_view_renderer_guard`).
2. **Lossy WebP & Optional SSE Export Progress Streaming (`au-019`, `tessel-render`, `tessel-ai`, `tessel-app` — `DONE`)**:
   - `webp = { version = "0.3", default-features = false }` khusus di `tessel-render` (`tessel-core` tetap strictly headless `glam`/`serde`/`thiserror`); `encode_rgba_image` menghasilkan lossy VP8 WebP untuk `quality 1..=99` dan lossless VP8L untuk `quality == 100` (`ar5_lossy_webp_respects_quality_and_compresses_smaller_than_lossless`).
   - Propagasi `McpDispatchOptions::progress_tx` (`Option<&mpsc::SyncSender<McpProgressUpdate>>`) ke `TranslatorRuntime` dan `project::execute`, memancarkan milestone SSE `notifications/progress` monotonik untuk `project_export` (`0..=3`) dan `project_convert_legacy` (`0..=3` atau `0..=4` dengan `open_after`, `ar5_project_export_and_convert_legacy_stream_sse_progress_notifications`; dicatat di [`.knowledges/roasted/phase-ar5-audit_v1.md`](../roasted/phase-ar5-audit_v1.md)).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
