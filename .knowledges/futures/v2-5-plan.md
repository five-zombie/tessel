# v2.5 Plan — Animation Shortcuts, Handfree Object Lock & Visual `[ ]` Selection Brackets

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 119/119 PASS, `knl-view` synced)

## Checklist
- [x] **1. Studio Animation & Duplicate Shortcuts (`tessel-app/src/input.rs`)**:
  - Tambah `Space` (Play/Pause animasi karakter), `ArrowLeft`/`ArrowRight` (step frame mundur/maju pada `Character` & `Pixel`), `Home` (rewind ke `0.00s`/frame 0), dan `Ctrl+D` (`Command::DuplicateNode`).
- [x] **2. Handfree Mode Lock & Select Mode Icon (`tessel-app/src/ui/icons.rs`, `viewport.rs`)**:
  - Tambah ikon `ToolIcon::Hand` & `ToolIcon::Select` sebagai pasangan toggle di Viewport HUD.
  - Saat **Handfree Mode** aktif (`*free_view == true`), gizmo move dan klik manipulasi objek dinonaktifkan sepenuhnya sehingga objek tidak bisa tergeser saat navigasi kamera.
  - Saat **Select Mode** aktif (`*free_view == false`), klik pada mesh low-poly memilih node & face terdekat serta mengaktifkan gizmo move.
- [x] **3. Visual `[ ]` Selection Brackets (`tessel-app/src/ui/viewport.rs`)**:
  - Tambah `selected_node_world_bounds`, `project_bounds_to_screen_rect`, dan `draw_selection_brackets` yang menggambar bracket sudut **`[ ]`** + label `[ NodeName ]` di sekitar objek 3D yang sedang dipilih.
- [x] **4. Verifikasi & Sinkronisasi**:
  - 3 unit test baru di `input.rs` dan `viewport.rs` + `icons.rs`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**119 passed, 0 failed**), dan `knl-view sources sync`.
