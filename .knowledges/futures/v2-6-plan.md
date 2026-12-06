# v2.6 Plan — Live Studio Status Bar Telemetry

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 121/121 PASS, `knl-view` synced)

## Checklist
- [x] **1. Unsaved-Change Check (`tessel-app/src/project_files.rs`)**:
  - Tambah `ProjectFileManager::has_unsaved_changes(scene_revision)`.
- [x] **2. Live Telemetry & Interaction Badges (`tessel-app/src/ui/status_bar.rs`, `app.rs`)**:
  - Tambah badge `HANDFREE` vs `SELECT`, hint shortcut kontekstual (`status_bar_hints`), badge node terpilih `[ Name ]`, penghitung `Nodes` & `Tris` real-time (`compute_scene_triangle_count`), dan indikator `Unsaved*`.
- [x] **3. Verifikasi & Sinkronisasi**:
  - 2 unit test baru di `status_bar.rs`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**121 passed, 0 failed**), dan `knl-view sources sync`.
