# Full Workspace Audit v5 — Calibrated (2026-12-02)

**Metodologi**:
- **Step 0**: Quality gates + audit potensi duplikasi lintas seluruh crate & shader (`assets/shaders/`).
- **Audit 1 (`audit.md` + `knl-view`)**: Audit berbasis [audit.md](../../audit.md) menggunakan `knl-view sources sync` & `knl-view sources trace` serta skill pemilik (`api-contracts-and-integrations`, `application-security-and-isolation`, `architecture-and-config-hygiene`, `business-logic-and-input-validation`, `performance-and-resource-efficiency`, `resilience-and-error-handling`).
- **Audit 2 (Raw)**: Audit independen oleh subagent **tanpa `audit.md`** dan **tanpa `knl-view`** pada seluruh workspace (`tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`, `tessel-app`, `assets/shaders/`).
- **Step 3**: Kalibrasi hasil Audit 1, Audit 2, dan Step 0.

---

## 1. Scope & Quality Gates

- **Inspected**: Seluruh 5 crate (`tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`, `tessel-app`) dan `assets/shaders/`, termasuk 29 file termodifikasi dan 3 file baru (`assets/shaders/background.wgsl`, `crates/tessel-io/src/prefab.rs`, `crates/tessel-render/src/background_pass.rs`).
- **Out of scope**: `blender`, `browser-app-delivery`, `browser-game`, `game-3d-visuals`, `web3d` (`OUT_OF_SCOPE` — Tessel adalah aplikasi desktop Pure Rust `wgpu`/`egui`).

### Validation Performed (Quality Gates)
| Check | Result |
|---|---|
| `cargo fmt --check` | Exit `0` (clean) |
| `cargo clippy --workspace --all-targets -- -D warnings` | Exit `0` (0 warnings/errors) |
| `cargo test --workspace` | Exit `0` — **414 passed, 0 failed, 0 ignored** (`tessel-core` 130, `tessel-io` 53, `tessel-ai` 102, `tessel-render` 27, `tessel-app` 102) |
| `cargo tree -p tessel-core` | Exit `0` — hanya `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` (headless purity terjaga) |
| Production panic/unsafe scan | **0** `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, `unimplemented!()`, `unsafe` di luar `#[cfg(test)]` |

---

## 2. Step 0 — Potensi Duplikasi

1. **WGSL Shaders (`assets/shaders/`)** — `Severity: P2 | Class: DEBT`
   - `CameraUniform`, `MaterialUniform`, `ShadowMapUniform`, dan binding `@group(0)`/`@group(1)` diduplikasi antara `mesh_3d.wgsl` dan `glass_3d.wgsl` (serta sebagian di `outline_hull.wgsl`, `ground_shadow.wgsl`).
   - **Divergensi nyata**: `sample_shadow_pcf` di `assets/shaders/mesh_3d.wgsl:120-170` memakai 16-tap rotated Poisson PCF dengan `shadow_softness` (`shadow_map.sky_zenith.w`), sedangkan `assets/shaders/glass_3d.wgsl:114-135` masih memakai loop 3x3 PCF hardcoded yang mengabaikan `shadow_softness`.
2. **`crates/tessel-render`** — `Severity: P3 | Class: DEBT`
   - `srgb_rgb_to_wgpu_clear_color` (`viewport.rs:26-45`) menduplikasi `srgb_to_linear_f32` (`vertex.rs:4-25`; juga ada di `crates/tessel-io/src/gltf/collect.rs:54-61`).
   - `vertex_layout` (`mesh_pass.rs:521-566`) dan `shadow_vertex_layout` (`mesh_pass.rs:618-663`) identik untuk `StudioVertex3D`.
   - `viewport.rs:1425-1484` vs `1515-1561` menduplikasi perakitan `StudioVertex3D` untuk custom vs palette mesh.
   - `finite_or` (`mesh_pass.rs:35-41`) diulang inline di `background_pass.rs:187-191`, `shadow_pass.rs:47-51`, `post_process_pass.rs:367-384, 459-463`.
3. **`crates/tessel-core`** — `Severity: P3 | Class: DEBT`
   - Literal 20-field `LowPolyMesh { ... }` diulang 8 kali di `crates/tessel-core/src/mesh/ops/primitives.rs`.
   - Chaikin smoothing & parallel-transport framing diduplikasi antara `create_curve_tube_with_radii` dan `create_sweep_mesh` (`primitives.rs:659-702` vs `781-840`).
   - Cleanup 8 map node + `rollback_node_id` diduplikasi antara `UndoDelta::RemoveNode` dan `UndoDelta::RemovePrefabSubtree` (`revert.rs:26-44` vs `739-749`).
   - Validasi parent cycle/depth (`MAX_NODE_HIERARCHY_DEPTH`) dan finiteness transform diulang di `scene_cmd.rs`, `edit.rs`, `prefab.rs`, `project.rs`.
   - Traversal palette terpakai diduplikasi antara `Command::PruneUnusedPalette` (`scene_cmd.rs:650-670`) dan `extract_prefab_from_scene` (`prefab.rs:72-93`).
