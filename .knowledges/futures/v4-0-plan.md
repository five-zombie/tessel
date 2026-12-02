# v4.0 Plan — Dynamic Parent-Switch & Prop Drop Keyframes

**Status:** `DONE`

## 1. Masalah yang Diselesaikan
- `character_bind_node` sebelumnya bersifat statis sepanjang scene, sehingga senjata atau granat tidak bisa dilepas/dijatuhkan ke lantai (`bone_id: null`) atau dipindahkan ke punggung (`Torso`) di tengah klip animasi.

## 2. Perubahan Utama
1. **`tessel-core` (`anim.rs`, `rig.rs`, `bus.rs`, `lib.rs`)**:
   - Tambahkan `ParentSwitchKey`, `ParentSwitchTrack`, dan `parent_switch_tracks` pada `AnimationClip` beserta `upsert_parent_switch_key` & `sample_parent_switches` (interpolasi halus antar key detached/same-bone, step-switch saat pindah tulang).
   - Tambahkan `node_parent_overrides`, `world_rest_matrices`, dan `compute_node_override_matrix` pada `CharacterRig` (termasuk preservation saat `bake_clip_layers`).
   - Tambahkan `Command::SetParentSwitchKeyframe` (undoable).
2. **`tessel-render` (`viewport.rs`)**:
   - Terapkan `node_parent_overrides` secara live di `sync_scene` (mengganti transform & melewati skinning statis agar prop benar-benar terlepas/pindah tulang di viewport).
3. **`tessel-io` (`gltf.rs`)**:
   - Alokasikan node glTF terpisah untuk mesh dengan `parent_switch_tracks` dan ekspor sebagai channel `translation` (`VEC3`) + `rotation` (`VEC4`) standar glTF 2.0 (24 fps).
4. **`tessel-ai` (`tools.rs`, `translator.rs`, `mcp/mod.rs`)**:
   - Tambahkan MCP tool `character_set_parent_switch_keyframe` + unit test end-to-end (senjata ikut `RightArm` lalu lepas ke lantai + verifikasi ekspor `.glb`).
