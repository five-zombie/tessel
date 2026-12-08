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
- audit code: au-001
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF1c / Wave 1 (tessel-core)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit 9380f02 — Modular Contracts, WorldMatrixTable (A5), TwoLevelBvh (O3), Two-Tier History (tessel_change <-> scene_change) + 128 MiB byte cap (A7), DeltaJournal rollback (B1), ViewRendererReadOnly lock. Seluruh 483/483 test & clippy/fmt/bench lulus; belum diaudit formal.
- potensi:

-------------
- audit code: au-002
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF2a / Wave 2 (tessel-io)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit 7e9018d — Modular Bundle I/O MessagePack (named) + Zstd (.tessel 1 group-scene tanpa child-group & .tesselstudio group-scenes/ + child-group, studio/config, studio/ref), parallel Rayon decode/encode, write-only-dirty + atomic swap commit, & penolakan legacy v1/v2 ZIP+JSON di loader utama (A8, O7), plus known-length RLE serde & sync_next_node_id di tessel-core. Seluruh 489/489 test, clippy, fmt, headless tree, & knl-view sources sync lulus; belum diaudit formal.
- potensi:

-------------
- audit code: au-003
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF2b / Wave 2 (tessel-io)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Uncommitted working-tree implementation (`crates/tessel-io/src/bundle/converter.rs` & `crates/tessel-io/src/bundle/tests.rs`) — Legacy `.tessel` v1/v2 (ZIP+JSON) Converter (`convert_legacy_tessel`, `cleanup_legacy_palette`, `LegacyConversionOptions`, `LegacyConversionReport`), backup `.bak`/`.bak.<n>` otomatis, konversi single-medium ke `.tessel` v3 atau pemecahan mixed-medium ke `.tesselstudio` `group-scenes/`, dan pembersihan palette. Terverifikasi `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, & `cargo test --workspace` (492/492 passed). Belum diaudit formal; audit security/adversarial edge-case (symlinked `.bak` destination, path traversal pada entri ZIP legacy, & edge-case flattening grup mixed-scene besar) serta wiring GUI/CLI (`MF5c`, `MF6`) masih unaudited.
- potensi:

-------------
- audit code: au-004
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF3, MF4a, MF4b, MF4c, MF5a, MF5b, MF5c, MF5d, MF6 / Waves 2-4
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Remaining `PENDING` scope di `post-v5-9-tesselstudio-modular-format-plan.md` — seluruh fase `MF3` (contextual import & deduplicated `.glb`), `MF4a`/`MF4b`/`MF4c` (`tessel-render` culling/clay/GPU arena), `MF5a`/`MF5b`/`MF5c`/`MF5d` (`tessel-app` workspace split, outliner cache, bounded pan, & `View Renderer`), dan `MF6` (`tessel-ai` paginated `tessel_change`/`scene_inspect` & MCP guards) belum diimplementasikan dan belum diaudit.
- potensi:

-------------
- audit code: au-005
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF3 / Wave 2 (tessel-core, tessel-io)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `b0b7b16` — Contextual Module Import (`.tessel`/`.glb`/`.obj` -> main `group-scene` / selected `child-group`, reject nested `.tesselstudio` via `IoError::UnsupportedNestedStudioImport`, non-destructive `Palette::plan_merge_from` + `NodeId` & `CharacterRig::remap_node_ids`, atomic undoable `Command::ImportModuleGroup`), B7 `.glb` Vertex Index Deduplication + compact `u16` indices + `GlbPngCache` (content-addressed PNG cache + in-export image deduplication) + `KHR_mesh_quantization` option (`extensionsUsed`/`extensionsRequired` + quantized GLB roundtrip decode), and Modular Per-Group `.glb`/`.obj` export + Godot 4 manifest (`studio_manifest.godot.json`). All verification gates passed (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 495/495 passed, `cargo tree -p tessel-core` headless invariant, `knl-view sources sync`). Belum diaudit formal.
- potensi:

-------------
- audit code: au-006
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF4a / Wave 3 (tessel-render)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Phase MF4a (`A3`, `B3`, `O5`) terverifikasi selesai pada `tessel-render` (`viewport.rs` O(1) generation-cached `resolve_render_settings_hash`, `mesh_pass.rs` `pipeline` `Face::Back` vs `pipeline_double_sided` `None` + `shadow_depth_pipeline` vs `shadow_depth_pipeline_double_sided`, dan `overlay_pass.rs` selected-only wireframe pada scene padat + batas segmen per frame). Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 495/495 passed, `cargo tree -p tessel-core` headless invariant). Belum diaudit formal.
- potensi:

-------------
- audit code: au-007
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF4b / Wave 3 (tessel-render + WGSL)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `b1245bb` — Phase MF4b (`A6`, `O1`, `O2`, `B4`, `B5`) pada `tessel-render` & WGSL: pipeline terpisah `assets/shaders/structural_clay.wgsl` + `ClayUniform` (80B, bypass tekstur/shadow/glass/bloom), packed `StudioVertex3D` (44B, `Snorm8x4`/`Unorm8x4`) + `StructuralVertex` (24B, dipakai clay pass & shadow depth pass), `GroupArenaPool` per-group local-space GPU arenas (`crates/tessel-render/src/arena.rs`), `GpuTransformPool` (`GpuModelMatrix` 64B storage buffer + `InstanceRaw` 84B `VertexStepMode::Instance`), dan hardware GPU instancing untuk `SceneState::mesh_instances` maupun shared `Arc<LowPolyMesh>`. Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 505/505 passed termasuk 19/19 `gpu_smoke` & Naga WGSL validation, `cargo tree -p tessel-core` headless invariant, `knl-view sources sync`). Belum diaudit formal.
- potensi: Indirect multi-draw / per-arena frustum & occlusion culling (MF4c), GPU skinning untuk rigged character agar animasi karakter juga bebas CPU vertex re-upload, serta sub-allocation/compaction arena saat banyak grup dihapus atau diedit berulang.

-------------
- audit code: au-008
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF4c / Wave 3 (tessel-core, tessel-render)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `5d98e20` — Phase MF4c (`O6`, `O7`, §5.2 B) pada `tessel-core` & `tessel-render`: pure headless unified culling pipeline (`crates/tessel-core/src/scene/culling.rs`: `evaluate_unified_culling`, `FrustumPlanes`, `Zone/Portal` bidirectional reachability, `3-Ring View-Range` + small-prop far cull + `macro_landmark` + `view_range_override`, exact 3D convex silhouette `Wall Occluder` vs `TransparentDivider`), `StudioRenderConfig::effective_fog_for_post_process` V-Fog sync untuk PBR/NPR, `compute_near_mid_shadow_bounds` (`0–45m` Near+Mid shadow frustum + coarse anchor snap + shadow caster set hashing), parallel Rayon voxel chunk & low-poly meshing (`O7`), `<= 32 ref/frame` GPU rebuild budget (`sync_scene_with_budget` + `SyncBudgetReport`), serta $O(1)$ `studio/config` geometry-sync isolation. Verification gates Rust lulus 100% (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 511/511 passed termasuk 21/21 `gpu_smoke` & 159/159 `tessel-core`, `cargo tree -p tessel-core` headless invariant); `knl-view sources sync` gagal koneksi karena daemon AnchorDB (`127.0.0.1:7448`) offline saat eksekusi. Belum diaudit formal.
- potensi: Hierarchical software/GPU Hi-Z occlusion culling untuk occluder gabungan multi-dinding (L-shaped / multi-slab), cascade shadow map split Near/Mid opsional jika perlu detail ekstra pada jarak 0–10m, serta wiring auto-request-repaint di `tessel-app` saat `ViewportRenderer::has_pending_gpu_rebuilds()` aktif (`MF5c`).

-------------
- audit code: au-009
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF5a / Wave 4 (tessel-render, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `0283199` — Phase MF5a (Bounded Pan & Bottom-Right Camera Helper Dock) pada `tessel-render` & `tessel-app`: `PanAxisLock` (`Free`, `Horizontal`, `Vertical`), `PanBounds` (adaptive scene AABB margin + fallback `[-150, +150]` m), `OrbitCamera::pan_bounded` (kalibrasi FOV/tinggi viewport 1:1 + delta spike clamp + AABB clamp), `ToolIcon::PanHorizontal`/`PanVertical`, serta dock kanan bawah `[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]` (`show_camera_helper_dock`, auto-shift di atas Rotate HUD, aktif di seluruh mode 3D). Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 513/513 passed, `cargo tree -p tessel-core` headless invariant). Catatan: `knl-view sources sync` gagal terhubung karena AnchorDB lokal (`127.0.0.1:7448`) offline (`ECONNREFUSED`). Belum diaudit formal.
- potensi: Shortcut keyboard cepat untuk toggle kunci sumbu pan (mis. `H`/`V` saat pan mode aktif), indikator visual kecil di sudut dock saat target mencapai batas `PanBounds`, serta sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.

-------------
- audit code: au-010
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF5b / Wave 4 (tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `15fd83d` — Phase MF5b (`B2`: Outliner Tree Cache & Virtual Scrolling) pada `crates/tessel-app/src/ui/inspector.rs`: `OutlinerRowCache` keyed by `(scene_uid, revision, collapsed_hash)` dengan `Arc<Vec<OutlinerRow>>` + FNV-1a `hash_collapsed_nodes`, `egui::ScrollArea::show_rows` virtual scrolling pada `show_outliner_section` dan `Rig Target Objects` di `show_character_rig_section` dengan cache `Arc<Vec<(NodeId, String, bool)>>` per `(scene_uid, revision)`. Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 515/515 passed termasuk 2 unit test baru `mf5b_outliner_row_cache_invalidates_on_uid_revision_and_collapsed_hash` dan `mf5b_outliner_and_rig_targets_virtual_scroll_limits_visible_widgets`, `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi karena AnchorDB `127.0.0.1:7448` offline (`ECONNREFUSED`). Belum diaudit formal.
- potensi: Sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.