4. **`crates/tessel-io` & `crates/tessel-app`** — `Severity: P2 | Class: DEBT`
   - Pola atomic temp-file write diulang 4x (`prefab.rs:179-203`, `project.rs:280-324`, `tessel-io/src/lib.rs:625-666`, `tessel-app/src/app.rs:296-325`), dan versi `prefab.rs` tidak memanggil `sync_all()`.
5. **`crates/tessel-ai`** — `Severity: P3 | Class: DEBT`
   - `crates/tessel-ai/src/translator/scene.rs:1953-1970` menduplikasi `tessel_core::is_node_effectively_visible` (`crates/tessel-core/src/scene/spatial.rs:70-87`).
   - Helper parsing JSON lokal (`read_opt_bool` di `scene.rs`, `parse_opt_vec3` di `project.rs`, `parse_opt_f32` di `mesh.rs`) menduplikasi `crates/tessel-ai/src/translator/helpers.rs`.
   - Pola single-or-`Command::Transaction` diulang di `inspector_s4.rs`, `translator/scene.rs`, `translator/mesh.rs`.

---

## 3. Audit 1 Findings (`audit.md` + `knl-view`)

### `api-contracts-and-integrations` / `business-logic-and-input-validation`
1. **`CONTRADICTED_IN_SCOPE` — `project_prefab_save` mengabaikan parameter `node_name` (`Severity: P1 | Class: BUG`)**
   - `crates/tessel-ai/src/tools/project.rs:405-415` mendefinisikan `"node_name"` pada `inputSchema` untuk memilih root node prefab, namun `crates/tessel-ai/src/translator/project.rs:295-303` hanya membaca `node_id` atau `scene.selected_node`. Jika caller mengirim `node_name` tanpa `node_id`, eksekusi gagal (jika tidak ada seleksi) atau diam-diam menyimpan node yang sedang terseleksi.
2. **`CONTRADICTED_IN_SCOPE` — `scene_set_node_tint` mengabaikan parameter `node_name` (`Severity: P1 | Class: BUG`)**
   - `crates/tessel-ai/src/tools/scene.rs:88-100` mendefinisikan `"node_name"` pada `inputSchema`, namun `crates/tessel-ai/src/translator/scene.rs:258-266` hanya membaca `node_id` atau `scene.selected_node`.
3. **`PARTIAL` — `glass_3d.wgsl` tertinggal dari `mesh_3d.wgsl` pada `shadow_softness` (`Severity: P2 | Class: BUG`)**
   - `assets/shaders/glass_3d.wgsl:114-135` masih menggunakan 3x3 PCF hardcoded dan mengabaikan `shadow_map.sky_zenith.w`.

### `application-security-and-isolation` / `resilience-and-error-handling`
4. **`PARTIAL` — `save_prefab_atomic` tidak melakukan `sync_all()` maupun re-verifikasi canonical parent pasca-`create_dir_all` (`Severity: P2 | Class: VULN`)**
   - `crates/tessel-io/src/prefab.rs:179-203` hanya memakai `fs::write` + `fs::rename` tanpa `sync_all()` dan tanpa cek ulang symlink setelah `create_dir_all` (berbeda dari `write_export_bytes_atomic` di `crates/tessel-io/src/lib.rs:625-660`).

---

## 4. Audit 2 Findings (Audit Raw tanpa `audit.md` & `knl-view`)

