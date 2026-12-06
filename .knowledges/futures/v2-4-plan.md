# v2.4 Plan — Command Palette Keyboard Nav, New Project Confirmation Modal & Visual Animation Timeline

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 116/116 PASS, `knl-view` synced)

## Checklist
- [x] **1. Command Palette (`Ctrl+K`) Keyboard Navigation & v2 Action Parity (`tessel-app/src/ui/command_palette.rs`)**:
  - Tambah `selected_index`, navigasi `Up`/`Down` dengan wrap-around, dan eksekusi instan via `Enter`.
  - Tambah aksi `New Project (Ctrl+N)`, `Apply Humanoid Rig (19 Bones)`, `Reset Character Pose`, `Weld Mesh Vertices`, `Flip Mesh Normals`, `Mirror Mesh X`, `Apply Mesh Transform`, dan `Clear Scene`.
- [x] **2. New Project Reset Bug Fix + English Confirmation Modal (`tessel-app/src/app.rs`)**:
  - Perbaiki bug `top_actions.new_project |= bar.new_project;` yang sebelumnya terlewat sehingga tombol New Project tidak melakukan reset.
  - Tambah shortcut `Ctrl+N` dan modal konfirmasi berbahasa Inggris (`"New Project"` — `"Start New Project"` / `"Cancel"` / `Escape`) sebelum mengosongkan scene & history dari awal.
- [x] **3. Visual Animation Timeline: Timeframe Ruler, Scrubber, Keyframe Track & Timescale (`tessel-app/src/ui/timeline.rs`)**:
  - Tampilkan prompt bar di mode `Character` saat rig belum dipasang (1-klik `Apply Humanoid (19)` / `Apply Biped (11)`).
  - Upgrade timeline karakter menjadi panel 104px dengan kontrol `Play`/`Pause`/`Stop & Rewind`, pembacaan timeframe `t / len (F cur/max)`, pemilih **Timescale** (`0.25x`/`0.5x`/`1.0x`/`2.0x`), pemilih **FPS** (`12`/`24`/`30`), editor durasi klip, serta track **Timeframe Ruler + Keyframe Diamonds + Interactive Playhead Scrubber**.
- [x] **4. Verifikasi & Sinkronisasi**:
  - 4 unit test baru di `command_palette.rs` dan `timeline.rs`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**116 passed, 0 failed**), dan `knl-view sources sync`.
