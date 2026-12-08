# Post-v5.9 TesselStudio Strict Group Import & Right-Sidebar Scene Organizer Plan

**Status:** `DONE` (`SO1: DONE` [commit `95478d8`]; `SO2–SO3: DONE`; `SO4 Invariant Hardening [F1–F6]: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Catatan Routing per Sub-Fase**:
> - **`SO1`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-io`, `tessel-ai`], `contract_change: true`, `complexity: high`, `risk: high` — menegakkan invarian `MainGroup -> ChildGroup -> Object` di `TesselStudio` serta merombak kontrak `prepare_module_import` / `ensure_single_group_anchor_for_studio` untuk `.tessel`, `.obj`, `.glb`, dan format mendatang).
> - **`SO2`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: low`, `risk: low` — pelebaran sidebar kanan, kerapian layout outliner, ellipsis `...` + tooltip hover nama lengkap, tombol hide/delete, dan pembedaan tampilan tree `TesselStudio` vs `Tessel`).
> - **`SO3`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: medium`, `risk: low` — checkbox `[ ]` per `Main Group` / `Child Group` untuk aksi bulk *select/move/hide/delete* via `Command::Transaction` yang sudah ada, serta pengalihan jalur import GUI `TesselStudio` di `app.rs`).

---

## 1. Konteks & Masalah Saat Ini

1. **Masalah Organizer & Hierarki `TesselStudio` vs `Tessel`**:
   - **`Tessel` (Standalone Asset)**: Boleh berisi *ungrouped object* di root maupun `group -> item`.
   - **`TesselStudio` (Modular Studio Scene)**: Harus terorganisir ketat sebagai `Main Group -> Child Group -> Object`. **`Main Group` tidak boleh berisi sebaran object secara langsung**; setiap object wajib berada di dalam `Child Group`.
2. **Masalah Import (`.tessel`, `.obj`, `.glb`, dan format mendatang) ke `TesselStudio`**:
   - Jalur import GUI (`crates/tessel-app/src/app.rs`) masih memakai `ContextualGroupPlacement::Auto` (bisa masuk sebagai child dari node/grup yang sedang terseleksi secara tidak terduga) atau `Command::ImportLowPolyMesh` (menjatuhkan mesh tanpa grup ke root).
   - `ensure_single_group_anchor_for_studio` (`crates/tessel-io/src/bundle/import.rs`) masih bergantung pada isi internal file yang di-import (jika file `.tessel` sudah memiliki 1 grup root, nama & strukturnya dibiarkan apa adanya alih-alih memastikan struktur `Main Group -> Child Group -> Object`).
3. **Masalah Ergonomi Sidebar Kanan (`crates/tessel-app/src/ui/inspector.rs`)**:
   - Lebar sidebar kanan terlalu sempit untuk hierarki grup bertingkat + tombol aksi.
   - Belum tersedia **checkbox `[ ]`** di samping `+` / `-` pada `Main Group` dan `Child Group` untuk kebutuhan *select*, *move*, dan aksi massal per grup.
   - Nama node/scene yang panjang belum dipotong rapi dengan elipsis **`...`** beserta **tooltip nama lengkap saat di-hover**, sementara tombol **hide/show** dan **delete** perlu ditata rapi agar tidak terdesak.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **SO1** | Invarian `MainGroup -> ChildGroup -> Object` di `TesselStudio` & refactor import `.tessel`/`.obj`/`.glb` (`prepare_module_import`, `project_import_module`) | 3 (`core`, `io`, `ai`) | `true` | `high` | `high` | **`neon`** | **`high`** | `DONE` |
| **SO2** | Lebarkan & rapikan sidebar kanan, pembedaan tree `TesselStudio` vs `Tessel`, nama panjang `...` + hover tooltip, serta kontrol *hide* & *delete* | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | **`medium`** | `DONE` |
| **SO3** | Checkbox `[ ]` per `Main Group` / `Child Group` (bulk *select*, *move*, *hide*, *delete*) & wiring jalur import GUI `TesselStudio` di `app.rs` | 1 (`app`) | `false` | `medium` | `low` | **`hydrogen`** | **`medium`** | `DONE` |
| **SO4** | Penutupan temuan audit `studio-strict-group-invariant-leaks_v1.md` (`F1`–`F6`): validator domain `studio_hierarchy.rs`, guard command bus & save/load, Outliner/Studio Panel/Parent ComboBox, converter/batch/MCP 3-level, dan glyph Phosphor | 5 (`core`, `io`, `ai`, `app`, `render` tests) | `true` | `high` | `high` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase SO1 — Strict `MainGroup -> ChildGroup -> Object` Import Contract (`DONE`, commit `95478d8`)
1. **`tessel-core` & `tessel-io` (`crates/tessel-io/src/bundle/import.rs`)**:
   - Terapkan aturan wajib untuk target `ModuleImportTarget::Studio` (`TesselStudio`):
     - **Opsi 1 (Buat `Main Group` baru)**: Membuat `Main Group` baru memakai nama proyek/file yang di-import, lalu seluruh object/grup internal hasil import dibungkus ke dalam **`Child Group`** di bawah `Main Group` tersebut.
     - **Opsi 2 (Masuk ke `Main Group` yang sudah ada)**: Membuat **`Child Group`** baru di bawah `Main Group` target untuk menampung seluruh object hasil import.
   - Dalam kedua kasus, **object hasil import (`.tessel` ungrouped/grouped, `.obj`, `.glb`, dll.) wajib selalu berada di dalam `Child Group`**, tidak pernah langsung di bawah `Main Group` ataupun root.
   - Pertahankan **`Tessel` (standalone)** tetap bebas (*ungrouped* di root atau `group -> item`).