1. **`P1 | PERF/BUG` — Live MCP GPU renders memblokir GUI event loop (`about_to_wait`)**: `crates/tessel-app/src/app.rs:1667, 1741-1803, 3533-3539` menjalankan `render_screenshot_*`, `render_bookmarks_*`, dan `render_turntable_gif_*` secara sinkron di thread UI winit.
2. **`P1 | PERF` — Autosave sinkron (`ZIP + Deflate + fsync`) di dalam `GpuState::render`**: `crates/tessel-app/src/app.rs:3130` -> `crates/tessel-app/src/project_files.rs:127-154` menjalankan serialisasi penuh + kompresi + `sync_all()` di thread render.
3. **`P2 | VULN/BUG` — `fs::write` non-atomik melewati hardening `write_export_bytes_atomic`**: `pixel_export_sprite_sheet` (`translator/pixel.rs:833-837`), `mesh_bake_maps` (`translator/mesh.rs:1861, 1903-1906`), `export_vat_bundle` (`tessel-io/src/vat.rs:45-69`), dan `inspector_s4` (`inspector_s4.rs:125, 283-287`) memakai `create_dir_all` + `fs::write` langsung tanpa re-canonicalize pasca-`create_dir_all`.
4. **`P2 | VULN/BUG` — Direct AI confirmation gate & `is_disk_write_tool` tidak lengkap**: `crates/tessel-ai/src/direct/mod.rs:104-120` melewatkan `project_prefab_save`, `project_restore`, `project_prefab_load`, `voxel_import`, `mesh_import`; `helpers::is_disk_write_tool` (`helpers.rs:201-213`) melewatkan `project_prefab_save`.
5. **`P2 | DEBT/BUG` — Character timeline playback/scrubbing memutasi pose di luar Command Bus**: `crates/tessel-app/src/input.rs:6-32` dan `crates/tessel-app/src/ui/timeline.rs:199-213, 396-401, 1551-1558` mengubah `rig.playback_time`/`bone.pose_local` dan `scene.mark_modified()` langsung tanpa `Command`.
6. **`P2 | PERF` — Export dialog standar berjalan sinkron di frame UI**: `crates/tessel-app/src/ui/export_dialog.rs:384-402`.
7. **`P2 | BUG` — `inspector_s4` bake export meng-hardcode `default_export_dir()`**: `crates/tessel-app/src/ui/inspector_s4.rs:98, 125` mengabaikan konfigurasi direktori export aktif pengguna.
8. **`P2 | DEBT/CEILING` — Non-uniform control flow sebelum `textureSampleCompare` di WGSL**: `assets/shaders/mesh_3d.wgsl:120-169` dan `glass_3d.wgsl:114-135` melakukan early return `ndl <= 0.0` sebelum `textureSampleCompare`.
9. **`P3 | BUG` — `AddPixelLayer` mengecek `canvas.frames.len() >= 128` alih-alih jumlah layer saja**: `crates/tessel-core/src/command/bus/pixel_cmd.rs:192-203` memblokir penambahan layer pada frame yang sudah ada jika `frames.len() == 128`.
10. **`P3 | BUG/DEBT` — Minor gaps**: `ClearScene` (`scene_cmd.rs:335-348`) & `ApplyBipedRig`/`ApplyHumanoidRig` (`character_cmd.rs:101-116`) soal `selected_bone`; `app.rs:2930-2960, 3028-3036` silent drop saat file-dialog slot sibuk; empty GLB `buffers[0].byteLength: 0` (`gltf/writer.rs:2332, 2351-2363`); `voxel_import` (`translator/voxel.rs:62-69`) tanpa `meta.is_file()`; `mcp_token` (`settings.rs:319-358`) tanpa proteksi `O_NOFOLLOW`.

---

## 5. Step 3 — Kalibrasi Kedua Audit

| Dimensi | Audit 1 (`audit.md` + `knl-view`) | Audit 2 (Raw) | Hasil Kalibrasi |
|---|---|---|---|
| **Overlap (Terkonfirmasi keduanya)** | `save_prefab_atomic` & atomic write; `glass_3d.wgsl` shadow PCF divergence | Non-atomic `fs::write` & `save_prefab_atomic` TOCTOU; WGSL shadow sampling | **Dikonfirmasi** — satukan seluruh disk export/save melalui `write_export_bytes_atomic` dan samakan `sample_shadow_pcf` di `glass_3d.wgsl` + `mesh_3d.wgsl`. |
| **Unik dari Audit 1** | Kontrak MCP `node_name` diabaikan pada `project_prefab_save` & `scene_set_node_tint`; peta duplikasi 5 crate | Tidak tertangkap | **Nilai tambah `audit.md`**: rule *spec-to-handler parity* langsung menangkap bug kontrak MCP pada fitur baru. |
| **Unik dari Audit 2** | Tidak tersorot | `P1` UI-thread blocking (`poll_live_mcp` GPU render & `tick_autosave` di `GpuState::render`), `AddPixelLayer` `frames.len() >= 128`, `Direct AI` confirmation omissions, `inspector_s4` `default_export_dir()`, timeline Command bypass | **Nilai tambah Audit Raw**: membaca alur runtime `app.rs`/`ui/` secara bebas menangkap bottleneck event-loop & edge-case lama yang berada di luar diff aktif. |

### Prioritas Tindak Lanjut (Calibrated)
1. **P1 (Segera)**:
   - Perbaiki parity `node_name` pada `project_prefab_save` (`translator/project.rs`) dan `scene_set_node_tint` (`translator/scene.rs`).
   - Pindahkan `tick_autosave` ZIP/fsync dan live MCP multi-frame GPU render agar tidak memblokir frame/event-loop UI di `app.rs`.
2. **P2 (Menengah)**:
   - Lengkapi `is_destructive_or_file_write_tool` (`direct/mod.rs`) dan `is_disk_write_tool` (`helpers.rs`) untuk `project_prefab_save`, `project_restore`, `project_prefab_load`, `voxel_import`, `mesh_import`.
   - Konsolidasikan seluruh penulisan file export/prefab lewat `write_export_bytes_atomic` (dengan `sync_all()` + post-`create_dir_all` canonical check).
   - Sinkronkan `sample_shadow_pcf` di `glass_3d.wgsl` dengan `mesh_3d.wgsl` (16-tap Poisson + `shadow_softness`) serta perbaiki `textureSampleCompare` uniformity.
   - Perbaiki `inspector_s4` agar memakai active export dir, dan pindahkan export dialog standar ke background job.
3. **P3 (Hygiene / Backlog)**:
   - Hapus guard `canvas.frames.len() >= 128` pada `AddPixelLayer` (`pixel_cmd.rs:192`).
   - Bersihkan duplikasi helper (`is_node_effectively_visible`, `parse_opt_*`, `srgb_to_linear`, `StudioVertex3D` layout, `LowPolyMesh` builder).
