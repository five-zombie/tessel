# Post-v5.9 Polycount Guard, Auto-Unwrap UV & Single-Bounce GI Bake Plan

**Status:** `PENDING` (`D2c–D2d: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian proteksi poligon, UV & lightmap bake Fase `D2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`5.txt`, `8.txt`, `9.txt`).

---

## 1. Tujuan

Mencegah ledakan poligon yang membuat aplikasi *freeze*, mengotomatiskan pemetaan UV berbasis sudut untuk mesh organik hasil sculpting, serta memperluas CPU baker dengan *single-bounce GI lightmap*.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **D2c** | Polycount Guard pada operasi berat (`mesh_smooth_subdivide`, bake, remesh) & `mesh_unwrap_auto` (angle-based + island packing) | 2 (`core`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |
| **D2d** | CPU Single-Bounce GI Lightmap / Vertex Bounce Bake (`mesh_bake_maps` extension) & preview binding | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase D2c — Polycount Guard & Auto-Unwrap UV (`PENDING`)
1. Tambah batas aman / warning terstruktur (*Polycount Guard*) pada `mesh_smooth_subdivide`, baker tekstur, dan remesh agar tidak meledakkan jumlah segitiga.
2. Tambah `mesh_unwrap_auto` berbasis *angle threshold* + *island packing* sehingga hasil Smart Material & 3D paint bebas tumpang-tindih UV.

### Fase D2d — Single-Bounce GI Lightmap Bake (`PENDING`)
1. Perluas CPU baker (`mesh_bake_maps`) untuk menghitung cahaya langsung + 1 pantulan (*single-bounce GI*) ke tekstur *lightmap* atau *vertex color*.
2. Pastikan hasil bake kompatibel dengan viewport renderer dan ekspor `.glb`.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
