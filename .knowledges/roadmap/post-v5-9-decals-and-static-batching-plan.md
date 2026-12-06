# Post-v5.9 Projected Decals & Static Draw-Call Batching Plan

**Status:** `PENDING` (`C2e–C2f: PENDING`)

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
| **C2e** | Projected Decals (`DecalNode`, depth-reconstruct/surface projection, MCP tool `scene_add_decal`) | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`high`** | `PENDING` |
| **C2f** | Static Draw-Call Batching per material di `tessel-render` tanpa merusak hierarki node user | 1 (`render`) | `false` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase C2e — Projected Decals (`PENDING`)
1. Tambah node/komponen `Decal` (`box_extents`, `texture_id` / preset `crack`/`moss`/`stain`, `opacity`, `blend_mode`) pada `SceneState` via `Command`.
2. Render decal dengan proyeksi screen-space depth atau mesh-clip tanpa menggeser poligon (*zero z-fighting*).
3. Tambah tool MCP `scene_add_decal`.

### Fase C2f — Static Draw-Call Batching (`PENDING`)
1. Kelompokkan *static opaque meshes* bermaterial dan shader state identik ke batch buffer internal pada `ViewportRenderer::sync_scene` tanpa mengubah struktur `SceneNode` user maupun hasil ekspor glTF.
2. Pastikan selection highlight, outline, dan *dirty rebuild* per-node tetap akurat.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
