# v3.2 Plan — Loft Mesh Generator (`mesh_create_loft`), Multi-Character Sub-Rig Append & 120s HTTP Render Timeout

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 132/132 PASS, `knl-view` synced)

## Checklist
- [x] **1. Multi-Section Loft Generator (`tessel-core/src/mesh/ops.rs`, `tessel-ai`)**:
  - Implementasi `create_loft_mesh(sections, cap_ends, material)` (2..=32 ring penampang tertutup, normalisasi orientasi CCW keluar otomatis, tutup ujung opsional) + MCP tool `mesh_create_loft` (total **94 MCP tools**).
- [x] **2. Multi-Character Sub-Rig Append (`character_apply_biped_rig`)**:
  - Tambah parameter `append: true`, `prefix` (mis. `"P2_"`), `offset: [x,y,z]`, dan `yaw_deg` untuk menyuntikkan sub-skeleton 19-bone karakter tambahan dalam 1 transaksi atomik beserta peta `bone_ids`.
- [x] **3. Perbaikan HTTP 504 Timeout pada Render Berat (`tessel-ai/src/mcp/http.rs`)**:
  - Naikkan timeout HTTP live MCP dari 5 detik menjadi **120 detik** untuk `viewport_render_turntable_gif`, `viewport_screenshot`, `project_export`, dan `scene_batch` (serta 15 detik untuk tool standar).
- [x] **4. Verifikasi & Sinkronisasi**:
  - 3 unit test baru di `ops.rs`, `mcp/http.rs`, dan `translator.rs`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**132 passed, 0 failed**), dan `knl-view sources sync`.
