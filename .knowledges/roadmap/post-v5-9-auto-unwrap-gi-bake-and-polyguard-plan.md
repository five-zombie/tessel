# Post-v5.9 Polycount Guard, Auto-Unwrap UV & Single-Bounce GI Bake Plan

**Status:** `IN_PROGRESS` (`D2c: DONE`, commit `3f3edb8`; `D2d: PENDING`)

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
| **D2c** | Polycount Guard pada operasi berat (`mesh_smooth_subdivide`, bake, remesh) & `mesh_unwrap_auto` (angle-based + island packing) | 3 (`core`, `ai`, `app`) | `true` | **`neon`** | **`high`** | `DONE` (`3f3edb8`) |
| **D2d** | CPU Single-Bounce GI Lightmap / Vertex Bounce Bake (`mesh_bake_maps` extension) & preview binding | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase D2c — Polycount Guard & Auto-Unwrap UV (`DONE` — commit `3f3edb8`)
1. Tambah batas aman / warning terstruktur (*Polycount Guard*) pada `mesh_smooth_subdivide`, baker tekstur, dan remesh agar tidak meledakkan jumlah segitiga.
2. Tambah `mesh_unwrap_auto` berbasis *angle threshold* + *island packing* sehingga hasil Smart Material & 3D paint bebas tumpang-tindih UV.
3. **Implementation & Verification Summary**:
   - `tessel-core`: `CoreError::PolycountGuardExceeded`, `crates/tessel-core/src/mesh/polyguard.rs` (`PolyGuardSeverity`/`PolyGuardWarning`/`PolyGuardReport`, `estimate_smooth_subdivide_counts`, `evaluate_smooth_subdivide_guard`, `evaluate_texture_bake_guard`, `estimate_voxel_remesh_counts`, `evaluate_voxel_remesh_guard`, `evaluate_bridge_remesh_guard`, `check_generated_triangle_limit`; defaults warn `16_000` / hard `65_536` / abs `250_000` tris & `3_000_000_000` bake ray-BVH budget), `crates/tessel-core/src/mesh/ops/auto_unwrap.rs` (`AutoUnwrapParams`/`AutoUnwrapReport`, `auto_unwrap_mesh`, `audit_mesh_uvs` — angle-based region growing + cone limit + LSCM Jacobi-PCG conformal flattening + foldover/self-overlap recursive bisection + 2D convex-hull OBB rotation + texel density equalization + Skyline Bottom-Left island packing + exact 2D SAT overlap audit), `Command::AutoUnwrapMesh`, `max_triangles` support on `Command::SmoothSubdivideMesh`/`BakeParams`/`SmartMaterialParams`/`VoxelRemeshParams`/`MeshBridgeParams`, & `smooth_subdivide_mesh_with_limit`.
   - `tessel-ai`: new MCP tool `mesh_unwrap_auto` (total **231 MCP tools** / **226 Direct AI**), `max_triangles` & structured `warnings`/`polyguard` metadata on `mesh_smooth_subdivide`, `mesh_bake_maps`, `mesh_fill_smart_material`, `mesh_fill_pattern`, `voxel_convert_to_lowpoly`, & `mesh_bridge`, `POLYCOUNT_LIMIT_EXCEEDED` structured error & hint (`error.rs`), `guards.rs` fix for `mesh_smooth_subdivide` `iterations` + exact subdivision estimation, heavy HTTP timeout classification (`mesh_unwrap_auto`, `mesh_smooth_subdivide` in `mcp/http.rs`), MCP instructions (`mcp/mod.rs`), and unit tests (`phase_d2c_auto_unwrap_and_polyguard_mcp_roundtrip_warnings_and_blocks` in `translator/mesh_d2.rs` & `translator/tests.rs`).
   - `tessel-app`: `toolbar.rs` `Command::SmoothSubdivideMesh { node_id, max_triangles: None }`.
   - Verification gates: `cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS, `cargo test --workspace` **624/624 passed** (`tessel-core`: 213, `tessel-app`: 135, `tessel-ai`: 128 [124 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 73 [72 lib + 1 `parser_fuzz_smoke`], `tessel-render`: 75 [44 lib + **31/31 `gpu_smoke`**]), `cargo tree -p tessel-core --depth 1` headless invariant PASS; `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `ECONNREFUSED`).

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
