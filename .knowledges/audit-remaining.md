# Audit Remaining

## Aturan Append Audit

1. **Urutan Entri (Pertama Masuk Paling Atas)**: Entri yang pertama kali masuk berada paling atas di bawah garis `----- audit workspace ----`. Setiap entri baru wajib di-*append* di bagian paling bawah setelah separator `-------------`.
2. **Arti Status Flag (`0 | 1`)**:
   - `0` = **Belum diaudit** (hanya pencatatan / masih antre).
   - `1` = **Sudah diaudit**.
   - Berlaku untuk kedua jalur audit:
     - `rules <root>/audit.md` (`0` = belum diaudit dengan rules `<root>/audit.md`, `1` = sudah diaudit).
     - `raw audit & no knl-view` (`0` = belum diaudit secara raw tanpa `knl-view`, `1` = sudah diaudit).
3. **Keunikan `audit code`**: Gunakan kode unik berawalan `au-` (contoh: `au-001`, `au-002`) agar setiap item mudah dilacak dan tidak duplikat.
4. **Referensi & Scope Jelas**: `audit plan ref` wajib mengarah ke file rencana terkait (`./knowledges/{path/tofile}`) dan `phase/wave` diisi nomor/kode fase atau wave yang spesifik.
5. **Update Status, Bukan Hapus Historis**: Saat audit selesai dijalankan, ubah nilai `0` menjadi `1` pada field yang sesuai dan ringkas hasil/blocker di `notes` tanpa menghapus atau mengubah urutan entri.
6. **Format Tetap**: Pertahankan penamaan field dan separator `-------------` persis seperti template di bawah agar konsisten dan mudah dibaca maupun diparsing.
7. **Potensi Peningkatan (`potensi`)**: Catat peluang perbaikan atau peningkatan kualitas yang ditemukan selama audit (misalnya: peningkatan performa dari 30fps ke 60fps, proses lebih efisien, gambar lebih tajam, object lebih detail, dll) agar bisa ditindaklanjuti di wave berikutnya.

----- audit workspace ----

- audit code: au-*
- audit wave version: v*
- audit plan ref: ./knowledges/{path/tofile}
- phase/wave: {code numbers}
- rules <root>/audit.md : 0 | 1
- raw audit & no knl-view: 0 | 1
- notes:
- potensi:

-------------
- audit code: au-029
- audit wave version: v5.9-so1
- audit plan ref: ./knowledges/roadmap/post-v5-9-studio-organizer-and-strict-group-import-plan.md
- phase/wave: SO1
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `95478d8` — Fase SO1 (Strict `MainGroup -> ChildGroup -> Object` Import Contract di `TesselStudio`): `tessel-core` (`GroupPath::{is_studio_group, is_studio_main_group, is_studio_direct_child_group, studio_main_group}`, `Command::ImportModuleGroup::create_main_group`, `UndoDelta::RemoveImportedModuleGroup::{main_group_path, previous_main_render_ref}` menegakkan 3-level ketat `group-scenes/<main>/<child>` + single `ChildGroup` anchor di `scene_cmd.rs`/`revert.rs`, serta `so1_import_module_group_enforces_strict_main_child_object_hierarchy_and_undo_redo`); `tessel-io` (`ModuleImportOptions::child_group_name_override`, `PreparedModuleImport`/`ModuleImportReport` dengan `main_group_path`/`created_main_group`/`main_group_node_id`, `wrap_nodes_in_child_group_for_studio` untuk `.tessel` ungrouped/grouped, `.glb`, `.obj`, Opsi 1 & Opsi 2 menolak Child-of-Child, `Auto` resolving via `studio_main_group()`, standalone `.tessel` tetap bebas, serta `so1_strict_studio_import_wraps_grouped_tessel_glb_obj_into_main_child_object_and_roundtrips`); `tessel-ai` (skema & translator `project_import_module` dengan `child_group_name` dan respons `main_group_path`/`created_main_group`/`main_group_node_id` + uji kontrak strict studio). Semua verification gates lulus (`cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS [0 warnings], `cargo test --workspace` 639/639 passed [`tessel-core`: 222, `tessel-app`: 135, `tessel-ai`: 130 (126 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 76 (75 lib + 1 `parser_fuzz_smoke`), `tessel-render`: 76 (44 lib + 32/32 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant PASS, `knl-view sources sync` PASS). Belum diaudit formal.
- potensi: Selesaikan wiring jalur import GUI `TesselStudio` & drag-and-drop (`app.rs`) di Fase SO3, tampilan pohon `MainGroup -> ChildGroup -> Object` + checkbox grup di sidebar kanan (`inspector.rs`) di Fase SO2–SO3, serta pertimbangkan guard validasi tambahan jika diperlukan untuk perintah mutasi non-import (`CreateNode`/`SetNodeParent`) pada workspace `TesselStudio`.
