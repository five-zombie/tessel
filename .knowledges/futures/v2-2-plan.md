# v2.2 Plan — GUI 3D Turntable GIF Export Parity (`Export Asset` Dialog)

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 109/109 PASS, `knl-view` synced)

## Checklist
- [x] **1. 3D Turntable Controls di `Export Asset` (`tessel-app/src/ui/export_dialog.rs`)**:
  - Tambah `is_3d_turntable_gif`, `build_turntable_args`, dan `ExportAction::TurntableGif(TurntableArgs)`.
  - Saat `.gif` dipilih pada mode 3D (`Voxel`, `LowPoly`, `Character`) atau tanpa pixel canvas aktif, tampilkan kontrol resolusi (`256px`/`320px`/`512px`), slider `Frames` (`8..=36`), slider `FPS` (`4..=24`), dan pemilih klip animasi karakter (`Static` atau klip rig aktif).
- [x] **2. Eksekusi GPU Offscreen di `TesselApp` (`tessel-app/src/app.rs`)**:
  - Hubungkan `ExportAction::TurntableGif` ke `offscreen_screenshot_renderer` + `tessel_ai::headless::render_turntable_gif_with_renderer` dengan status path & ukuran file di dialog.
- [x] **3. Verifikasi & Sinkronisasi**:
  - Unit test routing 2D vs 3D GIF + validasi path/clamping (`is_3d_turntable_gif_routes_by_mode_and_canvas`, `build_turntable_args_validates_path_and_clamps_values`).
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**109 passed, 0 failed**), dan `knl-view sources sync`.
