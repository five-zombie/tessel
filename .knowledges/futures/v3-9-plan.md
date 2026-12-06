# v3.9 Plan — Animation Polish: Snapshot Interpolation, Multi-Layer Clip Bake & Sub-Frame Floor Clamp

**Status:** `DONE`

## 1. Masalah yang Diselesaikan
1. `character_snapshot_pose_to_keyframe` belum memiliki parameter `interpolation` (`linear`, `step`, `ease_in`, `ease_out`, `ease_in_out`).
2. Komposisi `character_set_clip_layer` belum bisa di-bake menjadi 1 `AnimationClip` permanen untuk ekspor `.glb` maupun `viewport_render_turntable_gif`.
3. `character_clamp_to_floor` hanya berlaku pada pose statis; frame antara (*in-between*) pada rotasi ekstrem (`0° → 86°`) masih bisa melayang atau menembus lantai.

## 2. Perubahan Utama
1. **`tessel-core` (`rig.rs`, `bus.rs`)**:
   - Tambahkan `sub_skeleton_root_and_bones`, `clamp_sub_skeleton_to_floor`, `bake_clip_layers`, dan `clamp_clip_to_floor` pada `CharacterRig`.
   - Tambahkan `Command::UpsertAnimationClip { clip, activate }` (undoable) pada Command Bus.
2. **`tessel-ai` (`tools.rs`, `translator.rs`, `headless.rs`, `mcp/mod.rs`)**:
   - Tambahkan parameter `interpolation` ke `character_snapshot_pose_to_keyframe`.
   - Tambahkan MCP tool `character_bake_clip_layers` dan `character_clamp_clip_to_floor`.
   - Izinkan `viewport_render_turntable_gif` memutar komposisi `clip_layers` aktif secara otomatis saat `clip_name` kosong.
   - Update `MCP_SERVER_INSTRUCTIONS` dan tambahkan unit test untuk seluruh fitur v3.9 + verifikasi ekspor `.glb`.
