# v3.0 Plan — 2D Polygon Extrusion (`mesh_create_extruded_polygon`) + IK World End Orientation & Pole Target

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 129/129 PASS, `knl-view` synced)

## Checklist
- [x] **1. 2D Polygon Extrusion (`tessel-core/src/mesh/ops.rs`, `tessel-ai`)**:
  - Implementasi `create_extruded_polygon(points, depth, material)` dengan normalisasi orientasi CCW otomatis (*shoelace signed area*), cap depan `+Z`, cap belakang `-Z`, dan dinding samping CCW keluar.
  - Daftarkan MCP tool `mesh_create_extruded_polygon` (total **93 MCP tools**).
- [x] **2. IK `pole_target` (World Point) & `end_world_rotation_deg` (World Orientation)**:
  - Tambah `pole_target: [x, y, z]` (konversi otomatis `pole_target - root_world_pos`) pada `character_solve_ik`.
  - Tambah `end_world_rotation_deg: [rx, ry, rz]` yang mengompensasi rotasi world-space `mid_bone_id` (forearm) secara otomatis sehingga orientasi tangan/senjata di world space persis sesuai target.
- [x] **3. Verifikasi & Sinkronisasi**:
  - Unit test di `ops.rs` + integration test `v30_extruded_polygon_and_ik_world_end_rotation`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**129 passed, 0 failed**), dan `knl-view sources sync`.
