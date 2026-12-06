# v3.1 Plan — Sync MCP Server Instructions & `create-lowpoly-character` Prompt Skill to v3.0 Toolset

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 129/129 PASS, `knl-view` synced)

## Checklist
- [x] **1. Sync `MCP_SERVER_INSTRUCTIONS` (`tessel-ai/src/mcp/mod.rs`)**:
  - Perbarui instruksi server MCP untuk mencerminkan batas `scene_batch` 512, `mesh_create_lathe`, `mesh_create_extruded_polygon`, `mesh_create_primitive` `size: [sx,sy,sz]`, `mesh_morph_delta` `bounds_min`/`bounds_max`, `character_solve_ik` `pole_target`/`end_world_rotation_deg`, `character_snapshot_pose_to_keyframe`, `yaw_deg`/`pitch_deg`, dan `viewport_render_turntable_gif`.
- [x] **2. Sync Prompt Skill `create-lowpoly-character` + Parity Assertions (`tessel-ai/src/mcp/mod.rs`)**:
  - Perbarui workflow prompt `create-lowpoly-character` dan tambah assertion parity di unit test `prompts_and_initialize_instructions_are_advertised`.
- [x] **3. Verifikasi & Sinkronisasi**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**129 passed, 0 failed**), dan `knl-view sources sync`.
