# v2.8 Plan — Lathe / Surface-of-Revolution Mesh Generator (`mesh_create_lathe`)

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 126/126 PASS, `knl-view` synced)

## Checklist
- [x] **1. Pure Rust Lathe Generator (`tessel-core/src/mesh/ops.rs`)**:
  - Implementasi `create_lathe_mesh(profile, segments, angle_deg, cap_ends, material)` dengan pole-collapse otomatis (`r <= 1e-4`), outward CCW winding, dukungan busur parsial (`angle_deg < 360` berpusat di `+Z` depan untuk visor/perisai), serta 2 unit test.
- [x] **2. MCP Tool `mesh_create_lathe` (`tessel-ai/src/tools.rs`, `translator.rs`)**:
  - Daftarkan schema `mesh_create_lathe` (total 91 MCP tools) dengan dukungan `position`, `rotation_deg`, `scale`, `segments`, `angle_deg`, `cap_ends`, `palette_index`, serta integration test `mesh_create_lathe_builds_helmet_dome_and_visor`.
- [x] **3. Verifikasi & Sinkronisasi**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**126 passed, 0 failed**), dan `knl-view sources sync`.
