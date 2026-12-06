# v1.2 Plan — Direct AI Tool-Calling Loop & Direct 3D Picking

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 29/29 PASS, `knl-view` synced)

## Checklist
- [x] **1. Direct 3D Face & Bone Picking (`tessel-core` + `tessel-render` + `tessel-app`)**: Möller–Trumbore raycast picking untuk memilih `FaceId` di Low-Poly Mode dan sphere raycast untuk memilih `BoneId` di Character Mode, lengkap dengan highlight overlay di viewport 3D.
- [x] **2. Direct AI Tool-Calling Loop (`tessel-ai` + `tessel-app`)**: Mengirim `tool_definitions()` ke provider LLM, mengeksekusi `tool_calls` (maks 8 iterasi) secara otomatis ke `StudioState` (undoable), dan menampilkan ringkasan eksekusi di panel Direct AI.
- [x] **3. Interactive Palette Color Editor (`tessel-app`)**: Color picker langsung di panel Palette untuk mengedit warna slot aktif dan tombol `+ Color` melalui `Command::SetPaletteEntry`.
- [x] Verifikasi penuh (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `knl-view sources sync`).