-------------
- audit code: au-011
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF5d / Wave 4 (tessel-core, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Phase MF5d (GUI Workspace Split Tessel vs Tessel Studio & Poly 2-Entry + 1-Click Upgrade) pada tessel-core & tessel-app — `GroupTypeFile::POLY_ENTRY_TIERS`/`label`/`upgrade_button_label`, `SceneState::single_asset_type_file`, `NewProjectKind::{MidPoly, TesselStudio}`, `TabSession::is_studio_workspace`, `top_bar.rs` dropdown `New -> Tessel / Tessel Studio` & `Poly ▾` 2-entry dropdown (`Low-Poly` & `Mid-Poly`) vs Tessel Studio `ASSEMBLY · ALL MEDIUMS` + `Clay Pass` bar, `ui/studio_panel.rs` dedicated Tessel Studio left toolbar & `studio/config` + `studio/ref` inspector + standalone 1-click poly upgrade, `tab_bar.rs` `[Studio]` badge, serta `app.rs` contextual studio module import job. Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 534/534 passed di seluruh 5 crate, `cargo tree -p tessel-core --depth 1` headless invariant). Belum diaudit formal.
- potensi: Drag-and-drop berkas `.tessel`/`.glb`/`.obj` langsung ke viewport Tessel Studio serta indikator workspace switcher pada status bar.

