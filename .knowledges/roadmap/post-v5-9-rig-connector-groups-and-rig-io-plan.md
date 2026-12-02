# Roadmap Plan — Character Rig Target Connector, Outliner Groups & Custom Rig I/O

**Status:** `DONE` (2026-11-27) — Seluruh sub-plan (`G1`, `G3`, `G2`, `G4`) telah selesai diimplementasikan, diaudit, diverifikasi, dan di-commit.

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Alasan Routing (`neon`):** Menyentuh `5` crate (`tessel-core`, `tessel-io`, `tessel-render`, `tessel-app`, `tessel-ai`), menambah kontrak `Command` bus (`SetNodeRigSkinned`, `SetCharacterRig`, `RenameBone`, `ReparentBone`), skema format `.tesselrig.json` + import skeleton `.glb`, serta konsistensi skinning lintas viewport dan glTF 2.0.

---

## 1. Masalah & Bukti Codebase

1. **Character Rig belum punya connector target objek (semua objek ikut terdeformasi):**
   - `SceneState` menyimpan satu rig global (`character_rig: Option<CharacterRig>` di `crates/tessel-core/src/scene/state.rs:159`), tanpa daftar opt-out/target objek.
   - `tessel-render` (`viewport.rs:244-560`, `overlay_pass.rs:243-251`), `tessel-app` (`selected_node_world_bounds`), `SkinnedBoundsCache`, dan `tessel-io` (`gltf/collect.rs` & `writer.rs`) melakukan auto-skinning ke **seluruh** node `VoxelVolume` dan `LowPolyMesh` yang terlihat kecuali node memiliki `node_parent_overrides` aktif.
   - Di GUI Inspector (`inspector.rs:533-604`), memilih `Bind to Bone: None` hanya melepas *rigid binding* lalu jatuh kembali ke smooth auto-skinning ke seluruh tulang; `Bone::deform` juga belum dihormati oleh `AutoSkinSolver`.
2. **Hierarki Group sudah ada di `tessel-core`/`tessel-io`/MCP, tetapi belum diekspos di GUI Outliner:**
   - `NodeKind::Group`, `SceneNode.parent`, `Command::CreateGroupNode`, `Command::SetNodeParent`, `Command::SetNodeExtras`, dan ekspor glTF nested `children` sudah berjalan penuh di `tessel-core` & `tessel-io`.
   - GUI **Scene Outliner** (`inspector.rs:942-1109`) masih merender node secara *flat* tanpa indentasi parent, tanpa tombol `+ Group`, dan tanpa kontrol ganti `Parent`.
3. **Belum ada Custom Rig Builder & Standalone Rig Export/Import di GUI/I/O:**
   - `tessel-core` sudah memiliki `AddBone`, `RemoveBone`, `SetBoneRestPosition`, `SetBoneRestRotation`, dll., namun belum memiliki `SetCharacterRig`, `RenameBone`, dan `ReparentBone`.
   - `tessel-io` belum memiliki format ekspor/impor template rig mandiri (`.tesselrig.json`) dan `import_glb_bytes` belum mengekstrak skeleton/skin/animasi dari `.glb`.
   - GUI `tessel-app` baru menyediakan preset `Biped 7` & `Humanoid 19`, belum ada pembuat rig kosong/custom, editor tulang (add/delete/rename/reparent/rest pos), serta aksi **Import Rig** / **Export Rig**.

---

## 2. Fase Eksekusi (Evaluasi `plan-model-routing-v1`)

| Sub-Plan | Cakupan & File Utama | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **G1. Rig ↔ Object Target Connector (Single Source of Truth)** | Tambah `#[serde(default)] pub unrigged_nodes: BTreeSet<NodeId>` + `CharacterRig::should_skin_node(node_id)` di `tessel-core/src/character/rig.rs`; hormati `Bone::deform` di `AutoSkinSolver` (`skin.rs`); tambah `Command::SetNodeRigSkinned { node_id, skinned }` (plus cleanup saat `DeleteNode`); seragamkan pengecekan `should_skin_node` di `tessel-render` (`viewport.rs`, `overlay_pass.rs`), `tessel-app` (`selected_node_world_bounds`, checklist **"Rig Target Objects"** + toggle **"Skinned by Rig"** di `inspector.rs`), `SkinnedBoundsCache`, dan `tessel-io` (`gltf/collect.rs`, `writer.rs`); tambah MCP tool `character_set_node_skinned`. | 5 (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-app`, `tessel-ai`) | `true` | `high` | `high` | **`neon`** |
| **G2. Hierarki Group & Parenting di GUI Scene Outliner** | Render **Scene Outliner** (`crates/tessel-app/src/ui/inspector.rs`) sebagai *tree* terindentasi berdasarkan `SceneNode.parent` (dengan collapse/expand, anti-cycle 16-hop, tombol **`+ Group`** → `Command::CreateGroupNode`, dan selector **`Parent`** per node → `Command::SetNodeParent` yang memfilter diri sendiri & descendant). | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** |
| **G3. Custom Rig Commands & Standalone Rig I/O (`.tesselrig.json` + `.glb` Skeleton)** | Tambah `Command::SetCharacterRig { rig: Option<CharacterRig> }`, `Command::RenameBone { bone_id, name }`, dan `Command::ReparentBone { bone_id, parent }` (anti-cycle, undoable via `HistoryStack`) di `tessel-core`; buat modul SRP `crates/tessel-io/src/rig_io.rs` untuk `export_rig_json_bytes` / `import_rig_json_bytes` (`RigTemplateFile` schema v1, strip `NodeId` scene-specific saat export, validasi acyclic + finite saat import) serta `import_glb_rig_bytes` di `mesh_io.rs`; ekspos tool MCP `character_export_rig` / `character_import_rig`. | 3 (`tessel-core`, `tessel-io`, `tessel-ai`) | `true` | `high` | `high` | **`neon`** |
| **G4. GUI Custom Rig Builder + Import / Export Rig** | Tambahkan **`New Empty Rig`**, **`Import Rig`** (`.tesselrig.json` / `.glb`), dan **`Export Rig`** (`.tesselrig.json`) lewat `AsyncJobSlot` + `rfd::FileDialog` di `tessel-app` (`app.rs`, `toolbar.rs`, `inspector.rs`), serta sub-panel **Bone Builder** (`+ Root Bone`, `+ Child Bone`, `Delete`, `Rename`, `Parent`, dan `Rest Pos X/Y/Z`) di `show_character_rig_section`. | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** |

---

## 3. Urutan Eksekusi & Quality Gate

1. **Urutan deterministik:** `G1` (`neon`) → `G3` (`neon`) → `G2` (`hydrogen`) → `G4` (`hydrogen`).
2. **Keamanan & Kompatibilitas:**
   - Seluruh field baru pada `CharacterRig` memakai `#[serde(default)]` agar file `.tessel` lama tetap ter-load tanpa breaking change.
   - Zero `unwrap()` / `expect()` di production path; `tessel-core` tetap headless; semua mutasi scene/rig lewat `Command` bus.
3. **Quality Gate per sub-plan:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, serta `knl-view sources sync`.
