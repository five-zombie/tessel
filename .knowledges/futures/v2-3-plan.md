# v2.3 Plan — Inspector Parity: Outliner Visibility/Rename + Rig Bone Masks & Reset Pose

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 112/112 PASS, `knl-view` synced)

## Checklist
- [x] **1. Scene Outliner Parity (`tessel-app/src/ui/inspector.rs`)**:
  - Tambah toggle visibilitas per-node (`ToolIcon::EyeOpen`/`EyeClosed` → `Command::SetNodeVisibility`) dengan penandaan teks redup saat node tersembunyi.
  - Tambah inline rename node (`ToolIcon::Pencil` + `rename_node_if_changed` → `Command::RenameNode`) dengan dukungan Enter/blur commit dan Escape cancel.
- [x] **2. Character Rig Inspector Parity (`tessel-app/src/ui/inspector.rs`)**:
  - Tambah kontrol **Bone Mask (Allowlist)** per-node (`All` atau multi-toggle bone via `toggle_bone_in_mask` → `Command::SetNodeBoneMask`).
  - Tambah tombol **Reset All Pose** di header Pose Editor (`Command::ResetCharacterPose`).
- [x] **3. Verifikasi & Sinkronisasi**:
  - 3 unit test baru di `inspector.rs` (`toggle_bone_in_mask_adds_removes_and_clears_to_none`, `rename_node_if_changed_commits_trimmed_and_ignores_blank_or_same`, `inspector_renders_outliner_and_character_rig_without_panic`).
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**112 passed, 0 failed**), dan `knl-view sources sync`.
