# Post-v5.9 CSG Boolean, Sculpt Brushes, Organic Remesh & Billboards Plan

**Status:** `DONE` (`D2a: DONE`, commit `2baab01`; `D2b: DONE`, commit `b49a4a6`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian geometri & sculpting Fase `D2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `6.txt`, `7.txt`, `8.txt`).

---

## 1. Tujuan

Memungkinkan pemotongan/penggabungan solid (*CSG Boolean*), pemahatan detail anatomi/arsitektur (*sculpt brushes*, *bridge/stitch*, *live mirror*), konversi mulus Voxel → Mid-Poly (*organic remesh*), serta pembuatan *billboard cards* ringan untuk dedaunan dan efek uap.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **D2a** | CSG Boolean (`Union` / `Difference` / `Intersection`), Bridge / Stitch antar mesh, & Live Symmetry `mirror_x` di tool edit mesh | 2 (`core`, `ai`) | `true` | **`neon`** | **`xhigh`** | `DONE` |
| **D2b** | Sculpt Brushes (`flatten`, `pinch`, `draw_sharp`) + Soft-Paint (`mesh_paint_spot`), Voxel Organic Smooth Remesh (`voxel_convert_to_lowpoly`), & `mesh_create_billboard` | 5 (`core`, `render`, `io`, `app`, `ai`) | `true` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi

### Fase D2a — CSG Boolean, Bridge/Stitch & Live Symmetry (`DONE`, commit `2baab01`)
1. Implementasikan operasi CSG Boolean (`Union`, `Difference`, `Intersection`) yang manifold-safe di `tessel-core` + expose via MCP.
2. Tambah tool Bridge / Stitch antar *edge loop* / *voxel-remesh union* lokal untuk menyambung kepala/leher/bahu dengan mulus.
3. Tambah parameter `mirror_x: true` pada tool edit (`mesh_extrude_face`, `mesh_inset_face`, `mesh_move_vertices`).
4. **Implementation & Verification Summary**:
   - `tessel-core`: manifold-safe CSG Boolean (`CsgOperation::{Union, Difference, Intersection}`, `boolean_meshes`/`boolean_meshes_local`, `f64` BVH + 27-neighbor spatial vertex welding + constrained 2D PSLG ear-clipping + Van Oosterom-Strackee generalized winding number + micro-perturbation retry di `crates/tessel-core/src/mesh/ops/csg.rs`), bridge/stitch (`MeshBridgeMode::{EdgeLoop, VoxelRemesh}`, `bridge_meshes`, auto facing-cap/polar-fan opening, zero-twist quad/zipper collar, & local SDF smooth-min Naive Surface Nets + Taubin smoothing di `crates/tessel-core/src/mesh/ops/bridge.rs`), live X-symmetry `mirror_x` (`extrude_faces_with_mirror_x`, `inset_faces_with_mirror_x`, `move_mesh_vertices_symmetric` di `crates/tessel-core/src/mesh/ops/symmetry.rs`), serta `Command::{BooleanLowPolyMesh, BridgeLowPolyMeshes, ExtrudeMeshFaces, InsetMeshFaces}` & `MoveMeshVertices.mirror_x`.
   - `tessel-ai`: tool MCP baru `mesh_boolean` & `mesh_bridge` (total **229 MCP tools** / **224 Direct AI**), parameter `mirror_x` pada `mesh_extrude_face`/`mesh_inset_face`/`mesh_move_vertices`, View Renderer & `type_file` guard (`guards.rs`), klasifikasi heavy timeout HTTP (`mcp/http.rs`), pembaruan instruksi MCP (`mcp/mod.rs`), dan unit tests roundtrip/undo (`translator/mesh_d2.rs`, `translator/tests.rs`).
   - Verification gates: `cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS, `cargo test --workspace` **605/605 passed** (`tessel-core`: 198, `tessel-app`: 135, `tessel-ai`: 126, `tessel-io`: 72, `tessel-render`: 74 termasuk **30/30 `gpu_smoke`**), `cargo tree -p tessel-core --depth 1` headless invariant PASS; `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `ECONNREFUSED`).

### Fase D2b — Sculpt Brushes, Organic Remesh & Billboards (`DONE`, commit `b49a4a6`)
1. Lengkapi `mesh_sculpt_stroke` dengan brush `flatten`, `pinch`, dan `draw_sharp`, serta *soft falloff* pada `mesh_paint_spot`.
2. Tambah opsi *smooth remesh* (Dual Contouring / Laplacian smooth opsional) pada `voxel_convert_to_lowpoly`.
3. Tambah `mesh_create_billboard` (crossed-plane / camera-facing cards bertekstur alpha).
4. **Implementation & Verification Summary**:
   - `tessel-core`: 3 new sculpt brushes (`SculptBrushKind::{Flatten, Pinch, DrawSharp}` in `crates/tessel-core/src/mesh/sculpt.rs`), soft radial falloff + hardness + opacity Porter-Duff blending (`evaluate_paint_falloff`, `blend_rgba_over`, `PaintSpot3DParams`, `MeshTexture::paint_disc_soft` in `crates/tessel-core/src/mesh/paint.rs` & `texture.rs`), organic voxel smooth remesh (`VoxelRemeshMode::{Greedy, DualContouring, Laplacian}`, `VoxelRemeshParams`, `voxel_to_lowpoly_with_params` feature-preserving smoothed occupancy Surface Nets + T-junction-free manifold Laplacian/Taubin smoothing in `crates/tessel-core/src/mesh/ops/voxel_remesh.rs`), alpha billboard cards (`BillboardMode::{None, Cylindrical, Spherical}`, `BillboardStyle::{Crossed, CameraCylindrical, CameraSpherical}`, `BillboardTexturePreset::{SoftPuff, Foliage, Flame, RadialGlow, Solid}`, `BillboardParams`, `create_billboard_mesh` in `crates/tessel-core/src/mesh/ops/billboard.rs`), `MeshMaterial::billboard_mode`, and `Command::{CreateBillboardMesh, ConvertVoxelToLowPoly.remesh, PaintMeshTexture/PaintMeshSpot3D falloff/hardness/opacity}`.
   - `tessel-render`: GPU camera-facing billboard basis (`eval_billboard_basis` in `assets/shaders/common/model_transform.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`), `MaterialUniform` 160B (`billboard_params`, `VERTEX_FRAGMENT` binding 3 visibility in `mesh_pass.rs`), static-batch bypass & conservative rotated bounds for camera-facing billboards (`viewport.rs`, `static_batch.rs`), and GPU smoke test `smoke_d2b_billboard_crossed_and_camera_facing_alpha_cards` (`tests/gpu_smoke.rs`).
   - `tessel-io` & `tessel-app`: glTF 2.0 `extras.tessel_billboard_mode` export & import roundtrip (`gltf/writer.rs`, `mesh_io.rs`, `gltf/tests.rs`) and sculpt toolbar/voxel convert parity (`ui/toolbar.rs`, `ui/viewport.rs`).
   - `tessel-ai`: new MCP tool `mesh_create_billboard` (total **230 MCP tools** / **225 Direct AI**), `mesh_sculpt_stroke` (`flatten`/`pinch`/`draw_sharp`), `mesh_paint_spot` (`falloff`/`hardness`/`opacity`), `voxel_convert_to_lowpoly` (`mode`/`smooth_iterations`/`smooth_strength`/`preserve_volume`/`smooth_shading`/`auto_smooth_angle_deg`), `mesh_set_material` (`billboard_mode`), heavy timeout classification (`voxel_convert_to_lowpoly` in `mcp/http.rs`), MCP instructions update (`mcp/mod.rs`), and D2b roundtrip/undo/guard tests (`translator/mesh_d2.rs`, `translator/voxel.rs`, `translator/tests.rs`).
   - Verification gates: `cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS, `cargo test --workspace` **615/615 passed** (`tessel-core`: 205, `tessel-app`: 135, `tessel-ai`: 127 [123 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 73 [72 lib + 1 `parser_fuzz_smoke`], `tessel-render`: 75 [44 lib + **31/31 `gpu_smoke`**]), `cargo tree -p tessel-core --depth 1` headless invariant PASS; `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `ECONNREFUSED`).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