2. **`tessel-ai` (`crates/tessel-ai/src/translator/project.rs`)**:
   - Selaraskan parameter & perilaku `project_import_module` agar mematuhi aturan `MainGroup -> ChildGroup -> Object` pada workspace `TesselStudio`.
- **Implementasi Terverifikasi (`95478d8`)**:
  - `tessel-core`: `GroupPath::{is_studio_group, is_studio_main_group, is_studio_direct_child_group, studio_main_group}`, `Command::ImportModuleGroup::create_main_group` & `UndoDelta::RemoveImportedModuleGroup::{main_group_path, previous_main_render_ref}` menegakkan 3-level ketat `group-scenes/<main>/<child>` + single `ChildGroup` anchor di `scene_cmd.rs`/`revert.rs`, serta uji `so1_import_module_group_enforces_strict_main_child_object_hierarchy_and_undo_redo`.
  - `tessel-io`: `ModuleImportOptions::child_group_name_override`, `PreparedModuleImport` & `ModuleImportReport` (`main_group_path`, `created_main_group`, `main_group_node_id`), `wrap_nodes_in_child_group_for_studio` (pembungkusan `ChildGroup` tanpa syarat untuk `.tessel` ungrouped/grouped, `.glb`, `.obj`), Opsi 1 (MainGroup + ChildGroup baru) & Opsi 2 (ChildGroup baru di bawah top-level MainGroup yang ada, menolak Child-of-Child), `Auto` melakukan resolusi ke atas via `studio_main_group()`, standalone `.tessel` tetap bebas, serta uji `so1_strict_studio_import_wraps_grouped_tessel_glb_obj_into_main_child_object_and_roundtrips`.
  - `tessel-ai`: Skema & translator tool `project_import_module` (parameter `child_group_name`, field respons `main_group_path`/`created_main_group`/`main_group_node_id`, serta uji kontrak strict studio).

### Fase SO2 — Right Sidebar Width, Tree Polish, Ellipsis `...` + Hover Tooltip, Hide & Delete (`DONE`)
1. **`crates/tessel-app/src/ui/inspector.rs`**:
   - Perlebar default/min width sidebar kanan sedikit agar hierarki, checkbox, nama panjang, dan tombol aksi tampil lega.
   - Tampilkan nama scene/grup/node dengan pemotongan **`...`** (*ellipsis*) bila melebihi lebar baris, lengkap dengan **tooltip nama penuh saat di-hover**.
   - Rapikan tombol **Hide/Show** (visibility) dan **Delete** di sisi kanan baris agar sejajar dan tidak bergeser saat nama panjang.
   - Tampilkan struktur organizer secara jelas: `Main Group -> Child Group -> Object` di `TesselStudio` vs `Group -> Item` / *ungrouped* di `Tessel`.
- **Implementasi Terverifikasi**:
  - `crates/tessel-app/src/ui/inspector.rs`: sidebar kanan diperlebar (`default_width(304.0)`, `width_range(268.0..=480.0)`), header outliner membedakan `TesselStudio` vs `Tessel` dengan badge `[Main Group]` / `[Child Group]`, label node memakai `TextWrapMode::Truncate` elipsis `...` + tooltip hover nama penuh/path grup, serta kontrol rata kanan untuk *visibility* (hide/show), *delete*, *rename*, dan *dup*.
  - Uji: `so2_so3_outliner_distinguishes_studio_hierarchy_and_supports_checked_group_bulk_actions` (`tessel-app`), `cargo test --workspace` 641/641 passed.

