# v3.5 Plan — Gokil 9/9: glTF Visibility Track Export, MCP Instructions Sync & Knowledge Finalization

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 135/135 PASS, `knl-view` synced)

## Checklist
- [x] **1. glTF 2.0 Visibility Keyframe Export (`tessel-io/src/gltf.rs`)**:
  - Node yang memiliki `visibility_tracks` pada `AnimationClip` otomatis diekspor sebagai dedicated glTF node dengan channel animasi `STEP` `scale` (`[1,1,1]` / `[0,0,0]`), diverifikasi lewat `glb_export_writes_step_scale_channels_for_visibility_keyframes`.
- [x] **2. Sync `MCP_SERVER_INSTRUCTIONS` (`tessel-ai/src/mcp/mod.rs`)**:
  - Tambahkan `character_set_visibility_keyframe`, `scene_batch` `"$N.field"` chaining, `character_set_bone_pose` `translation`, dan `include_default_clips` pada `character_apply_biped_rig`.
- [x] **3. Finalisasi Knowledge Baseline (`tini-plan.md`, `futures/README.md`, `map.json`)**:
  - Perbarui baseline ke **v3.5** (**95 MCP tools**, **6 MCP skills**, **135/135 tests PASS**).
- [x] **4. Verifikasi & Sinkronisasi**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**135 passed, 0 failed**), dan `knl-view sources sync`.
