# Post-v5.9 Post-Process Color Grading, Vignette, DoF & Reflections Plan

**Status:** `PENDING` (`C2c–C2d: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Sumber**: Pecahan bagian post-process & refleksi Fase `C2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`4.txt`, `5.txt`, `9.txt`).

---

## 1. Tujuan

Menyatukan tone warna scene lewat *color grading*, *vignette*, dan *Depth of Field* ringan di post-process, serta menambahkan refleksi cubemap/planar dan *anisotropic filtering* untuk air, logam, dan tekstur jalan/jeruji.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **C2c** | Color Grading (`contrast`, `saturation`, `split_toning`), Vignette & Depth of Field pada `scene_set_post_process` | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`high`** | `PENDING` |
| **C2d** | Sky/Cubemap & Planar Reflection + Mipmapping & Anisotropic Filtering di viewport | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase C2c — Color Grading, Vignette & DoF (`PENDING`)
1. Perluas `PostProcessSettings` di `tessel-core` dengan `contrast`, `saturation`, `shadow_tint`, `highlight_tint`, `vignette_strength`, `dof_enabled`, `dof_focus_distance`, dan `dof_aperture`.
2. Implementasikan di HDR post-process / ACES tone-map shader `tessel-render`.
3. Sinkronkan `scene_set_post_process` di `tessel-ai`.

### Fase C2d — Reflections, Mipmapping & Anisotropic Filtering (`PENDING`)
1. Aktifkan mipmap chain generation & `anisotropy_clamp` sampler pada tekstur mesh/viewport di `tessel-render` untuk menghilangkan *shimmering* pada sudut kamera rendah.
2. Tambah reflection probe / planar reflection sederhana untuk permukaan air dan logam ber-*roughness* rendah.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
