# Post-v5.9 Loop Cut, Noise Displace, Modifier Stack MCP, Spatial Filter & Auto-Smooth Plan

**Status:** `DONE` (`D1c–D1d: DONE`, Commit `ca13c6c`)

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
| **D1c** | `mesh_loop_cut`, `mesh_displace_noise` (3D Perlin/Simplex), & `auto_smooth_angle_deg` di `mesh_set_shading` | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `DONE` |
| **D1d** | `mesh_list_modifiers` / `mesh_remove_modifier` / `mesh_apply_modifiers`, Spatial Face/Vertex Filter (`normal_dir`, `facing`, `y_range`), & Proportional Editing (`mesh_move_vertices`) | 2 (`core`, `ai`) | `true` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi

### Fase D1c — Loop Cut, Vertex Noise Displace & Auto-Smooth (`DONE`, Commit `ca13c6c`)
1. Tambah `mesh_loop_cut` untuk memotong segmen melingkar pada quad/edge loop.
2. Tambah `mesh_displace_noise` berbasis 3D Perlin/Simplex noise pada posisi vertex untuk batu, uap, dan kontur alami.
3. Tambah `auto_smooth_angle_deg` (mis. `35°–45°`) pada `mesh_set_shading` (`tessel-core` + normal split builder di `tessel-render`).
4. **Implementation Summary**:
   - `tessel-core`: `LoopCutTarget`/`LoopCutParams` (`crates/tessel-core/src/mesh/ops/loop_cut.rs`), `DisplaceNoiseKind` (`Perlin`/`Simplex` 3D) & `DisplaceDirection` (`crates/tessel-core/src/mesh/ops/displace.rs`), `LowPolyMesh::auto_smooth_angle_deg` + angle-based split normals di `to_triangulated_flat`, serta `Command::LoopCutMesh`/`DisplaceMeshNoise`/`SetMeshSmoothShading { auto_smooth_angle_deg }` (+ preservasi di `topology.rs`).
   - `tessel-render` & `tessel-app`: cache fingerprint `local_geo_fp` di `viewport.rs` mencakup `smooth_shading` & `auto_smooth_angle_deg`, GPU smoke `smoke_d1b_and_d1c_radial_array_scatter_instancing_and_auto_smooth_split_normals` (**30/30 `gpu_smoke`**), serta preservasi `auto_smooth_angle_deg` di `toolbar.rs`.
   - `tessel-ai`: tool MCP baru `mesh_loop_cut`, `mesh_displace_noise`, dan perluasan `mesh_set_shading` (`auto_smooth_angle_deg`).

### Fase D1d — Modifier Stack MCP, Spatial Filter & Proportional Edit (`DONE`, Commit `ca13c6c`)
1. Tambah `mesh_list_modifiers`, `mesh_remove_modifier`, dan `mesh_apply_modifiers` di `tessel-ai` / `Command`.
2. Tambah filter spasial opsional (`normal_dir`, `facing`, `y_range`) pada tool seleksi/edit face & vertex.
3. Tambah parameter proportional editing (`falloff_radius`, `falloff_type`: `smooth`/`linear`/`sharp`) pada `mesh_move_vertices`.
4. **Implementation Summary**:
   - `tessel-core`: `Command::RemoveMeshModifier`/`ApplyMeshModifiers`, `MeshSpatialFilter` (`normal_dir`, `facing`, `y_range` di `crates/tessel-core/src/mesh/ops/spatial_select.rs`), dan `ProportionalFalloff` (`Smooth`, `Linear`, `Sharp`) + `move_mesh_vertices_proportional` (`crates/tessel-core/src/mesh/ops/edit.rs`).
   - `tessel-ai`: tool MCP baru `mesh_list_modifiers`, `mesh_remove_modifier`, dan `mesh_apply_modifiers` + View Renderer read-only guard parity di `guards.rs` (total **227 MCP tools** / **222 Direct AI**), parameter proportional editing pada `mesh_move_vertices`, serta filter spasial `normal_dir`/`facing`/`y_range` di `mesh_inspect`, `mesh_list_vertices`, `mesh_set_face_material`, `mesh_extrude_face`, `mesh_inset_face`, `mesh_translate_face`, `mesh_subdivide_face`, `mesh_flip_normals`, `mesh_move_vertices`, dan `mesh_displace_noise`.
   - Verification gates passed (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` **593/593 passed**, `cargo tree -p tessel-core --depth 1` headless invariant); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `ECONNREFUSED`).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
