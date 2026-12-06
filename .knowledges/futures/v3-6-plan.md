# v3.6 Plan — Per-Character Clip Layers, Keyframe Interpolation Curves & Floor Clamp

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 136/136 PASS, `knl-view` synced)

## Checklist
- [x] **1. Keyframe Interpolation Curves (`tessel-core/src/character/nano.rs`, `anim.rs`, `tessel-io/src/gltf.rs`, `tessel-ai`)**:
  - Tambah `KeyframeInterpolation` (`linear`, `step`, `ease_in`, `ease_out`, `ease_in_out`), evaluasi kurva pada `AnimationClip::sample_bone`, ekspor `STEP` di `gltf.rs`, dan parameter `interpolation` di `character_set_keyframe`.
- [x] **2. Per-Character Clip Layers (`tessel-core/src/character/rig.rs`, `bus.rs`, `tessel-ai`)**:
  - Tambah `ClipLayer` + `clip_layers` di `CharacterRig::apply_active_animation`, `Command::SetClipLayers`, dan MCP tool `character_set_clip_layer` agar P1 dan sub-skeleton ber-prefix (`"P2_"`) dapat memutar clip berbeda secara simultan.
- [x] **3. Ground Contact / Floor Clamp (`character_clamp_to_floor`)**:
  - Tambah MCP tool `character_clamp_to_floor` (`floor_y`, `bone_prefix`) untuk menggeser `Root.y` agar joint terendah karakter menempel tepat pada `floor_y` (total **97 MCP tools**).
- [x] **4. Konvensi Tanda Pitch `+X`/`-X` (`tessel-ai/src/tools.rs`)**:
  - Dokumentasikan eksplisit pada `character_set_bone_pose` dan `character_set_keyframe` bahwa `+X` = pitch maju, `-X` = pitch mundur dalam ruang lokal karakter.
- [x] **5. Verifikasi & Sinkronisasi**:
  - Integration test `v36_clip_layers_interpolation_and_floor_clamp`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**136 passed, 0 failed**), dan `knl-view sources sync`.
