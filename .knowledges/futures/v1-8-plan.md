# v1.8 Plan — Live Animation Scrubbing & MCP Scene Ergonomics

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 105/105 PASS, `knl-view` synced)

## Checklist
- [x] **1. Live Animation Scrubbing & Pose Reset (`tessel-core` + `tessel-ai`)**:
  - `Command::SetAnimationPlaybackTime` + MCP tool `character_set_playback_time` (`clip_index`/`clip_name`, `time_secs`) untuk mengevaluasi pose bone & morph weight langsung ke viewport live.
  - `Command::ResetCharacterPose` + MCP tool `character_reset_pose` untuk mereset seluruh bone ke rest pose dan menghapus live `morph_weights` dalam 1 transaksi undoable.
- [x] **2. MCP Scene Ergonomics (`tessel-core` + `tessel-ai`)**:
  - `Command::RenameNode` + MCP tool `scene_rename_node`.
  - `Command::ClearScene` + MCP tool `scene_clear` (undoable sebagai transaksi atomik).
- [x] **3. Verifikasi & Sinkronisasi**:
  - Unit test round-trip keempat tool + Undo/Redo.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**105 passed, 0 failed**), dan `knl-view sources sync`.
