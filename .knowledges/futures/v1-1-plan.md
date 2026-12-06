# v1.1 Plan — Interactive 3D Polish & Live AI/MCP Studio

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 26/26 PASS, `knl-view` synced)

## Checklist
- [x] **1. 3D Viewport Overlay & Gizmos (`tessel-render`)**: `assets/shaders/overlay.wgsl` + `overlay_pass.rs` untuk bone skeleton overlay (Character), wireframe topology (Low-Poly), dan voxel hover ghost box (Voxel).
- [x] **2. Animated `.glb` Export (`tessel-io`)**: Ekspor hierarki bone `CharacterRig` dan `AnimationClip` (`Idle`, `Walk`) ke chunk JSON/BIN glTF 2.0 + validasi parse-back `gltf::Gltf::from_slice`.
- [x] **3. Live GUI MCP Bridge (`tessel-ai` + `tessel-app`)**: Local loopback HTTP MCP server (`127.0.0.1` + bearer token) yang langsung mengirim mutasi ke `StudioState` di GUI secara *real-time* (undoable) + toggle hidup/mati di Top Bar.
- [x] **4. Native Save/Open `.tessel` & Auto-Save Recovery (`tessel-app`)**: Dialog native `rfd` untuk `Ctrl/Cmd+S` dan `Ctrl/Cmd+O` serta background crash recovery snapshot setiap 60 detik.
- [x] Verifikasi penuh (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `knl-view sources sync`).
