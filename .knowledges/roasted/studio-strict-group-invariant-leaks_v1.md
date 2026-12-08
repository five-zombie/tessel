# Studio Strict Group Invariant Leaks & Outliner Expand Glyph v1

- **Severity**: `P1`
- **Class**: `BUG`
- **Status**: `CLOSED / FIXED` (`F1`–`F6` implemented & verified across `tessel-core`, `tessel-io`, `tessel-ai`, `tessel-app`, `tessel-render`; `0` open findings)
- **Scope**: `TesselStudio` (`.tesselstudio`): invarian `MainGroup -> ChildGroup -> Object`, import `.glb`/`.obj`/`.tessel`, Scene Outliner.
- **Trigger**: laporan owner: "scene group belum sesuai harapan", objek masih bisa tersebar di group, dan ikon `+`/`-` di outliner hanya tampil sebagai kotak.

## 1. Klaim Roadmap vs Kenyataan

`roadmap/post-v5-9-studio-organizer-and-strict-group-import-plan.md` menandai `SO1–SO3: DONE`. Yang benar-benar ditegakkan hanya **satu pintu**: `Command::ImportModuleGroup`. Invarian **tidak** ditegakkan di level scene/command bus, sehingga semua pintu lain masih bocor.

## 2. Yang Sudah Benar (terverifikasi dengan membaca kode)

| Pintu | Bukti |
| :--- | :--- |
| Import `.glb`/`.obj`/`.tessel` (GUI, drag-drop, `project_import_module`) | `crates/tessel-io/src/bundle/import.rs`: `wrap_nodes_in_child_group_for_studio` membungkus tanpa syarat (baris ~442, dipanggil ~589 dan ~783) |
| Penolakan di core | `crates/tessel-core/src/command/bus/scene_cmd.rs` (~1085–1108): target harus `group-scenes/<main>/<child>` dan root import wajib satu node `Group` |
| Routing GUI | `crates/tessel-app/src/app.rs` ~4256–4292 dan `handle_dropped_files` ~5038 memakai `prepare_module_import` |

## 3. Temuan (Kebocoran)

### F1 (P1, BUG): Outliner tetap menjatuhkan objek/grup liar di workspace Studio
`crates/tessel-app/src/ui/inspector.rs`, `show_outliner_section` (~2556):
- Tombol `+` (`create_outliner_node_command`, ~2282) membuat `CreatePrimitiveMesh` / `CreatePixelCanvas` / `CreateVoxelVolume` **di root**, tanpa `Child Group`.
- Tombol `+ Light` (`create_outliner_light_command`, ~2192) memakai `parent` = grup terpilih apa pun, atau root.
- Tombol `+ Group` (`create_outliner_group_command`, ~2178) hanya `CreateGroupNode`; **tidak** mendaftarkan `RenderRefEntry`, sehingga grup itu tidak dikenal sebagai Main/Child Group.
- Tidak ada percabangan `is_studio_workspace` pada ketiga tombol ini, padahal flag itu sudah dipakai untuk label header (~2631).
- Dampak: objek sebaran di root/Main Group. Saat disimpan, `save_studio_bundle` (`crates/tessel-io/src/bundle/studio.rs` ~213–219) menolak node yang tidak punya `RenderRefEntry` dengan error `is not assigned to any 'group-scenes/*' RenderRefEntry`. Jadi pengguna bisa membuat sebaran yang baru gagal saat Save.

