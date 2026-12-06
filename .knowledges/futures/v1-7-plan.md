# v1.7 Plan — Editable `.tessel` MCP Persistence & Limb-Isolated Skinning

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 104/104 PASS, `knl-view` synced)

## Checklist
- [x] **1. Per-Node Bone Mask (`tessel-core::character::rig`, `skin.rs`, `bus.rs`)**:
  - Tambahkan `node_bone_masks: BTreeMap<NodeId, Vec<BoneId>>` pada `CharacterRig` dan `Command::SetNodeBoneMask` (dengan Undo/Redo penuh).
  - Hormati `node_bone_masks` di `AutoSkinSolver::weights_for_vertex` sehingga mesh kaki/torso hanya menerima auto-weight dari tulang yang diizinkan (menghilangkan tarikan lengan ke pinggul/paha).
- [x] **2. MCP `project_save`, `project_open`, & `character_set_node_bone_mask` (`tessel-ai`)**:
  - `project_save`: simpan arsip `.tessel` atomik di dalam `allowed_export_dir` (divalidasi via `resolve_safe_export_path`).
  - `project_open`: muat ulang `.tessel` ke `SceneState` aktif dan reset `HistoryStack` (divalidasi via `resolve_safe_export_path`).
  - `character_set_node_bone_mask`: atur/hapus daftar `bone_ids` yang diizinkan memengaruhi sebuah node.
- [x] **3. Verifikasi & Sinkronisasi**:
  - Unit test round-trip `project_save`/`project_open` + `character_set_node_bone_mask` + traversal/symlink rejection.
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**104 passed, 0 failed**), dan `knl-view sources sync`.