-------------
- audit code: au-012
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF5c / Wave 4 (tessel-core, tessel-render, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `68a0f24` — Phase MF5c (Studio UX, Virtual Studio 3-Stage & `View Renderer` Walkthrough + `au-008` pending GPU rebuild auto-repaint) pada `tessel-core`, `tessel-render`, & `tessel-app`: solver fisika `Spawn Character Helper` headless (`crates/tessel-core/src/scene/character_physics.rs`: kapsul `1.75m`, radius `0.30m`, `step_up <= 0.35m`, `max_slope <= 45°`, jump + gravitasi, iterative deepest-contact depenetration terhadap trimesh/voxel/box `TwoLevelBvh::query_colliders_aabb`), siklus Virtual Studio 3-tahap (`crates/tessel-core/src/scene/virtual_studio.rs`: `Modeling` -> `ColorStudio` -> `TexturingStudio`, `extract_virtual_studio_group` & `merge_virtual_studio_into_main` mempertahankan `Arc` & `dirty == false` grup tak tersentuh), `OrbitCamera::walk_noclip` (`WASD`+`Q/E`+`Shift`), rendering 3D terpadu Poly+Voxel+Pixel pada mode `View Renderer` + overlay kapsul `WalkthroughCapsuleOverlay` (`tessel-render`), Open/Save bundel direktori `.tessel`/`.tesselstudio`, dialog Converter v1/v2 (`converter_dialog.rs`) dengan auto-deteksi berkas legacy & `.bak` backup, bar Virtual Studio 3-tahap (`virtual_studio_bar.rs`) dengan atomic undoable commit ke Main Studio, bar & lock read-only total `View Renderer` (`view_renderer_bar.rs`, `viewport.rs`, `input.rs`, `top_bar.rs`, `toolbar.rs`, `inspector.rs`, `timeline.rs`, `status_bar.rs`, `command_palette.rs`, `shortcuts_dialog.rs`), serta wiring auto-request-repaint saat `ViewportRenderer::has_pending_gpu_rebuilds()` (`au-008`). Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 534/534 passed [`tessel-core`: 165, `tessel-app`: 132, `tessel-ai`: 112, `tessel-io`: 71, `tessel-render`: 54 termasuk 22/22 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga) & `knl-view sources sync` sinkron penuh (`74665 files, 3264 symbols, 8280 edges`). Belum diaudit formal.
- potensi: Opsi sudut pandang first-person eye-cam pada `Spawn Character Helper`, preset kustom tinggi/step-up karakter di HUD `View Renderer`, serta drag-and-drop batch berkas legacy `.tessel` ke dialog Converter.

-------------
- audit code: au-013
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-tesselstudio-modular-format-plan.md
- phase/wave: MF6 / Wave 4 (tessel-core, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `30a1cbb` — Phase MF6 (Global `tessel_change`, Paginated `scene_inspect` from `studio/ref`, Modular Import/Converter/View Renderer MCP Tools & Guards) pada `tessel-core` & `tessel-ai`: `GroupTypeFile::{max_triangles_per_mesh, allows_dense_sculpt_or_smooth_subdivide, max_smooth_subdivide_levels}` & `SceneState::{standalone_asset_type_file_lock, mark_render_refs_dirty_for_nodes}` (`tessel-core`), tool MCP baru `tessel_change` (`max_targets` default 250 / cap 500, `execution_deadline_ms` default 2500ms, `gpu_rebuild_budget` cap 32 ref/page, `cursor`/`next_cursor`, `dry_run`, zero-clone Delta-Journal page rollback, scoped warnings), `project_import_module` (contextual `.tessel`/`.glb`/`.obj`, reject nested `.tesselstudio`), `project_convert_legacy` (v1/v2 converter dengan `.bak`, palette cleanup, opsi `open_after`), `viewport_set_view_renderer` (`active`, `camera_walk_noclip`/`spawn_character_helper`), paginated/scoped `scene_inspect` (`group_path`, `limit`, `offset`, `include_bounds: false` + O(1) `studio/ref` `world_aabb`, `B8`), penegakan terpusat `View Renderer` read-only lock & `type_file` medium/poly-tier di semua 214 MCP tools (`guards.rs`), serta zero-clone Delta-Journal rollback pada `scene_batch` (`B1`). Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 540/540 passed [`tessel-core`: 165, `tessel-app`: 132, `tessel-ai`: 118, `tessel-io`: 71, `tessel-render`: 54 termasuk 22/22 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` sinkron penuh `74667 files, 3294 symbols, 8401 edges`). Belum diaudit formal.
- potensi: Server-side paginated session token untuk `tessel_change` berkapasitas ribuan target agar klien MCP tidak perlu mengirim ulang array `targets` di tiap halaman, serta ekspos inspeksi/undo per-grup `TesselChangeHistory` via MCP.

-------------
- audit code: au-014
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-realtime-ssao-plan.md
- phase/wave: C1c (tessel-core, tessel-render, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `ee9c76c` — Phase C1c Real-Time Screen-Space Ambient Occlusion (SSAO): `PostProcessSettings` SSAO fields (`ssao_enabled`, `ssao_radius`, `ssao_intensity`, `ssao_bias`) with `#[serde(default)]` & finite/clamp validation (`tessel-core`), `SsaoPass` (`ssao_pass.rs`) + `ssao_gbuffer.wgsl` (1x depth + view-space normal prepass via 24B `StructuralVertex`) + `ssao.wgsl` (32-sample Halton hemisphere kernel & 4×4 Bayer noise rotation texture, perspective + orthographic) + `ssao_blur.wgsl` (separable 5-tap H/V edge-preserving bilateral blur) + `post_composite.wgsl` AO modulation with HDR emissive preservation + automatic bypass in `draft_mode`, `structural_clay_only`, and bypassed NPR/analysis modes (`tessel-render`), MCP `scene_set_post_process` schema/translator/tests (`tessel-ai`), GUI Inspector Post-Processing `Screen-Space AO (SSAO)` controls & tests (`tessel-app`), and GPU smoke test `smoke_c1c_realtime_ssao_contact_shadows_draft_bypass_and_msaa_parity`. All verification gates passed (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 543/543 passed [`tessel-core`: 165, `tessel-app`: 132, `tessel-ai`: 118, `tessel-io`: 71, `tessel-render`: 57 including 23/23 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant, `knl-view sources sync` `74675 files, 3323 symbols, 8470 edges`). Belum diaudit formal.
- potensi: Half-resolution SSAO option dengan bilateral upsample untuk viewport 4K/iGPU rendah, dukungan alpha-mask cutout pada prepass SSAO agar foliage transparan tidak memproyeksikan AO kotak, serta integrasi SSAO khusus komponen ambient/IBL pada `mesh_3d.wgsl` jika diperlukan pemisahan fisik direct vs indirect light.

-------------
- audit code: au-015
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-soft-shadows-sss-and-dissolve-plan.md
- phase/wave: C2b (tessel-core, tessel-render, tessel-io, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `0e9cb7e` — Phase C2b Wrap Lighting / Cheap SSS & Alpha-Blend Fresnel Soft-Edge + 3D Procedural Noise Dissolve: properti `wrap_sss_strength`, `sss_tint`, `fresnel_fade_power`, `dissolve_noise_scale`, `dissolve_threshold` dengan `#[serde(default)]` & validasi finite/clamp pada `PaletteEntry`, `MeshMaterial`, dan `NodeMaterialOverride` + pemisahan chunk transparan di `greedy_mesh_chunk_split` (`tessel-core`); shader bersama `assets/shaders/common/wrap_sss_and_dissolve.wgsl` (`eval_wrap_sss`, `eval_fresnel_soft_alpha`, `fbm_dissolve_noise`) di `mesh_3d.wgsl` & `glass_3d.wgsl`, Palette Material LUT `256×4` `Rgba16Float`, `MaterialUniform` 128B, routing `alpha_blend` otomatis saat `fresnel_fade_power > 0`, serta GPU smoke test `smoke_c2b_wrap_sss_warm_shift_and_fresnel_noise_dissolve` (`tessel-render`); fallback aman ekspor glTF 2.0 (`alphaMode: "BLEND"/"MASK"` + `extras`) & roundtrip import `.glb` (`tessel-io`); dan tool MCP baru `palette_set_material` & `scene_set_node_shading` (total 216 MCP / 211 Direct AI) + paritas `palette_set_color` & `mesh_set_material` (`tessel-ai`). Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 547/547 passed [`tessel-core`: 166, `tessel-app`: 132, `tessel-ai`: 119, `tessel-io`: 72, `tessel-render`: 58 termasuk 24/24 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` `74676 files, 3345 symbols, 8536 edges`). Belum diaudit formal.
- potensi: Menambahkan kontrol slider GUI Inspector untuk Wrap/SSS & Fresnel/Dissolve pada panel Palette Material & Mesh Material (`tessel-app`), evaluasi noise dissolve pada `shadow_depth.wgsl` agar bayangan benda yang sedang dissolve ikut berlubang, serta dukungan emissive dissolve burn-edge opsional untuk efek VFX api/teleportasi.

-------------
- audit code: au-016
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-post-process-grading-dof-and-reflections-plan.md
- phase/wave: C2c–C2d (tessel-core, tessel-render, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `354388d` — Phase C2c (Color Grading, Vignette & Depth of Field) & Phase C2d (Mipmapping, 16x Anisotropic Filtering, Cubemap Reflection Probe & Real-Time Planar Reflections): perluasan `PostProcessSettings` (`contrast`, `saturation`, `shadow_tint`, `highlight_tint`, `vignette_strength`, `dof_enabled`, `dof_focus_distance`, `dof_aperture`) & `EnvironmentSettings` (`reflection_probe_enabled`, `reflection_probe_intensity`, `planar_reflection_enabled`, `planar_reflection_height`, `planar_reflection_intensity`, `planar_reflection_roughness_cutoff`) dengan `#[serde(default)]`, validasi finite/clamping, & undo/redo tests (`tessel-core`); `PostProcessUniform` 112B, shared 1x `Depth32Float` prepass (`execute_depth_prepass_only`), 12-tap Golden-Angle Poisson bokeh disc DoF di linear HDR dengan background-bleed guard (perspective + ortho), filmic contrast `0.18`, perceptual `sqrt(luma)` split-toning, vignette, Draft/Clay/NPR bypass, full CPU mipmap chain (`MipmapFilter::{SrgbColor, LinearData, NormalMap}`, NPOT-safe) + `anisotropy_clamp: 16` + `textureSampleGrad`, 64×64×6 5-mip prefiltered HDR Sky/Environment Cubemap Reflection Probe, half-res real-time horizontal Planar Reflection pass (`pipeline_planar_reflection` 1x MSAA, clip & winding flip, read-hazard-free dummy 1×1, alpha=0 fallback ke cubemap sky), `ShadowMapUniform` 368B, validasi Naga `reflection_cube.wgsl`, serta GPU smoke tests `smoke_c2c_color_grading_split_toning_vignette_and_dof` & `smoke_c2d_mipmaps_anisotropy_cubemap_and_planar_reflections` (`tessel-render`); paritas `scene_set_post_process` & `scene_set_environment` (`tessel-ai`); serta kontrol Inspector Color Grading, Vignette, DoF, Cubemap Reflection Probe, & Planar Reflections (`tessel-app`). Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 557/557 passed [`tessel-core`: 168, `tessel-app`: 132, `tessel-ai`: 119, `tessel-io`: 72, `tessel-render`: 66 termasuk 26/26 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` `74691 files, 3394 symbols, 8656 edges`). Belum diaudit formal.
- potensi: Mendukung planar reflection pada bidang miring/arbitrer selain horizontal (`planar_reflection_height`) beserta kontrol blur roughness multi-mip planar, depth-aware bilateral upsample atau half-res DoF untuk skena 4K dengan radius aperture besar, serta LUT color grading 3D (`.cube`) opsional pada pipeline post-process.

-------------
- audit code: au-017
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md
- phase/wave: S5 (tessel-core, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `b4d3ff5` — Penuntasan penuh Fase S5 (Character Rig, IK, Cloth, Secondary Motion & Advanced Animation GUI): verifikasi menyeluruh seluruh deliverable S5 (`inspector_s5.rs`, `timeline.rs`, `character/cloth.rs`, `character/ik.rs`, `tools/character.rs`, `translator/character.rs`) serta penutupan celah paritas & bug GUI tersisa — perbaikan live-drag debouncing inline `Clip Layers` (`weight` & `time_offset` kolaps ke 1 entri Undo via `commit_debounced_command`), tombol `-Key` (`Command::RemoveMorphWeightKeyframe`) di `Morph Targets / Blend Shapes`, ekspos kontrol `Bone Bezier` (`x1/y1/x2/y2`) saat `CubicBezier` aktif di Timeline, dan penyelarasan batas bawah `BoneColliderMeta` (`0.001..=1000.0`) agar 1:1 dengan skema MCP. Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 559/559 passed [`tessel-core`: 168, `tessel-app`: 134, `tessel-ai`: 119, `tessel-io`: 72, `tessel-render`: 66 termasuk 26/26 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` 74951 files, 3396 symbols, 8669 edges). Belum diaudit formal.
- potensi: Kontrol `contact_chains` kustom multi-kaki (quadruped) dan pilihan multi-surface node pada drawer `FloorClamp` GUI, serta indikator visual keyframe morph langsung di kanvas timeline karakter.

-------------
- audit code: au-018
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/external-tester-audit-plan.md
- phase/wave: T4 (tessel-ai, tessel-app, tester-kit)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit 5108ba6 — Penuntasan & re-verifikasi penuh Fase T4 (External Tester Audit Remediation & Regression Gate Closure) pada baseline v5.9 terkini (216 MCP tools, modular .tessel/.tesselstudio): dukungan open/save bundel direktori modular .tessel/.tesselstudio & prepare_scene_for_studio_save serta berbagi HistoryStack lintas operasi pada tessel batch (crates/tessel-ai/src/batch.rs + unit test run_batch_supports_modular_tesselstudio_bundle_roundtrip), pembaruan help CLI tessel batch (crates/tessel-app/src/main.rs), perluasan tester-kit/scripts/verify_t3.py menjadi 11/11 checks (216 MCP tools, guard VIEW_RENDERER_READ_ONLY, tessel_change dry_run, dan roundtrip .tesselstudio), serta pembaruan tester-kit/PLAYBOOK.md. Seluruh verification gates lulus (cargo fmt --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace 560/560 passed [tessel-core: 168, tessel-app: 134, tessel-ai: 120, tessel-io: 72, tessel-render: 66 termasuk 26/26 gpu_smoke], cargo tree -p tessel-core --depth 1 headless invariant terjaga, verify_t3.py 11/11 PASS, knl-view sources sync 74951 files, 3398 symbols, 8680 edges). Belum diaudit formal.
- potensi: Opsi flag eksplisit --format asset|studio pada tessel batch --save untuk membuat bundel direktori v3 .tessel tanpa mengandalkan ekstensi, serta integrasi uji interop .glb headless (Godot 4 / Blender / Three.js) dan smoke test clean-machine Windows/macOS di pipeline rilis.

-------------
- audit code: au-019
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md
- phase/wave: B3a–B3b (tessel-render, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit 14bd72c — Penuntasan & re-verifikasi penuh Fase B3a–B3b (Cloudflare-Safe HTTP Timeout, JSON-RPC `TIMEOUT` Error + Hint, SSE `notifications/progress`, Screenshot Format/Quality/Scale/Draft & Chunked Transfer `viewport_screenshot_read_chunk`): penyelarasan amplop error JSON-RPC `-32001` `TIMEOUT` + `hint` lintas HTTP timeout (`crates/tessel-ai/src/mcp/http.rs`), background render worker (`crates/tessel-app/src/mcp_render_worker.rs`), dan stdio MCP (`crates/tessel-ai/src/mcp/mod.rs`); perluasan klasifikasi heavy timeout `70s < 75s` & hint pemulihan untuk tool v5.9 (`tessel_change`, `project_import_module`, `project_convert_legacy`, `project_open`, `project_save`) dan `resources/read` `tessel://viewport/preview`; penambahan SSE `notifications/progress` pada `viewport_screenshot` (`render_screenshot_mcp_content_with_progress_cancellable_with_locked_store` di `crates/tessel-ai/src/headless.rs` + wiring `emit_progress` di `mcp_render_worker.rs`); serta tambahan unit test B3a–B3b. Seluruh verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 562/562 passed [`tessel-core`: 168, `tessel-app`: 135, `tessel-ai`: 121, `tessel-io`: 72, `tessel-render`: 66 termasuk 26/26 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` `74951 files, 3401 symbols, 8689 edges`). Belum diaudit formal.
- potensi: Dukungan lossy WebP (dengan kontrol kualitas `1..=100` setara JPEG) di `encode_rgba_image` jika ukuran payload WebP perlu ditekan lebih kecil dari lossless VP8L, serta streaming progress SSE opsional untuk ekspor bundel besar (`project_export` / `project_convert_legacy`).

-------------
- audit code: au-020
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-decals-and-static-batching-plan.md
- phase/wave: C2e–C2f (tessel-core, tessel-io, tessel-render, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit 47cc0f7 — Fase C2e Projected Decals (`NodeKind::Decal`, `DecalNode`/`DecalPreset`/`DecalBlendMode`, `Command::AddDecalNode`/`UpdateDecalNode`, `select_active_scene_decals`, `quat_from_decal_normal`, bundle/prefab/project serde & validation di `tessel-io`, deferred screen-space depth+normal reconstructed `DecalPass` + `assets/shaders/decal_3d.wgsl` dengan pipeline `Alpha`/`Multiply`/`Additive`, paritas 1x/4x MSAA, & decal wireframe gizmos, serta tool MCP `scene_add_decal` + dukungan `scene_inspect` sehingga total menjadi 217 MCP / 212 Direct AI) dan Fase C2f Static Draw-Call Batching (`static_batch.rs` + `ViewportRenderer::sync_scene_with_budget` yang menggabungkan `>= 2` static opaque palette/voxel/custom-material meshes per `GroupArenaKey` + state shader/material/texture/override identik ke shared world-baked batch buffers dengan tetap mempertahankan hierarki `SceneNode` user, ekspor glTF, selection highlight, NPR Sumi-e outlines, & per-node dirty rebuild caching), serta GPU smoke tests `smoke_c2e_projected_decals_crack_moss_stain_zero_zfighting_and_msaa_parity` & `smoke_c2f_static_draw_call_batching_reduces_draws_preserves_hierarchy_outlines_and_dirty_rebuild`. Seluruh 5 verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 573/573 passed [`tessel-core`: 172, `tessel-app`: 135, `tessel-ai`: 122, `tessel-io`: 72, `tessel-render`: 72 termasuk 28/28 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` `74966 files, 3470 symbols, 8838 edges`). Belum diaudit formal.
- potensi: Dukungan custom image texture upload pada `DecalNode::texture_id` (selain preset prosedural `crack`/`moss`/`stain`/`custom`), kontrol GUI Inspector & gizmo edit cepat untuk properti Decal, serta dukungan normal-map blending pada decal pass dan multi-draw indirect (`multi_draw_indexed_indirect`) untuk scene ribuan grup statis.

-------------
- audit code: au-021
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-smart-materials-gradient-and-palette-utils-plan.md
- phase/wave: C3a (tessel-core, tessel-render, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit 123a419 — Fase C3a (Procedural Smart Material Noise + Auto-Normal & Triplanar Mapping, Pattern Fill, & Built-in PBR Presets): `SmartMaterialNoiseKind` (`stone_grain`, `plaster`, `wood`, `organic_muscle`) + 3D triplanar noise bake & Sobel auto-normal/bump map dengan BFS UV-island dilation di `smart_material.rs`, generator pola prosedural `ProceduralPatternKind` (`brick`, `shingles`, `cobblestone`, `stripes`) & `generate_pattern_texture` di `pattern.rs`, preset PBR bawaan `PbrMaterialPreset` (`stone_weathered`, `terracotta`, `dark_iron`, `organic_matte`, `water`) di `preset.rs`, serta field `MeshMaterial` GPU triplanar (`triplanar_mapping`, `triplanar_scale`, `triplanar_sharpness`) di `tessel-core`; `MaterialUniform` 144B (`triplanar_params`), repeat 16x anisotropic sampler (`aniso_repeat_sampler`), sampling albedo & Whiteout triplanar normal di `mesh_3d.wgsl` & `glass_3d.wgsl`, pembaruan hash static-batching, dan GPU smoke test `smoke_c3a_smart_material_noise_triplanar_patterns_and_pbr_presets` di `tessel-render`; pembaruan `mesh_fill_smart_material`, `mesh_set_material`, `palette_set_color`, `palette_set_material` + tool MCP baru `mesh_fill_pattern` & `palette_list_presets` (total 219 MCP tools) dengan paritas View Renderer read-only guard di `tessel-ai`; serta attach otomatis `normal_map` Smart Material di GUI `inspector_s4.rs` (`tessel-app`). Seluruh 5 verification gates lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 579/579 passed [`tessel-core`: 176, `tessel-app`: 135, `tessel-ai`: 123, `tessel-io`: 72, `tessel-render`: 73 termasuk 29/29 `gpu_smoke`], `cargo tree -p tessel-core --depth 1` headless invariant terjaga, `knl-view sources sync` `74972 files, 3518 symbols, 8969 edges`). Belum diaudit formal.
- potensi: Kontrol GUI Inspector khusus untuk memilih Smart Material noise kind, Pattern Fill (`brick`/`shingles`/`cobblestone`/`stripes`), tombol 1-klik PBR Preset, dan toggle GPU Triplanar Mapping di `tessel-app`, serta opsi ekspor roughness map per-texel (`ORM`) pada `tessel-io` glTF 2.0 saat `roughness_variation > 0` dan opsi triplanar di ruang objek lokal (selain world-space) untuk mesh bergerak/beranimasi.


-------------
- audit code: au-022
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-procedural-modeling-array-scatter-sweep-plan.md
- phase/wave: D1b (tessel-core, tessel-render, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `ca13c6c` — Fase D1b Array & Controlled Scatter: `LinearArrayParams`, `RadialArrayParams`, & generator array (`crates/tessel-core/src/mesh/ops/array.rs`), `ScatterRegion` (`Disc`/`BoxArea`/`Curve`), `ScatterParams`, & deterministic controlled scatter (`crates/tessel-core/src/scene/scatter.rs`), serta `Command::ArrayLinearMesh`/`ArrayRadialMesh` di `tessel-core`; tool MCP baru `mesh_array_linear`, `mesh_array_radial`, & `scene_scatter` (`crates/tessel-ai/src/tools/mesh.rs`, `tools/scene.rs`, `translator/mesh_d1.rs`, `translator/scene.rs`, `guards.rs`); serta GPU instancing smoke test `smoke_d1b_and_d1c_radial_array_scatter_instancing_and_auto_smooth_split_normals` di `tessel-render`. Seluruh verification gates Rust lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 593/593 passed [`tessel-core`: 187, `tessel-app`: 135, `tessel-ai`: 125 (121 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 72, `tessel-render`: 74 (44 lib + 30/30 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED 127.0.0.1:7448`). Belum diaudit formal.
- potensi: Dialog GUI Array & Scatter di `tessel-app`, per-instance color tint jitter pada `scene_scatter` melalui `InstanceRaw::inst_color_tint`, serta akselerasi spatial grid Poisson-disc untuk sebaran >512 instance.

-------------
- audit code: au-023
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-mesh-topology-modifiers-and-spatial-edit-plan.md
- phase/wave: D1c–D1d (tessel-core, tessel-render, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `ca13c6c` — Fase D1c (Loop Cut, 3D Noise Displace & Auto-Smooth Split Normals): `LoopCutTarget`/`LoopCutParams` (`crates/tessel-core/src/mesh/ops/loop_cut.rs`), `DisplaceNoiseKind` (`Perlin`/`Simplex` 3D) & `DisplaceDirection` (`crates/tessel-core/src/mesh/ops/displace.rs`), `LowPolyMesh::auto_smooth_angle_deg` + angle-based split normals di `to_triangulated_flat` & preservasi di `topology.rs`, `local_geo_fp` cache fingerprint di `crates/tessel-render/src/viewport.rs` + GPU smoke `smoke_d1b_and_d1c_radial_array_scatter_instancing_and_auto_smooth_split_normals`, preservasi `auto_smooth_angle_deg` di `crates/tessel-app/src/ui/toolbar.rs`, serta tool MCP `mesh_loop_cut`, `mesh_displace_noise`, & perluasan `mesh_set_shading` (`auto_smooth_angle_deg`). Fase D1d (Modifier Stack MCP, Spatial Filter & Proportional Editing): `Command::RemoveMeshModifier`/`ApplyMeshModifiers`, tool MCP baru `mesh_list_modifiers`/`mesh_remove_modifier`/`mesh_apply_modifiers` + View Renderer read-only guard (`guards.rs`, total 227 MCP tools / 222 Direct AI), `MeshSpatialFilter` (`normal_dir`, `facing`, `y_range` di `crates/tessel-core/src/mesh/ops/spatial_select.rs`) lintas `mesh_inspect`, `mesh_list_vertices`, `mesh_set_face_material`, `mesh_extrude_face`, `mesh_inset_face`, `mesh_translate_face`, `mesh_subdivide_face`, `mesh_flip_normals`, `mesh_move_vertices`, & `mesh_displace_noise`, serta `ProportionalFalloff` (`Smooth`/`Linear`/`Sharp`) + `move_mesh_vertices_proportional` (`falloff_radius`, `falloff_type`) pada `mesh_move_vertices`. Seluruh verification gates Rust lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 593/593 passed [`tessel-core`: 187, `tessel-app`: 135, `tessel-ai`: 125 (121 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 72, `tessel-render`: 74 (44 lib + 30/30 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED 127.0.0.1:7448`). Belum diaudit formal.
- potensi: Live non-destructive modifier stack preview di `tessel-render` sebelum `mesh_apply_modifiers`, slider GUI `auto_smooth_angle_deg` & kontrol reorder modifier (`mesh_move_modifier`) di `tessel-app`, serta ring gizmo radius proportional editing interaktif di viewport.

-------------
- audit code: au-024
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-csg-sculpt-remesh-and-billboards-plan.md
- phase/wave: D2a (tessel-core, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `2baab01` — Fase D2a (Manifold-Safe CSG Boolean, Bridge/Stitch & Live Symmetry `mirror_x`): operasi CSG Boolean (`CsgOperation::{Union, Difference, Intersection}`, `boolean_meshes`/`boolean_meshes_local`, `f64` BVH + 27-neighbor spatial vertex welding + constrained 2D PSLG ear-clipping + Van Oosterom-Strackee generalized winding number + micro-perturbation retry di `crates/tessel-core/src/mesh/ops/csg.rs`), bridge/stitch (`MeshBridgeMode::{EdgeLoop, VoxelRemesh}`, `bridge_meshes`, auto facing-cap/polar-fan opening, zero-twist quad/zipper collar, & local SDF smooth-min Naive Surface Nets + Taubin smoothing di `crates/tessel-core/src/mesh/ops/bridge.rs`), live X-symmetry `mirror_x` (`extrude_faces_with_mirror_x` region-aware center-seam, `inset_faces_with_mirror_x`, `move_mesh_vertices_symmetric` proportional blend di `crates/tessel-core/src/mesh/ops/symmetry.rs`), serta `Command::{BooleanLowPolyMesh, BridgeLowPolyMeshes, ExtrudeMeshFaces, InsetMeshFaces}` & `MoveMeshVertices.mirror_x` di `tessel-core`; tool MCP baru `mesh_boolean` & `mesh_bridge` (total 229 MCP tools / 224 Direct AI), parameter `mirror_x` pada `mesh_extrude_face`/`mesh_inset_face`/`mesh_move_vertices`, guard View Renderer & `type_file` (`target_node_id`/`target_node_name`), klasifikasi heavy timeout HTTP, pembaruan instruksi MCP, dan uji roundtrip/undo (`crates/tessel-ai/src/translator/mesh_d2.rs`, `tools/mesh.rs`, `translator/tests.rs`). Seluruh verification gates Rust lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 605/605 passed [`tessel-core`: 198, `tessel-app`: 135, `tessel-ai`: 126 (122 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 72, `tessel-render`: 74 (44 lib + 30/30 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED 127.0.0.1:7448`). Belum diaudit formal.
- potensi: Coplanar quad re-merging (dissolving unnecessary interior triangulation diagonals on flat CSG faces) agar hasil Boolean arsitektural lebih bersih untuk `mesh_loop_cut`, kontrol GUI Inspector/Toolbar untuk Boolean & Bridge serta toggle Live Mirror-X di `tessel-app`, dan sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.

-------------
- audit code: au-025
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-csg-sculpt-remesh-and-billboards-plan.md
- phase/wave: D2b (tessel-core, tessel-render, tessel-io, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `b49a4a6` — Fase D2b (Sculpt Brushes `flatten`/`pinch`/`draw_sharp`, Soft-Paint Falloff pada `mesh_paint_spot`, Voxel Organic Smooth Remesh `dual_contouring`/`laplacian` pada `voxel_convert_to_lowpoly`, & `mesh_create_billboard` crossed-plane / GPU camera-facing alpha cards): `SculptBrushKind::{Flatten, Pinch, DrawSharp}` (`sculpt.rs`), `evaluate_paint_falloff`/`blend_rgba_over`/`MeshTexture::paint_disc_soft`/`PaintSpot3DParams` (`paint.rs`, `texture.rs`), `VoxelRemeshMode::{Greedy, DualContouring, Laplacian}`/`voxel_to_lowpoly_with_params` (`voxel_remesh.rs`), `BillboardMode`/`BillboardStyle`/`BillboardTexturePreset`/`create_billboard_mesh` (`billboard.rs`), & `Command::CreateBillboardMesh` di `tessel-core`; GPU camera-facing vertex basis `eval_billboard_basis` (`model_transform.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`), `MaterialUniform` 160B (`billboard_params`, `VERTEX_FRAGMENT` binding 3), static-batch bypass & rotated bounds (`viewport.rs`, `static_batch.rs`), dan GPU smoke test `smoke_d2b_billboard_crossed_and_camera_facing_alpha_cards` di `tessel-render`; glTF 2.0 `extras.tessel_billboard_mode` export/import roundtrip di `tessel-io`; paritas toolbar/viewport di `tessel-app`; serta tool MCP baru `mesh_create_billboard` (total 230 MCP tools / 225 Direct AI) & perluasan `mesh_sculpt_stroke`, `mesh_paint_spot`, `voxel_convert_to_lowpoly`, `mesh_set_material`, heavy timeout `voxel_convert_to_lowpoly`, dan unit tests roundtrip/undo/guard di `tessel-ai`. Seluruh verification gates Rust lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 615/615 passed [`tessel-core`: 205, `tessel-app`: 135, `tessel-ai`: 127 (123 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 73 (72 lib + 1 `parser_fuzz_smoke`), `tessel-render`: 75 (44 lib + 31/31 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED 127.0.0.1:7448`). Belum diaudit formal.
- potensi: Menambahkan kontrol GUI Inspector/Toolbar untuk soft-paint falloff/hardness/opacity, opsi organic remesh (`Dual Contouring` / `Laplacian`) pada tombol `Convert to Mesh` di mode Voxel, dialog/preset pembuatan Billboard di `tessel-app`, dukungan QEF sharp-feature Dual Contouring opsional untuk hard-surface voxel, serta sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.

-------------
- audit code: au-026
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-auto-unwrap-gi-bake-and-polyguard-plan.md
- phase/wave: D2c (tessel-core, tessel-ai, tessel-app)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `3f3edb8` — Fase D2c (Polycount Guard & Angle-Based LSCM Auto-Unwrap UV): `tessel-core`: `CoreError::PolycountGuardExceeded`, `crates/tessel-core/src/mesh/polyguard.rs` (`PolyGuardSeverity`/`PolyGuardWarning`/`PolyGuardReport`, `estimate_smooth_subdivide_counts`, `evaluate_smooth_subdivide_guard`, `evaluate_texture_bake_guard`, `estimate_voxel_remesh_counts`, `evaluate_voxel_remesh_guard`, `evaluate_bridge_remesh_guard`, `check_generated_triangle_limit`; defaults warn `16_000` / hard `65_536` / abs `250_000` tris & `3_000_000_000` bake ray-BVH budget), `crates/tessel-core/src/mesh/ops/auto_unwrap.rs` (`AutoUnwrapParams`/`AutoUnwrapReport`, `auto_unwrap_mesh`, `audit_mesh_uvs` — angle-based region growing + cone limit + LSCM Jacobi-PCG conformal flattening + foldover/self-overlap recursive bisection + 2D convex-hull OBB rotation + texel density equalization + Skyline Bottom-Left island packing + exact 2D SAT overlap audit), `Command::AutoUnwrapMesh`, `max_triangles` support on `Command::SmoothSubdivideMesh`/`BakeParams`/`SmartMaterialParams`/`VoxelRemeshParams`/`MeshBridgeParams`, & `smooth_subdivide_mesh_with_limit`; `tessel-ai`: new MCP tool `mesh_unwrap_auto` (total 231 MCP / 226 Direct AI tools), `max_triangles` & structured `warnings`/`polyguard` metadata on `mesh_smooth_subdivide`, `mesh_bake_maps`, `mesh_fill_smart_material`, `mesh_fill_pattern`, `voxel_convert_to_lowpoly`, & `mesh_bridge`, `POLYCOUNT_LIMIT_EXCEEDED` structured error & hint (`error.rs`), `guards.rs` fix for `mesh_smooth_subdivide` `iterations` + exact subdivision estimation, heavy HTTP timeout classification (`mesh_unwrap_auto`, `mesh_smooth_subdivide`), MCP instructions, and unit tests (`phase_d2c_auto_unwrap_and_polyguard_mcp_roundtrip_warnings_and_blocks`); `tessel-app`: `toolbar.rs` `Command::SmoothSubdivideMesh { node_id, max_triangles: None }`. Seluruh verification gates Rust lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 624/624 passed [`tessel-core`: 213, `tessel-app`: 135, `tessel-ai`: 128 (124 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 73 (72 lib + 1 `parser_fuzz_smoke`), `tessel-render`: 75 (44 lib + 31/31 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED 127.0.0.1:7448`). Belum diaudit formal.
- potensi: Tambahkan kontrol tombol/dialog GUI `Auto-Unwrap UV` (angle limit, margin, LSCM toggle) & toast/warning visual Polycount Guard di `tessel-app`, paralelisasi LSCM chart flattening lintas pulau via Rayon untuk mesh organik >30k segitiga, opsi multi-chart UV island margin berbasis pixel target (`margin_px` terhadap resolusi tekstur), serta sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.

-------------
- audit code: au-027
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-auto-unwrap-gi-bake-and-polyguard-plan.md
- phase/wave: D2d (tessel-core, tessel-render, tessel-io, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `2a1720d` — Fase D2d (CPU Single-Bounce GI Lightmap / Vertex Bounce Bake, Viewport Preview Binding, & `.glb` Roundtrip): `tessel-core`: `LowPolyMesh::lightmap`, `MeshMaterial::lightmap_intensity` (`0.0..=4.0`), `Command::SetMeshLightmap`/`UndoDelta::RestoreMeshLightmap` (atomic undo/redo + `memory.rs` + `diff.rs` + version/generation bumps), `BakeMapKind::{Lightmap, VertexGi}`, `BakedMaps::{lightmap, vertex_gi, gi_scene_triangles, gi_scene_lights}`, `GiBakeParams`, `MAX_GI_SCENE_BVH_TRIANGLES` (`500_000`), `bake_mesh_maps_in_scene` & `crates/tessel-core/src/mesh/bake_gi.rs` (world-space scene BVH lintas `LowPolyMesh` + `VoxelVolume`, direct key sun + Point/Spot `SceneLight` shadow rays, cosine-weighted Fibonacci hemisphere dengan Cranley-Patterson rotation untuk 1-bounce diffuse/emissive GI + sky visibility, BFS RGB dilation, per-vertex `COLOR_0` GI, Polycount Guard ray-budget, & 3 unit tests); `tessel-render` & WGSL: `MaterialUniform` 176B (`lightmap_params`), `@group(0) @binding(12)` `lightmap_tex` (`Rgba8UnormSrgb` + `MipmapFilter::SrgbColor`) di `mesh_bindings_and_shadow.wgsl`, `ibl_and_hemisphere.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`, `mesh_pass.rs`, `viewport.rs`, `static_batch.rs`, `shaders.rs`, serta GPU smoke test `smoke_d2d_single_bounce_gi_lightmap_and_vertex_bounce_preview` (`tests/gpu_smoke.rs`); `tessel-io`: validasi `project.rs`, ekspor `.glb` `TEXCOORD_1` + embedded PNG + `extras.tessel_lightmap_texture`/`tessel_lightmap_intensity` + `COLOR_0` (`gltf/helpers.rs`, `gltf/writer.rs`), roundtrip import (`mesh_io.rs`), & test `d2d_gi_lightmap_and_vertex_gi_glb_export_roundtrip`; `tessel-ai`: perluasan `mesh_bake_maps` (`lightmap`/`vertex_gi`, `direct_intensity`, `bounce_intensity`, `sky_intensity`, `include_scene_occluders`, `attach_lightmap`, `attach_vertex_gi`, `lightmap_intensity`, `<prefix>_lightmap.png`, Polycount Guard) & `mesh_set_material` (`lightmap_intensity`, `clear_lightmap`), pembaruan instruksi MCP (`mcp/mod.rs`), & test `phase_d2d_single_bounce_gi_lightmap_and_vertex_gi_mcp_roundtrip_and_undo`. Seluruh verification gates Rust lulus (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 630/630 passed [`tessel-core`: 216, `tessel-app`: 135, `tessel-ai`: 129 (125 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 74 (73 lib + 1 `parser_fuzz_smoke`), `tessel-render`: 76 (44 lib + 32/32 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant terjaga); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED 127.0.0.1:7448`). Belum diaudit formal.
- potensi: Paralelisasi rasterisasi & raytrace texel `bake_gi.rs` lintas baris menggunakan Rayon di crate consumer/fitur opsional untuk lightmap `>= 512px`, kontrol tombol GUI Inspector `Bake GI Lightmap / Vertex Bounce` + slider `Lightmap Intensity` di `tessel-app`, dukungan HDR RGBM/Rgba16Float lightmap untuk intensitas GI >1.0 tanpa clamping, dukungan multi-bounce opsional (2nd bounce), serta sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.

-------------
- audit code: au-028
- audit wave version: v5.9
- audit plan ref: .knowledges/roadmap/post-v5-9-glb-handoff-lods-atlas-and-prefabs-plan.md
- phase/wave: D3b (tessel-core, tessel-io, tessel-ai)
- rules <root>/audit.md : 0
- raw audit & no knl-view: 0
- notes: Commit `f2ea645` — Fase D3b (GLB Auto-LOD, Texture Atlas Merging, Instancing & Palette Material Names, `scene_instance_node`, & Scene Budget Report di `mesh_preflight`): `tessel-core`: QEM iterative edge-collapse Auto-LOD (`crates/tessel-core/src/mesh/ops/lod.rs`: `normalize_lod_ratios`, `decimate_mesh_for_lod`, `generate_mesh_lods` dengan preservasi UV/palet/vertex-color/skin-weight), deterministic shelf Texture Atlas packer dengan gutter extrusion & companion normal/AO/lightmap packing (`crates/tessel-core/src/mesh/ops/atlas.rs`: `AtlasOptions`, `AtlasUvRect`, `PackedAtlas`, `pack_texture_atlas`, `pack_companion_atlas`, `mesh_uvs_in_unit_square`, `remap_mesh_uvs_to_atlas`), dan Scene Budget & Performance Report (`crates/tessel-core/src/mesh/pipeline.rs`: `PreflightHeavyNode`, `SceneBudgetReport`, `preflight_check_scene_with_top_n` dengan `1 + extra_instances` LowPoly + Voxel triangles, unique draw calls/materials/textures, deduplicated RGBA8 memory bytes, & `top_heavy_nodes`); `tessel-io`: `crates/tessel-io/src/gltf/optimize.rs` (`apply_texture_atlas_merging`, `build_lod_scene`, `collect_instanced_lowpoly_nodes`, `format_palette_material_name`), `collect.rs` (`split_by_palette_slot`, `from_lowpoly_local`), `writer.rs` (`GlbExportOptions` diperluas dengan `generate_lods`, `merge_texture_atlas`, `atlas_options`, `preserve_instances`, `split_palette_materials`; `GlbExportMetadata`, `export_glb_with_metadata`; material per-slot `Palette_NNN_Name`; shared glTF mesh-index instancing untuk `SceneState::mesh_instances` dan node `Arc<LowPolyMesh>` bersama; embedded `MSFT_lod` + `extras.tessel_lods`), `lib.rs` (`LodExportEntry`, enriched `ExportReport`, `export_scene_to_dir_in_sandbox_with_glb_options` menulis file standalone `_lodN.glb` sibling, `compute_visible_3d_bounds` mencakup `mesh_instances`), & uji `d3b_glb_export_preserves_palette_material_names_shared_mesh_instancing_lods_and_atlas`; `tessel-ai`: tool MCP baru `scene_instance_node` (total 232 MCP tools / 227 Direct AI, mendukung `mode: "instance"|"linked_node"`, `space: "parent"|"local"`, single/batch `transforms`, `replace`/`clear`, undoable via Command Bus, guarded di `guards.rs`), perluasan `project_export` (`generate_lods`, `merge_texture_atlas`, `atlas_max_size`, `atlas_padding`, `preserve_instances`, `split_palette_materials`, `deduplicate_vertices`, `quantize_mesh`), perluasan `mesh_preflight` (`top_n`, `budget`), pembaruan `MCP_SERVER_INSTRUCTIONS`, & uji `phase_d3b_instancing_palette_names_lods_atlas_and_budget_preflight_roundtrip`. Seluruh verification gates Rust lulus (`cargo fmt --check` PASS, `cargo clippy --workspace --all-targets -- -D warnings` PASS [0 warnings], `cargo test --workspace` 637/637 passed [`tessel-core`: 221, `tessel-app`: 135, `tessel-ai`: 130 (126 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`), `tessel-io`: 75 (74 lib + 1 `parser_fuzz_smoke`), `tessel-render`: 76 (44 lib + 32/32 `gpu_smoke`)], `cargo tree -p tessel-core --depth 1` headless invariant PASS); `knl-view sources sync` gagal koneksi ke AnchorDB lokal (`127.0.0.1:7448`, `connect ECONNREFUSED`). Belum diaudit formal.
- potensi: Tambahkan kontrol GUI Export Dialog (`generate_lods`, `merge_texture_atlas`, `atlas_max_size`, `preserve_instances`, `split_palette_materials`) dan panel visual Scene Budget di `tessel-app`, opsi re-baking normal map ruang tangen untuk mesh LOD rendah, warning otomatis bila estimasi memori tekstur melewati target VRAM preset engine di `mesh_preflight`, serta sinkronisasi `knl-view sources sync` setelah AnchorDB kembali aktif.