### F2 (P1, BUG): `+ Child Group` bisa membuat Child-di-bawah-Child
`crates/tessel-app/src/ui/studio_panel.rs`:
- `resolve_active_studio_group` (~762) mengembalikan `group_path_for_node` terdalam (bisa sudah berupa Child Group).
- `create_studio_group(.., Some(parent))` (~775) hanya `parent.join("child_N")` tanpa menormalkan ke `studio_main_group()`. Hasilnya path kedalaman 4 (`group-scenes/a/b/child_1`), yang secara eksplisit ditolak oleh jalur import (`plan_child_under_existing_studio_main`, `import.rs` ~253) tetapi diloloskan di sini.
- Grup baru dibuat dengan `GroupTypeFile::LowPoly` tetap dan `Command::UpsertRenderRef` terpisah dari `CreateGroupNode` melalui langkah `Command::Transaction` + patch manual `root_node_id` setelahnya (~816–822, `let _ =` menelan error), jadi invarian root/member bergantung pada langkah yang tidak transaksional.

### F3 (P1, BUG): Jalur non-GUI menghasilkan Main Group berisi objek langsung (tanpa Child Group)
- `crates/tessel-io/src/bundle/converter.rs` `partition_mixed_scene_into_studio_groups` (~433–451): membuat `group-scenes/pixel_assets|voxel_assets|poly_assets` dengan `member_node_ids` berisi objek **langsung**. Ini yang dimaksud owner: konversi/`.tessel` lama menjadi Studio masih menyebar objek di group tanpa Child Group.
- `crates/tessel-ai/src/batch.rs` `prepare_scene_for_studio_save` (~156–174): membungkus seluruh scene ke `group-scenes/main` dengan semua node sebagai member langsung.
- `crates/tessel-ai/src/translator/mesh.rs` (~1011–1037) `mesh_import`, plus semua `mesh_create_*`: tidak sadar Studio; selalu `ImportLowPolyMesh`/`Create*` di root.

### F4 (P1, DEBT): Tidak ada penegak invarian di core maupun di loader
- `Command::CreateGroupNode`, `SetNodeParent` (`scene_cmd.rs` ~191, ~286), `DuplicateNode`, `DeleteNode` tidak mengenal aturan Studio.
- `SetNodeParent` dari Inspector (`inspector.rs` ~2957–3003, ComboBox "Parent") memungkinkan memindah objek ke parent mana pun, termasuk langsung ke Main Group atau ke root. Ini menembus invarian setelah import benar.
- `load_studio_bundle` (`studio.rs` ~702) memvalidasi `type_file`, NodeId unik, dan path group, tetapi **tidak** memvalidasi bahwa tiap objek berada di Child Group dan tiap Main Group hanya berisi Child Group. File lama/hasil F3 dapat dimuat apa adanya.
- `SceneState::group_path_for_node` (`scene/state.rs` ~1518) hanya mengambil path terdalam, tidak memvalidasi bentuk.

### F5 (P2, BUG, belum direproduksi): Glyph expand/collapse tampil kotak
- Tombol expand/collapse outliner (`inspector.rs` ~2808–2829) memakai karakter Unicode `▸` / `▾`, bukan `+`/`-`. Font hanya ditambah Phosphor (`app.rs` ~2112–2114, `egui_phosphor::add_to_fonts`); karakter geometris tersebut bergantung pada font bawaan egui, dan jika glyph tidak ada akan tampil sebagai kotak (tofu).
- Di tempat yang sama, SO3 menambahkan checkbox `[ ]` per grup (`inspector.rs` ~2830–2846), berdampingan dengan toggle. Owner menulis "cuma gambar kotak": bisa berarti glyph toggle bukan ikon, atau checkbox terbaca sebagai ikon. **Tidak dapat dibedakan tanpa screenshot GUI**; GUI tidak dijalankan dalam audit ini.
- Konteks: kode lain di app sudah memakai ikon Phosphor yang valid untuk `+`/`-` (`ToolIcon::Add`/`ToolIcon::Remove` → `PLUS`/`MINUS`, `icons.rs` ~147–148). Toggle outliner adalah satu-satunya tempat yang memakai karakter mentah. Karakter mentah lain dengan risiko sama: `┼` (`ToolIcon::LoopCut`, `icons.rs` ~170) dan `▾` pada label menu.
- Uji `all_tool_icons_paint_without_panic` (`icons.rs` ~485) hanya memeriksa tidak panic, tidak memeriksa glyph ada di font.

