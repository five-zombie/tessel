# v3.4 Plan — Gila 9/9: Closing All Remaining `gaps_v2.md` Items (2.2–2.5, 2.7)

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 134/134 PASS, `knl-view` synced)

## Checklist
- [x] **1. Multi-Character Default Clips & Local-Space Orientation (`gaps_v2.md` #2.2, #2.3)**:
  - Tambah `Command::SetBoneRestRotation` di `tessel-core/src/command/bus.rs`.
  - Pada `character_apply_biped_rig` (`append: true`), terapkan `yaw_deg` ke `rest_local.rotation` Root sub-skeleton (menjaga sumbu lokal semua child bone konsisten per karakter tanpa mirror X/Z manual) dan remap otomatis channel `Idle`/`Walk` (`include_default_clips: true`).
- [x] **2. Per-Node Visibility Keyframes (`gaps_v2.md` #2.4)**:
  - Tambah `VisibilityKey` / `VisibilityTrack` di `AnimationClip`, `node_visibility` di `CharacterRig::apply_active_animation`, evaluasi live di `tessel-render/src/viewport.rs`, `Command::SetVisibilityKeyframe`, dan MCP tool `character_set_visibility_keyframe` (total **95 MCP tools**).
- [x] **3. Pose Translation & Snapshot Fidelity (`gaps_v2.md` #2.5)**:
  - Tambah `Command::SetBoneTranslation`, dukungan `translation` opsional di `character_set_bone_pose`, dan perekaman delta translasi + rotasi pada `character_snapshot_pose_to_keyframe`.
- [x] **4. Dokumentasi Scope Boundary (`gaps_v2.md` #2.7)**:
  - Dokumentasikan batas lingkup efek/particle/gameplay di `mcp-contract.md` dan status resolusi penuh di `mcp-lowpoly-character-1to1-gaps_v2.md`.
- [x] **5. Verifikasi & Sinkronisasi**:
  - Integration test `v34_closes_all_gaps_v2_items`.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**134 passed, 0 failed**), dan `knl-view sources sync`.
