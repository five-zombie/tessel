# v2.9 Plan — IK Pose-to-Keyframe Snapshot, End Orientation & Spatial Morph Selection

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 127/127 PASS, `knl-view` synced)

## Checklist
- [x] **1. IK Pose Baking & End Orientation (`tessel-ai/src/tools.rs`, `translator.rs`)**:
  - Perjelas schema `pole_vector` pada `character_solve_ik` sebagai **world-space direction vector** (bukan world point).
  - Tambah parameter opsional `end_rotation_deg` pada `character_solve_ik` dan kembalikan `rotations_deg` (`root`/`mid`/`end`) di respons JSON.
  - Tambah MCP tool baru `character_snapshot_pose_to_keyframe` (total **92 MCP tools**) untuk menyimpan pose live (termasuk hasil IK) ke keyframe klip animasi secara atomik.
- [x] **2. Spatial Bounding-Box Selection untuk Morph Target (`mesh_morph_delta`)**:
  - Dukung `bounds_min` + `bounds_max` (local-space AABB) sebagai alternatif `vertex_ids` eksplisit, dengan respons `affected_vertices`.
- [x] **3. Verifikasi & Sinkronisasi**:
  - Integration test `v29_ik_end_rotation_snapshot_keyframe_and_morph_bounds`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**127 passed, 0 failed**), dan `knl-view sources sync`.
