# Post-v5.9 Projected Decals & Static Draw-Call Batching Plan

**Status:** `DONE` (`C2e–C2f: DONE`, commit `47cc0f7`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian decals & draw-call batching Fase `C2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`4.txt`, `5.txt`).

---

## 1. Tujuan

Menghilangkan *z-fighting* pada detail permukaan (retakan, lumut, noda air) melalui *Projected Decals*, serta menjaga performa viewport di scene kota ratusan mesh lewat *Static Draw-Call Batching* internal.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **C2e** | Projected Decals (`DecalNode`, depth-reconstruct/surface projection, MCP tool `scene_add_decal`) | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`high`** | `DONE` (`47cc0f7`) |
| **C2f** | Static Draw-Call Batching per material di `tessel-render` tanpa merusak hierarki node user | 1 (`render`) | `false` | **`neon`** | **`high`** | `DONE` (`47cc0f7`) |

---

## 3. Rincian Eksekusi

### Fase C2e — Projected Decals (DONE)
1. Tambah `NodeKind::Decal` & `DecalNode` (`crates/tessel-core/src/scene/decal.rs`, `nano.rs`, `state.rs`: `box_extents`, `texture_id` / `DecalPreset::{Crack, Moss, Stain, Custom}`, `opacity`, `blend_mode`, `DecalBlendMode::{Alpha, Multiply, Additive}`), `Command::AddDecalNode`/`UpdateDecalNode` (`bus/scene_cmd.rs`, `revert.rs`, `diff.rs`), helper `select_active_scene_decals` & `quat_from_decal_normal`, serta serde/validasi bundel, prefab, & proyek di `tessel-io`.
2. Render decal via deferred screen-space depth+normal reconstructed `DecalPass` (`crates/tessel-render/src/decal_pass.rs` + `assets/shaders/decal_3d.wgsl`) menggunakan shared 1x `Depth32Float` prepass dengan pipeline `Alpha`/`Multiply`/`Additive`, paritas 1x/4x MSAA tanpa menggeser poligon (*zero z-fighting*), decal wireframe gizmos di `overlay_pass.rs`, serta GPU smoke test `smoke_c2e_projected_decals_crack_moss_stain_zero_zfighting_and_msaa_parity`.
3. Tambah tool MCP `scene_add_decal` (`tools/scene.rs`, `translator/scene.rs`, total **217 MCP tools** / **212 Direct AI**) & dukungan `scene_inspect` / guards (`tools/mod.rs`, `translator/guards.rs`, `mcp/mod.rs`).

### Fase C2f — Static Draw-Call Batching (DONE)
1. Implementasikan static batching internal (`crates/tessel-render/src/static_batch.rs` + integrasi di `ViewportRenderer::sync_scene_with_budget`) yang menggabungkan `>= 2` *static opaque* palette/voxel/custom-material meshes per `GroupArenaKey` dengan shader/material/texture/override state identik ke dalam shared world-baked batch buffers tanpa mengubah struktur `SceneNode` user maupun hasil ekspor glTF.
2. Pertahankan akurasi selection highlight, NPR *Sumi-e* outlines, dan per-node *dirty rebuild* caching, terverifikasi melalui GPU smoke test `smoke_c2f_static_draw_call_batching_reduces_draws_preserves_hierarchy_outlines_and_dirty_rebuild`.

---

## 4. Verification Gates (`47cc0f7`)

1. `cargo fmt --check`: **PASS**
2. `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
3. `cargo test --workspace`: **PASS** (**573/573 passed** — `tessel-core`: 172, `tessel-app`: 135, `tessel-ai`: 122, `tessel-io`: 72, `tessel-render`: 72 including 28/28 `gpu_smoke`)
4. `cargo tree -p tessel-core --depth 1`: **PASS** (`glam`, `serde`, `thiserror` only — headless invariant maintained)
5. `knl-view sources sync`: **PASS** (`74966 files, 3470 symbols, 8838 edges`)
