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

-------------
- audit code: au-030
- audit wave version: v5.9-so2-so3
- audit plan ref: ./knowledges/roadmap/post-v5-9-studio-organizer-and-strict-group-import-plan.md
- phase/wave: SO2–SO3
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Uncommitted Phases SO2–SO3 (Right-Sidebar Scene Organizer & Strict `TesselStudio` GUI Import Wiring): `crates/tessel-app/src/ui/inspector.rs` (pelebaran panel kanan `tessel_inspector` ke `default_width(304.0)` / `width_range(268.0..=480.0)`, indikator hierarki `TesselStudio · Main Group → Child Group → Object` vs `Tessel · Group → Item / Ungrouped`, `outliner_row_label_and_tooltip` + `egui::TextWrapMode::Truncate` untuk elipsis `...` dan tooltip nama lengkap/path saat hover, `OutlinerRenameState::{checked_groups, group_move_delta}` dengan checkbox `[ ]` pada baris `NodeKind::Group` serta `show_checked_groups_bulk_bar` + `top_most_checked_groups` + `collect_group_subtree_ids` untuk aksi bulk *Select*, *Hide/Show*, *Delete*, *Clear*, dan *Move Δ* via `Command::Transaction`, plus uji `so2_so3_outliner_distinguishes_studio_hierarchy_and_supports_checked_group_bulk_actions`); `crates/tessel-app/src/app.rs` (`Cmd+I` & jalur `top_actions.import_mesh` di workspace `TesselStudio` dialihkan ke `ImportModuleGroup`, `resolve_studio_import_placement` memakai `ChildOf(main_gp)` saat `selected_node` kosong & tepat 1 grup tercentang atau fallback `Auto`, serta `handle_dropped_files` untuk drag-and-drop `.tessel`/`.glb`/`.obj` ke viewport `TesselStudio` maupun batch `.tessel` ke Converter dialog, plus uji `so3_resolve_studio_import_placement_and_drag_drop_work`); `crates/tessel-app/src/ui/converter_dialog.rs` (petunjuk teks kosong untuk drag-and-drop file legacy `.tessel`). Verification gates terverifikasi: `cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS, `cargo test --workspace` 641/641 passed (`tessel-ai`: 130, `tessel-app`: 137, `tessel-core`: 222, `tessel-io`: 76, `tessel-render`: 76), `cargo tree -p tessel-core --depth 1` PASS. Belum diaudit formal.
- potensi: Tambahkan overlay sorotan visual (*hover highlight*) saat drag-and-drop berkas ke viewport `TesselStudio` atau dialog Converter, serta dukungan opsional *shift-click range* untuk multi-seleksi checkbox grup di outliner sidebar kanan.

-------------
- audit code: au-031
- audit wave version: v5.9-ux1
- audit plan ref: ./knowledges/roadmap/post-v5-9-human-friendly-gui-ergonomics-plan.md
- phase/wave: UX1
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `5620672` — Fase UX1 (Transparent Camera Navigation, Planar Move Handles, `W/E/R` Shortcuts, Selectable Showcase Camera Gizmo, `H/V` Pan Locks & `PanBounds` Indicator, serta `View Renderer` First-Person Eye-Cam & Character Presets): `crates/tessel-render` (`camera.rs`: `GizmoAxis::{XY, XZ, YZ}`, `plane_basis()`, `intersect_ray_plane`, planar square picking pada `pick_move_gizmo`, `PanBounds::is_at_boundary`, uji `ux1_move_gizmo_picks_planar_handles_and_intersects_planes`; `overlay_pass.rs`: kotak bidang 3D `XY`/`XZ`/`YZ` di `push_move_gizmo` + `gizmo_origin_override`, uji `ux1_push_move_gizmo_emits_axis_arrows_and_planar_squares`; `viewport.rs`/`lib.rs`: `set_gizmo_origin_override` & re-export konstanta/helper); `crates/tessel-app` (`app.rs`: default `free_view = false`, wiring `selected_showcase_camera` -> `set_gizmo_origin_override`, `handle_viewport_navigation_shortcuts`, `View Renderer` `WalkthroughCameraView` toggle tombol `C` & sinkronisasi eye-cam pasca-`show_viewport`, `WalkthroughCharacterPreset` & `WalkthroughCharacterConfig` kustom; `ui/viewport.rs`: koeksistensi kamera & gizmo [`is_transform_gizmo_enabled` & `is_scene_gadget_interaction_enabled` tetap aktif di `free_view`], toggle-off tombol `Hand`/`Pan`/Camera Helper Dock + tombol `Select` & `Esc`, shortcut `W`/`E`/`R` & `H`/`V` pan axis lock, indikator sudut amber + badge `BOUND` saat `PanBounds` tercapai [`au-009`], `draw_move_planar_handles_overlay`, `ShowcaseCameraHandle::{Position, Target}` + `SceneGadgetDrag::CameraGizmo` + target diamond & kontrol `[CAM Rig | Target | ×]`, uji `ux1_camera_gizmo_coexistence_wer_shortcuts_pan_locks_and_planar_move`; `ui/view_renderer_bar.rs`: `WalkthroughCameraView::{ThirdPerson, FirstPersonEye}`, `WalkthroughCharacterPreset::{HumanStandard, ShortScout, TallHero, Custom}`, kontrol `H`/`Step`, `apply_walkthrough_camera_pose`, uji `ux1_walkthrough_eye_cam_and_character_presets_align_accurately`; `ui/status_bar.rs`, `ui/studio_panel.rs`, `ui/shortcuts_dialog.rs`: pembaruan badge pan lock, petunjuk `W/E/R`, `H/V`, `C`, dan dokumentasi shortcut). Semua 5 verification gates lulus (`cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS [0 warnings], `cargo test --workspace` 645/645 passed [`tessel-core`: 222, `tessel-app`: 139, `tessel-ai`: 130 (126 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 76 (75 lib + 1 `parser_fuzz_smoke`), `tessel-render`: 78 (46 lib + 32/32 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant PASS, `knl-view sources sync` PASS). Belum diaudit formal.
- potensi: Pertimbangkan *screen-space scale-invariant gizmo sizing* agar ukuran arrow & kotak bidang Move Gizmo tetap konstan pada jarak kamera sangat jauh/dekat, opsi *relative mouse pointer lock* saat `FirstPersonEye` aktif di `View Renderer`, serta lanjutkan Fase `UX2` (3D gizmo picking/drag untuk `SceneLight` & membuka kunci Sun gadget saat *Render Preview*).
