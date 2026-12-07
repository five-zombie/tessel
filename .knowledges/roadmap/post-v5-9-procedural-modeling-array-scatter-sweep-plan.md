# Post-v5.9 Curve Radii, Array, Scatter & Sweep Modeling Plan

**Status:** `DONE` (`D1a: DONE; D1b: DONE`, Commit `ca13c6c` for `D1b`)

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
| **D1b** | `mesh_array_linear`, `mesh_array_radial`, & `scene_scatter` (jitter rotasi/skala + min spacing) | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi

### Fase D1a — Tapered Curve Tube & Sweep Along Path (`DONE`)
1. Perluas `mesh_create_curve_tube` untuk menerima `radii` per-titik (atau `radius_start`/`radius_end` dengan interpolasi mulus) untuk jari, lengan, urat, dan ranting.
2. Tambah tool Sweep / Extrude Along Path (profil 2D mengikuti kurva/busur 3D dengan frame Frenet/minimized-twist).

### Fase D1b — Array & Controlled Scatter (`DONE`, Commit `ca13c6c`)
1. Tambah `mesh_array_linear` dan `mesh_array_radial` (jumlah, radius, rentang sudut, orientasi mengikuti busur).
2. Tambah `scene_scatter` di dalam area/radius atau sepanjang kurva dengan parameter `random_rotation`, `scale_jitter`, dan `min_spacing`.
3. **Implementation Summary**:
   - `tessel-core`: `LinearArrayParams`, `RadialArrayParams`, & array generators (`crates/tessel-core/src/mesh/ops/array.rs`); `ScatterRegion` (`Disc`, `BoxArea`, `Curve`), `ScatterParams`, & deterministic controlled scatter (`crates/tessel-core/src/scene/scatter.rs`); serta `Command::ArrayLinearMesh`/`ArrayRadialMesh` di Command Bus.
   - `tessel-ai`: tool MCP baru `mesh_array_linear`, `mesh_array_radial`, dan `scene_scatter` (`tools/mesh.rs`, `tools/scene.rs`, `translator/mesh_d1.rs`, `translator/scene.rs`, `guards.rs`).
   - `tessel-render`: GPU instancing smoke test `smoke_d1b_and_d1c_radial_array_scatter_instancing_and_auto_smooth_split_normals` (bagian dari **30/30 `gpu_smoke`**).
   - Verification gates passed (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` **593/593 passed**, `cargo tree -p tessel-core --depth 1` headless invariant); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `ECONNREFUSED`).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
