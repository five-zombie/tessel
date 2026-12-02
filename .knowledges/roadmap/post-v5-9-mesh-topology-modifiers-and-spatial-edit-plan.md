# Post-v5.9 Loop Cut, Noise Displace, Modifier Stack MCP, Spatial Filter & Auto-Smooth Plan

**Status:** `PENDING` (`D1c–D1d: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Sumber**: Pecahan bagian topologi, modifier & seleksi spasial Fase `D1` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`5.txt`, `7.txt`, `8.txt`, `9.txt`).

---

## 1. Tujuan

Melengkapi operasi edit mesh *low-mid poly* agar AI dan user bisa memotong loop segmen, menambah variasi noise pada vertex, mengelola modifier stack via MCP, memilih face/vertex secara spasial, dan menjaga tepi keras arsitektur.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **D1c** | `mesh_loop_cut`, `mesh_displace_noise` (3D Perlin/Simplex), & `auto_smooth_angle_deg` di `mesh_set_shading` | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |
| **D1d** | `mesh_list_modifiers` / `mesh_remove_modifier` / `mesh_apply_modifiers`, Spatial Face/Vertex Filter (`normal_dir`, `facing`, `y_range`), & Proportional Editing (`mesh_move_vertices`) | 2 (`core`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase D1c — Loop Cut, Vertex Noise Displace & Auto-Smooth (`PENDING`)
1. Tambah `mesh_loop_cut` untuk memotong segmen melingkar pada quad/edge loop.
2. Tambah `mesh_displace_noise` berbasis 3D Perlin/Simplex noise pada posisi vertex untuk batu, uap, dan kontur alami.
3. Tambah `auto_smooth_angle_deg` (mis. `35°–45°`) pada `mesh_set_shading` (`tessel-core` + normal split builder di `tessel-render`).

### Fase D1d — Modifier Stack MCP, Spatial Filter & Proportional Edit (`PENDING`)
1. Tambah `mesh_list_modifiers`, `mesh_remove_modifier`, dan `mesh_apply_modifiers` di `tessel-ai` / `Command`.
2. Tambah filter spasial opsional (`normal_dir`, `facing`, `y_range`) pada tool seleksi/edit face & vertex.
3. Tambah parameter proportional editing (`falloff_radius`, `falloff_type`: `smooth`/`linear`/`sharp`) pada `mesh_move_vertices`.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
