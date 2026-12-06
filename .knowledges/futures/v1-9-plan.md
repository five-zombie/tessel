# v1.9 Plan — Atomic MCP Batch Execution & Mesh Cleanup

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 106/106 PASS, `knl-view` synced)

## Checklist
- [x] **1. Atomic Batch Execution (`scene_batch` di `tessel-ai`)**:
  - Eksekusi hingga `128` MCP tool call dalam satu request dengan rollback atomik pada `SceneState` & `HistoryStack` jika ada step gagal (menolak nested `scene_batch`).
- [x] **2. Seam Welding & Normal Repair (`tessel-core` + `tessel-ai`)**:
  - `mesh_ops::weld_vertices` + `Command::WeldMeshVertices` + MCP tool `mesh_weld_vertices` untuk menyatukan vertex duplikat di garis tengah `X = 0` pasca `mesh_mirror`/`mesh_join`.
  - `mesh_ops::flip_normals` + `Command::FlipMeshNormals` + MCP tool `mesh_flip_normals` untuk membalik winding order pada seluruh mesh atau face tertentu.
- [x] **3. Verifikasi & Sinkronisasi**:
  - Unit test `scene_batch` (sukses & rollback atomik), `mesh_weld_vertices`, dan `mesh_flip_normals`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**106 passed, 0 failed**), dan `knl-view sources sync`.
