# Post-v5.9 Audit Remaining Closure & Enhancements Plan

**Status:** `IN_PROGRESS` (`AR1–AR2: DONE`; `AR3.1–AR3.2: DONE`; `AR3.3, AR4–AR5: PENDING`)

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
| **AR3** | Rendering, Shader & GPU Pipeline Enhancements (`au-007`, `au-008`, `au-014`–`au-016`, `au-020`, `au-021`, `au-023`, `au-027`) | 2 (`render`, `core`) | `false` | `high` | `high` | **`neon`** | **`xhigh`** | `PARTIAL` (`AR3.1–AR3.2: DONE`, `AR3.3: PENDING`) |
| **AR4** | Geometry, Baking & glTF I/O Enhancements (`au-021`, `au-022`, `au-024`–`au-028`) | 2 (`core`, `io`) | `true` | `high` | `medium` | **`neon`** | **`xhigh`** | `PENDING` |
| **AR5** | MCP Server Session Token, History Inspect/Undo, Lossy WebP & Export SSE (`au-013`, `au-019`) | 2 (`ai`, `app`) | `true` | `medium` | `medium` | **`neon`** | **`medium`** | `PENDING` |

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

### Fase AR3 — Rendering, Shader & GPU Pipeline Enhancements (`PARTIAL` — `AR3.1–AR3.2: DONE`, `AR3.3: PENDING`)
1. **GPU Culling, Arena & Skinning (`AR3.1`, `au-007`, `au-008`, `au-020` — `DONE`)**:
   - `IndirectDrawPool` (`multi_draw_indexed_indirect` dengan fallback `draw_indexed_indirect`/`draw_indexed`), per-arena frustum culling (`FrustumPlanes::intersects_aabb`), dan `SoftwareHiZBuffer` (`64×32` 6-mip max-depth pyramid dengan `rasterize_convex_poly_inner_conservative`) untuk multi-wall combined occlusion culling (`>= 2` occluders).
   - Compute-shader LBS `GpuSkinningPool` (`gpu_skinning.wgsl`) tanpa *re-upload* vertex CPU, `SlabAllocator` sub-allocation + GPU-to-GPU `compact()` pada `GroupArenaPool`, serta 2-layer `Depth32Float` `D2Array` directional cascade shadow map Near (`0–10m`) / Mid (`0–45m`) dengan `LightingSettings::{shadow_cascade_enabled, shadow_cascade_split_m}` (terverifikasi via `smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows`, dicatat di [`.knowledges/roasted/phase-ar3-1-2-audit_v1.md`](../roasted/phase-ar3-1-2-audit_v1.md)).
2. **SSAO, Dissolve, Reflections, DoF & Post-Process (`AR3.2`, `au-014`–`au-016` — `DONE`)**:
   - Half-resolution SSAO (`ssao_half_res`) dengan joint depth/normal bilateral upsample (`ssao_upsample.wgsl`), alpha-mask cutout & 3D noise dissolve discard pada prepass SSAO (`ssao_gbuffer_cutout.wgsl`), serta pemisahan modulasi ambient/IBL-only di `mesh_3d.wgsl`.
   - Evaluasi alpha cutout & noise dissolve di `shadow_depth_dissolve.wgsl` serta HDR emissive dissolve burn-edge VFX (`eval_dissolve_burn_edge`, `MaterialUniform` 192B, Palette Material LUT Row 3).
   - Arbitrary/tilted-plane Householder reflection (`compute_arbitrary_planar_reflection_matrix`) + multi-mip (`PLANAR_REFL_MAX_MIPS = 5`) roughness blur (`planar_mip_blur.wgsl`), half-res bokeh DoF (`dof_half.wgsl`) dengan depth-aware bilateral upsample (`post_composite.wgsl`), serta undoable `ColorGradingLut3D` (`.cube` parser/validator `2..=65` & `texture_3d<f32>` `lut_intensity`) dengan parity bypass Draft/Clay/NPR (terverifikasi via `smoke_ar3_2_ssao_halfres_cutout_ambient_split_dissolve_shadow_burn_edge_tilted_planar_halfres_dof_and_cube_lut`, dicatat di [`.knowledges/roasted/phase-ar3-1-2-audit_v1.md`](../roasted/phase-ar3-1-2-audit_v1.md)).
3. **Decals, Triplanar, Live Modifiers & HDR Lightmap (`AR3.3`, `au-020`, `au-021`, `au-023`, `au-027` — `PENDING`)**:
   - Upload *custom image texture* pada `DecalNode::texture_id` dan *normal-map blending* pada `DecalPass`.
   - Opsi *local-space triplanar mapping* untuk mesh bergerak/beranimasi, *live non-destructive modifier stack preview* sebelum `mesh_apply_modifiers`, serta dukungan HDR RGBM/`Rgba16Float` *lightmap* untuk intensitas GI `> 1.0`.

### Fase AR4 — Geometry, Baking & glTF I/O Enhancements (`PENDING`)
1. **Material Bake & glTF Export (`au-021`, `au-028`)**:
   - Ekspor *roughness map* per-texel (`ORM`) pada `tessel-io` glTF 2.0 saat `roughness_variation > 0`.
   - *Re-baking* normal map ruang tangen untuk mesh LOD rendah (`D3b`) dan peringatan otomatis bila estimasi memori tekstur melewati target VRAM preset engine di `mesh_preflight`.
2. **Scatter, CSG & Voxel Remesh (`au-022`, `au-024`, `au-025`)**:
   - *Per-instance color tint jitter* pada `scene_scatter` via `InstanceRaw::inst_color_tint` + akselerasi *spatial grid* Poisson-disc untuk `> 512` *instance*.
   - *Coplanar quad re-merging* pada hasil CSG Boolean (`au-024`) agar lebih bersih untuk `mesh_loop_cut`, serta opsi QEF *sharp-feature* Dual Contouring untuk *hard-surface* voxel (`au-025`).
3. **Rayon Parallelization & UV/GI Quality (`au-026`, `au-027`)**:
   - Paralelisasi LSCM *chart flattening* lintas pulau via Rayon untuk mesh `> 30k` segitiga serta opsi margin pulau UV berbasis piksel target (`margin_px`).
   - Paralelisasi rasterisasi & *raytrace texel* `bake_gi.rs` untuk *lightmap* `>= 512px` serta opsi GI *2nd bounce*.

### Fase AR5 — MCP Server & Streaming Enhancements (`PENDING`)
1. **Scalable `tessel_change` & History (`au-013`, `tessel-ai`)**:
   - *Server-side paginated session token* untuk `tessel_change` berkapasitas ribuan target agar klien tidak perlu mengirim ulang array `targets` di tiap halaman.
   - Ekspos inspeksi/undo per-grup `TesselChangeHistory` via MCP.
2. **Payload Compression & Export Progress (`au-019`, `tessel-ai`, `tessel-app`)**:
   - Dukungan *lossy WebP* (`quality 1..=100`) di `encode_rgba_image` dan *streaming progress* SSE opsional untuk ekspor bundel besar (`project_export` / `project_convert_legacy`).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
