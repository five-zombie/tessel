# Post-v5.9 Curve Radii, Array, Scatter & Sweep Modeling Plan

**Status:** `PARTIAL` (`D1a: DONE; D1b: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Sumber**: Pecahan bagian generator prosedural Fase `D1` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `4.txt`, `5.txt`).

---

## 1. Tujuan

Menghilangkan perhitungan koordinat manual (`sin/cos` / ring loft) saat membangun bentuk organik meruncing, deretan pilar/tembok melingkar, *lis* arsitektur, dan penebaran prop alami di scene.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **D1a** | `radii` per-titik di `mesh_create_curve_tube` & Sweep / Extrude Along Path | 2 (`core`, `ai`) | `true` | **`neon`** | **`medium`** | `DONE` |
| **D1b** | `mesh_array_linear`, `mesh_array_radial`, & `scene_scatter` (jitter rotasi/skala + min spacing) | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase D1a — Tapered Curve Tube & Sweep Along Path (`DONE`)
1. Perluas `mesh_create_curve_tube` untuk menerima `radii` per-titik (atau `radius_start`/`radius_end` dengan interpolasi mulus) untuk jari, lengan, urat, dan ranting.
2. Tambah tool Sweep / Extrude Along Path (profil 2D mengikuti kurva/busur 3D dengan frame Frenet/minimized-twist).

### Fase D1b — Array & Controlled Scatter (`PENDING`)
1. Tambah `mesh_array_linear` dan `mesh_array_radial` (jumlah, radius, rentang sudut, orientasi mengikuti busur).
2. Tambah `scene_scatter` di dalam area/radius atau sepanjang kurva dengan parameter `random_rotation`, `scale_jitter`, dan `min_spacing`.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