### F6 (P2, PROCESS): Celah pengujian
- Uji SO yang ada (`so1_...`, `so2_so3_...`, `so3_resolve_studio_import_placement_and_drag_drop_work`) hanya menguji jalur import dan tampilan outliner. Tidak ada uji bahwa membuat objek lewat outliner, `+ Child Group`, `SetNodeParent`, konversi legacy, batch, atau load menghasilkan scene yang tetap valid 3-level.
- Status `DONE` pada plan SO tidak memuat batasan "hanya jalur import".

## 4. Akar Masalah

Invarian diperlakukan sebagai **kebijakan jalur import**, bukan **invarian domain** yang dijaga satu tempat. Setiap pintu masuk (outliner, studio panel, parenting inspector, converter, batch, MCP mesh tools, loader) membuat keputusan sendiri, sehingga hanya import yang patuh.

## 5. Rekomendasi Perbaikan (satu jalur, menunggu persetujuan owner; tidak dikerjakan di audit ini)

1. Satu validator murni di `tessel-core` (misal `studio_hierarchy.rs`, Unit anchor, mengikuti pola `nano/sub-unit/unit`) yang memeriksa `MainGroup -> ChildGroup -> Object` pada `SceneState` dengan `render_refs`; tolak di `CreateGroupNode`/`SetNodeParent`/`Create*` bila `workspace = Studio` dan akan melanggar, dipanggil dari `save_studio_bundle` dan `load_studio_bundle`.
2. Outliner Studio: ganti `+`/`+ Light`/`+ Group` dengan aksi yang hanya membuat objek di dalam Child Group terpilih dan `+ Main Group`/`+ Child Group` via satu fungsi yang menormalkan parent ke `studio_main_group()`.
3. Converter, `prepare_scene_for_studio_save`, dan `mesh_import` MCP membungkus ke `Main -> Child` lewat helper yang sama dengan `wrap_nodes_in_child_group_for_studio`.
4. Ganti glyph toggle outliner ke `ToolIcon::Add`/`ToolIcon::Remove` dan tambahkan uji bahwa glyph yang dipakai ada di font; verifikasi dengan screenshot GUI.
5. Tambah uji invarian lintas pintu (outliner, parenting, converter, batch, load) dan perbarui status plan SO.

## 6. Verifikasi yang Dilakukan

- Sumber dibaca: `import.rs`, `scene_cmd.rs`, `studio.rs`, `converter.rs`, `batch.rs`, `translator/project.rs`, `translator/mesh.rs`, `inspector.rs`, `studio_panel.rs`, `icons.rs`, `app.rs`, `tabs.rs`.
- `knl-view sources trace` dijalankan untuk `import.rs`, `inspector.rs`, `studio_panel.rs`, `app.rs`, `scene_cmd.rs`, `command/mod.rs`; `in: []` pada `scene_cmd.rs` adalah batas resolver, bukan bukti tanpa pemanggil.
- Tidak dijalankan: GUI, `cargo test`, reproduksi F5. F1–F4 berasal dari pembacaan kode, bukan dari eksekusi.
## 7. Resolusi & Verifikasi Penutupan (`2026-12-09`)

Seluruh temuan **F1–F6** telah ditutup dengan menegakkan invarian `MainGroup (group-scenes/<main>) -> ChildGroup (group-scenes/<main>/<child>) -> Object` sebagai invarian domain terpusat:

