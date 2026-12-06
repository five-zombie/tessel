# v1.4 Plan — Tool Completeness, Keyring Secrets & `.tessel` Thumbnails

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 30/30 PASS, `knl-view` synced)

## Checklist
- [x] **1. Pixel `Line` & `Rect` Drag Tools (`tessel-app`)**: Mendukung drag *start → end* di viewport 2D untuk `PixelTool::Line` dan `PixelTool::Rect` beserta symmetry X/Y.
- [x] **2. Low-Poly `InsetFace` (`tessel-core` + `tessel-app`)**: Pure function `inset_face`, `Command::InsetMeshFace`, Undo/Redo roundtrip test, dan tombol `Inset` di toolbar Low-Poly.
- [x] **3. Embedded `thumbnail.png` di Arsip `.tessel` (`tessel-io` + `tessel-app`)**: Menyimpan snapshot PNG viewport ke `thumbnail.png` di dalam arsip ZIP `.tessel` + unit test.
- [x] **4. OS Keyring untuk Direct AI API Key (`tessel-app`)**: Menyimpan dan memuat API key Direct AI secara aman lewat OS Keyring (`keyring` crate) tanpa menulis rahasia ke `settings.json`.
- [x] Verifikasi penuh (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `knl-view sources sync`).
