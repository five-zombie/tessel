# v2.1 Plan — 3D Animated Turntable GIF Export (`viewport_render_turntable_gif`)

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 107/107 PASS, real `pubg_turntable.gif` verified, `knl-view` synced)

## Checklist
- [x] **1. Raw RGBA Readback (`tessel-render`)**:
  - Ekstrak `ViewportRenderer::capture_rgba_bytes` agar encoding GIF langsung dari RGBA tanpa overhead PNG.
- [x] **2. 3D Animated Turntable GIF (`tessel-ai` + `tessel-app`)**:
  - `parse_turntable_args` + `render_turntable_gif_with_renderer` di `tessel-ai::headless` (memutar 360°, mendukung `clip_name`/`clip_index` animasi aktif, anti traversal via `resolve_safe_export_path`).
  - Daftarkan MCP tool `viewport_render_turntable_gif` di `tools.rs`, `mcp/mod.rs` (stdio), dan `tessel-app/src/app.rs` (live GUI HTTP MCP).
- [x] **3. Verifikasi & Uji Real GIF PUBG**:
  - Unit test validasi argumen & path-traversal (`parse_turntable_args_clamps_and_blocks_traversal`).
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**107 passed, 0 failed**).
  - Render real `exports/pubg_turntable.gif` (16 frames, 320×320, animasi `Walk`) dari `exports/pubg_lone_survivor_final.tessel` + `knl-view sources sync`.
