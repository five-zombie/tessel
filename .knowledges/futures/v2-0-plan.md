# v2.0 Plan — Low-Poly Character MCP Skill & Final 1:1 PUBG Showcase

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 106/106 PASS, multi-frame PUBG Rest/Walk/Combat visual verified, `knl-view` synced)

## Checklist
- [x] **1. MCP Skill & Instructions Sync (`tessel-ai/src/mcp/mod.rs`)**:
  - Tambahkan prompt skill `create-lowpoly-character` di `prompts/list` & `prompts/get` dan perbarui `MCP_SERVER_INSTRUCTIONS` mencakup seluruh 89 MCP tools (v1.5–v1.9) + unit test.
- [x] **2. Final End-to-End 1:1 PUBG Lone Survivor Build & Multi-Frame Verification**:
  - Build binary terbaru dan jalankan pembuatan karakter PUBG Lone Survivor 1:1 penuh via `scene_batch`, `mesh_create_raw`, `mesh_apply_transform`, `mesh_mirror`, `mesh_weld_vertices`, `character_apply_biped_rig(preset="humanoid")`, `character_set_node_bone_mask`, `character_set_playback_time` (verifikasi visual **Rest**, **Walk `t=0.25s`**, dan **Combat Stance** via `viewport_screenshot(preview=true)`), serta simpan `exports/pubg_lone_survivor_final.tessel` (`28.8 KB`) & `exports/pubg_lone_survivor_final.glb` (`639.7 KB`, `3.456` triangles).
- [x] **3. Verifikasi Workspace & Sinkronisasi**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**106 passed, 0 failed**), dan `knl-view sources sync`.