| ID | Status | Ringkasan Implementasi |
| :--- | :---: | :--- |
| **F1** | `FIXED` | `crates/tessel-app/src/ui/inspector.rs`: Outliner di workspace `TesselStudio` kini menampilkan `+ Main` / `+ Child` (via helper terpusat `studio_panel::create_studio_group`), sedangkan tombol `+` (objek) dan `+ Light` hanya aktif bila `ChildGroup` terpilih dan dieksekusi lewat `Command::CreateInStudioChildGroup`. Delete grup menghapus subtree secara atomik; `Dup` dinonaktifkan untuk anchor Main/Child Group. |
| **F2** | `FIXED` | `crates/tessel-app/src/ui/studio_panel.rs`: `resolve_active_studio_main_group` & `create_studio_group` selalu menormalkan parent ke `GroupPath::studio_main_group()` (menghilangkan path depth ≥ 4) dan mengganti transaksi manual + `let _ =` dengan satu command atomik `Command::CreateStudioGroup`. |
| **F3** | `FIXED` | `crates/tessel-io/src/bundle/converter.rs` (`partition_mixed_scene_into_studio_groups`), `crates/tessel-ai/src/batch.rs` (`prepare_scene_for_studio_save`), `crates/tessel-app/src/app.rs` (`prepare_scene_for_bundle_save`), serta MCP `mesh_import`, `mesh_create_*`, `voxel_*`, `pixel_*`, `scene_add_*`, `guards.rs` kini seluruhnya membungkus/menempatkan objek ke dalam 3-level `MainGroup -> ChildGroup -> Object` via `wrap_nodes_into_studio_main_child` / `wrap_scene_into_studio_main_child` / `CreateInStudioChildGroup` / `ImportModuleGroup`. |
| **F4** | `FIXED` | Unit domain baru `crates/tessel-core/src/scene/studio_hierarchy.rs` (`validate_studio_hierarchy`, `validate_studio_reparent`, `valid_studio_parent_candidates`) + `CoreError::StudioHierarchyViolation` + `SceneState::studio_workspace` menegakkan invarian pada command bus (`insert_validated_scene_node`, `SetNodeParent`, `DuplicateNode`, `DeleteNode`, `UpsertRenderRef`), ComboBox `Parent` di `inspector.rs`, serta `save_studio_bundle` & `load_studio_bundle` di `crates/tessel-io/src/bundle/studio.rs`. |
| **F5** | `FIXED` | Toggle expand/collapse Outliner di `inspector.rs` diganti dari Unicode mentah `▸`/`▾` ke ikon Phosphor `ToolIcon::Add`/`ToolIcon::Remove`; karakter mentah `┼` pada `ToolIcon::LoopCut` (`icons.rs`) diganti ke `egui_phosphor::regular::INTERSECT`. Ditambahkan uji glyph font real non-tofu (`all_tool_icons_paint_without_panic_and_have_valid_font_glyphs`) dan uji headless egui (`f1_f5_studio_outliner_enforces_strict_main_child_object_creation_and_phosphor_toggle`). *(Catatan: verifikasi visual screenshot jendela GUI desktop interaktif tidak dijalankan pada sesi headless ini.)* |
| **F6** | `FIXED` | Ditambahkan uji invarian lintas pintu (`studio_hierarchy::tests::*`, `f4_save_and_load_studio_bundle_reject_flat_2_level_groups`, `f3_mcp_mesh_import_mesh_create_and_batch_enforce_studio_3_level_hierarchy`, `f1_f5_studio_outliner_enforces_strict_main_child_object_creation_and_phosphor_toggle`), seluruh fixture tes pra-SO1 di 5 crate diselaraskan ke 3-level, dan plan SO diperbarui. |

### Bukti Verification Gates
- `cargo fmt --check`: **PASS**
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warning, 0 error)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam`, `serde`, `thiserror` — headless invariant utuh)
- Test suite penuh lintas 5 crate (**668 passed, 0 failed**):
  - `tessel-core --lib`: 229 passed
  - `tessel-io` (`--lib` + `parser_fuzz_smoke`): 80 passed
  - `tessel-ai` (`--lib` + `direct_ai_e2e` + `mcp_http_fuzz_smoke`): 132 passed
  - `tessel-app`: 146 passed
  - `tessel-render` (`--lib` + `gpu_smoke`): 81 passed (49 + 32)
- `knl-view sources sync`: **PASS**

