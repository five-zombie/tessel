# v2.7 Plan — Dynamic Window Title, Unsaved-Changes Close Guard & Empirical MCP Friction Fixes

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 123/123 PASS, `knl-view` synced)

## Checklist
- [x] **1. Dynamic Window Title & Unsaved-Changes Close Guard (`tessel-app/src/app.rs`)**:
  - Tambah `format_window_title` (`Tessel — <name>*`) yang diperbarui otomatis saat path/dirty berubah.
  - Tambah guard `WindowEvent::CloseRequested` dengan modal `"Unsaved Changes"` (`Save & Quit`, `Discard & Quit`, `Cancel`/`Escape`).
- [x] **2. MCP Friction Fixes (Temuan Observasi Langsung #1–#6)**:
  - **#1 Sudut kamera**: Tambah `yaw_deg` & `pitch_deg` (derajat) + dokumentasi unit radian/derajat eksplisit di `headless.rs` & `tools.rs` (`viewport_screenshot`, `viewport_render_turntable_gif`).
  - **#2 Enum mode**: Normalisasi input `scene_set_mode` sehingga `"Low-Poly"`, `"low-poly"`, `"lowpoly"`, dll. semua diterima.
  - **#3 Path export**: `resolve_safe_export_path` tetap memblokir traversal & path di luar sandbox, namun mengizinkan path absolut yang berada secara valid di dalam `allowed_dir`.
  - **#4 Non-uniform `size` primitive**: `mesh_create_primitive` kini menerima `size` skalar maupun array `[sx, sy, sz]`.
  - **#5 Batas `scene_batch`**: Dinaikkan dari `128` menjadi `512` call atomik per batch.
  - **#6 Pengujian IK, Morph & `.glb` Round-Trip**: Tambah test integrasi `v27_mcp_friction_fixes_ik_morph_and_glb_roundtrip` (`character_solve_ik`, `mesh_morph_delta`, `character_set_morph_weight`, `project_export` `.glb` → `import_glb_bytes`).
- [x] **3. Verifikasi & Sinkronisasi**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**123 passed, 0 failed**), dan `knl-view sources sync`.