### Fase SO3 — Group Checkbox `[ ]` (Select, Move, Bulk Actions) & GUI Import Wiring (`DONE`)
1. **`crates/tessel-app/src/ui/inspector.rs`**:
   - Tambah **checkbox `[ ]`** di samping kontrol expand/collapse (`+`/`-`) untuk setiap `Main Group` dan `Child Group`.
   - Sediakan aksi berbasis grup tercentang (*Select group/children*, *Move / Translate* seluruh isi grup secara atomik via `Command::Transaction`, *Hide/Show*, *Delete*).
2. **`crates/tessel-app/src/app.rs`**:
   - Arahkan tombol import `.tessel`, `.glb`, dan `.obj` saat mode `TesselStudio` aktif agar selalu melalui pipeline `ImportModuleGroup` (membuat `Main Group` baru atau `Child Group` di bawah `Main Group` terpilih, selalu membungkus object ke dalam `Child Group`).
   - *(Dari `audit-remaining.md` `au-011`, `au-012`)*: Dukung *drag-and-drop* berkas `.tessel`/`.glb`/`.obj` langsung ke viewport `TesselStudio` (lewat pipeline `ImportModuleGroup`) serta *drag-and-drop* batch berkas legacy `.tessel` ke dialog Converter.
- **Implementasi Terverifikasi**:
  - `crates/tessel-app/src/ui/inspector.rs`: checkbox `[ ]` per grup (`OutlinerRenameState::checked_groups`) dengan bar aksi massal `Checked Groups (N)` (`Select`, `Move Δ` via `Command::Transaction`, `Hide`/`Show`, dan `Delete` subtree secara atomik).
  - `crates/tessel-app/src/app.rs` & `crates/tessel-app/src/ui/converter_dialog.rs`: wiring import GUI (`Cmd/Ctrl+I` dan `top_actions.import_mesh`) dirutekan lewat `import_studio_module` / `prepare_module_import` di `TesselStudio`, `resolve_studio_import_placement` memakai satu `Main Group` tercentang saat `selected_node` bernilai `None`, serta *drag-and-drop* (`handle_dropped_files`) mendukung impor direktori `.tessel`/`.glb`/`.obj` ke `TesselStudio` dan batch berkas legacy `.tessel` ke `ConverterDialogState`.
  - Uji: `so2_so3_outliner_distinguishes_studio_hierarchy_and_supports_checked_group_bulk_actions` & `so3_resolve_studio_import_placement_and_drag_drop_work` (`tessel-app`), `cargo test --workspace` 641/641 passed.

### Fase SO4 — Domain-Wide Strict Invariant Hardening & Outliner Glyph Fix (`DONE`, menutup `studio-strict-group-invariant-leaks_v1.md` `F1`–`F6`)
- **`tessel-core`**: Menambah unit `crates/tessel-core/src/scene/studio_hierarchy.rs` (`validate_studio_hierarchy`, `validate_studio_reparent`, `valid_studio_parent_candidates`, `next_unique_studio_group_path`, `wrap_nodes_into_studio_main_child`, `wrap_scene_into_studio_main_child`), `CoreError::StudioHierarchyViolation`, `SceneState::studio_workspace` / `is_studio_workspace()`, command atomik `SetStudioWorkspace`, `CreateStudioGroup`, `CreateInStudioChildGroup`, serta guard Studio pada `insert_validated_scene_node`, `SetNodeParent`, `DuplicateNode`, `DeleteNode`, dan `UpsertRenderRef`.
- **`tessel-io`**: Memanggil `validate_studio_hierarchy` di `save_studio_bundle` & `load_studio_bundle` (`bundle/studio.rs`) dan membungkus hasil `partition_mixed_scene_into_studio_groups` (`bundle/converter.rs`) ke 3-level `group-scenes/<medium>/<medium>_items`.
- **`tessel-ai`**: Memperbarui `batch.rs`, `error.rs` (`STUDIO_HIERARCHY_VIOLATION`), `guards.rs` (`execute_node_creation`, `execute_studio_conversion`), `translator/mesh.rs` (`mesh_import` & `mesh_create_*`), `voxel.rs`, `pixel.rs`, `scene.rs`, dan `tessel_change.rs` agar seluruh pintu MCP mematuhi 3-level Studio.
- **`tessel-app`**: Memperbarui `studio_panel.rs` (normalisasi `studio_main_group()` + `Command::CreateStudioGroup`), `inspector.rs` (Outliner `+ Main`/`+ Child`/`+`/`+ Light` sadar Studio, filter ComboBox `Parent`, toggle expand/collapse Phosphor `ToolIcon::Add`/`ToolIcon::Remove`), `icons.rs` (`LoopCut` → `INTERSECT` + uji ketersediaan glyph font), `tabs.rs`, dan `app.rs`.
- **Verifikasi**: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo tree -p tessel-core --depth 1`, `knl-view sources sync`, dan total **668/668** test lintas 5 crate (termasuk `gpu_smoke` 32/32) seluruhnya lulus.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
