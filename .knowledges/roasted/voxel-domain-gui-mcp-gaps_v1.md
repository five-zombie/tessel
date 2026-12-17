# Roast: Voxel Domain — GUI, MCP & AI Parity Gaps (`v1`)

Audit fokus domain **Voxel** pada workspace Tessel (`tessel-core`, `tessel-app`, `tessel-ai`, `tessel-io`, `tessel-render`) per `2026-12-14`.

---

## Ringkasan Klasifikasi

| ID | Area | Ringkasan | Severity | Class |
| --- | --- | --- | --- | --- |
| `VX-01` | MCP / AI (`tessel-ai`) | Mismatch schema `method` vs translator `mode` pada `voxel(action="convert_to_lowpoly")` & hilangnya parameter `hollow` + remesh params di schema grouped `voxel` | `P1` | `BUG` |
| `VX-02` | MCP / AI (`tessel-ai`) | `voxel_import` membuang palette `.vox`, mengabaikan `Command::ImportVoxelVolume`, dan memotong volume di `50_000` voxel | `P1` | `BUG` |
| `VX-03` | Render (`tessel-render`) | Hover wireframe voxel di `overlay_pass.rs` digambar tanpa `node_world_matrix` (meleset jika node `VoxelVolume` ditransformasi) | `P1` | `BUG` |
| `VX-04` | GUI (`tessel-app`) | `BoxFill` di viewport hardcode `3x3x3` dan mengabaikan `voxel_symmetry`; `Place`/`Erase`/`Paint` click-only tanpa continuous drag stroke | `P2` | `DEBT` |
| `VX-05` | GUI (`tessel-app`) | `AppMode::Voxel` tidak punya Inspector section khusus (stat voxel/chunk/bounds), shortcut tool/mirror, atau kontrol parameter remesh lengkap | `P2` | `DEBT` |
| `VX-06` | GUI (`tessel-app`) | Bocoran UI non-voxel di `AppMode::Voxel`: rig playback/timeline & tombol quick-key animasi muncul saat ada `character_rig`; opsi remesh Low-Poly ada di toolbar Voxel | `P2` | `DEBT` |
| `VX-07` | MCP / AI (`tessel-ai`) | Cakupan tool `voxel` terbatas (7 action): tidak ada `read_voxels`/`sample_slice`, `fill_cylinder`/`draw_line`, `flood_fill`/`replace_color`, `hollow`/`crop`/`mirror`/`rotate_90`, boolean voxel, maupun `export` `.vox` langsung | `P2` | `CEILING` |
| `VX-08` | Core / IO (`tessel-core`, `tessel-io`) | Batas senyap `greedy_mesh_volume` (`> 513` span return kosong), batas `.vox` (`> 256`), dan `ConvertPixelToVoxel` GUI hardcoded `depth: 3` | `P3` | `CEILING` |

---

## Detail Temuan

### 1. `VX-01` — Mismatch Schema Grouped `voxel` vs Translator (`method` vs `mode`)
- **Severity**: `P1`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-ai/src/tools/grouped.rs:300-321`
  - `crates/tessel-ai/src/translator/dispatch.rs:1714-1726`
  - `crates/tessel-ai/src/translator/voxel.rs:283-379`
- **Temuan**:
  1. Skema publik `voxel` di `grouped.rs` mendefinisikan properti `"method"` untuk `convert_to_lowpoly`, sedangkan `resolve_grouped_tool_call` meneruskan argumen apa adanya dan `translator/voxel.rs` hanya membaca `args.get("mode")`. Pemanggil MCP/Direct AI yang mengikuti skema resmi (`method: "dual_contouring"`) akan diam-diam jatuh ke `VoxelRemeshMode::Greedy`.
  2. Skema grouped `voxel` tidak mencantumkan `hollow` (untuk `fill_box`) maupun parameter lanjutan `convert_to_lowpoly` (`smooth_strength`, `preserve_volume`, `smooth_shading`, `auto_smooth_angle_deg`, `max_triangles`, `sharp_features`, `qef_threshold`), meskipun legacy schema di `tools/voxel.rs` dan `translator/voxel.rs` mendukungnya.
  3. `center` pada skema grouped `voxel` bertipe `number`, padahal `voxel_fill_ellipsoid` memakai `parse_ivec3` (wajib integer).

### 2. `VX-02` — `voxel_import` Membuang Palette `.vox` & Truncate di 50.000 Voxel
- **Severity**: `P1`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-ai/src/translator/voxel.rs:65-127`
  - `crates/tessel-core/src/command/bus/voxel_cmd.rs:38-51`
- **Temuan**:
  `voxel_import` memanggil `tessel_io::import_vox_bytes(&bytes)` tetapi mengabaikan `Palette` hasil import (`let (vol, _) = ...`), lalu menyalin voxel lewat `Command::SetVoxels` dengan `.take(MAX_BATCH_VOXELS)` (50.000) alih-alih memakai `Command::ImportVoxelVolume`. Akibatnya warna model `.vox` tidak akurat dan volume besar terpotong diam-diam.

### 3. `VX-03` — Hover Wireframe Voxel Tidak Mengikuti Transform Node
- **Severity**: `P1`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-app/src/ui/viewport.rs:6440-6460`
  - `crates/tessel-render/src/overlay_pass.rs:219-225`
- **Temuan**:
  Raycast voxel sudah mengonversi ray ke ruang lokal node (`world_ray_to_local`), namun `overlay_pass.rs` menggambar kotak hover `AppMode::Voxel` langsung di `c * unit_scale` tanpa `node_world_matrix`. Jika node `VoxelVolume` digeser, diputar, atau di-scale, overlay hover muncul di posisi yang salah.

### 4. `VX-04` — Keterbatasan Interaksi Sculpting Voxel di Viewport GUI
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/ui/viewport.rs:7116-7280`
- **Temuan**:
  - `Place`, `Erase`, dan `Paint` hanya memproses `response.clicked_by(PointerButton::Primary)` tanpa continuous drag stroke.
  - `BoxFill` di-hardcode menjadi ukuran tetap `3×3×3` (`min = base - (1,0,1)`, `max = base + (1,2,1)`), tanpa drag-to-box, tanpa input dimensi atau opsi `hollow`, dan tidak menerapkan `scene.voxel_symmetry` (`expand_symmetry_3d`).
  - Tidak ada preview ghost volume untuk `BoxFill` / `EllipsoidFill` sebelum klik dilepas.

### 5. `VX-05` — Kekosongan Inspector, Shortcut, dan Paritas Remesh Voxel di GUI
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector.rs:476-582, 4490-4523`
  - `crates/tessel-app/src/ui/toolbar.rs:306-365`
  - `crates/tessel-app/src/input.rs:282-347`
  - `crates/tessel-app/src/ui/shortcuts_dialog.rs:140-142`
- **Temuan**:
  - `AppMode::Voxel` tidak memiliki section Inspector khusus (mis. `voxel_count`, `chunk_count`, bounds min/max dalam voxel, atau ringkasan palette yang dipakai). *Scene Budget* hanya menampilkan metrik segitiga/vertex/draw call.
  - Tidak ada shortcut keyboard untuk `VoxelTool` maupun toggle mirror `X/Y/Z` (tidak seperti `Pixel` yang punya `B/E/G/I`, `X/Y` dan `LowPoly` yang punya `Tab`, `1/2/3`, `W/E/R`, `O`, `M`).
  - Kontrol remesh di `toolbar.rs` belum mengekspos `sharp_features` (QEF Dual Contouring), `qef_threshold`, `smooth_shading`, dan `auto_smooth_angle_deg`.
  - Operasi volume umum (flood fill 3D, extrude region, select/move/copy-paste region, mirror/rotate volume, hollow/shell) belum tersedia di GUI.

### 6. `VX-06` — Bocoran UI Non-Voxel di `AppMode::Voxel`
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/input.rs:329-346`
  - `crates/tessel-app/src/ui/timeline.rs:218-226`
  - `crates/tessel-app/src/ui/inspector.rs:3592-3596`
  - `crates/tessel-app/src/ui/toolbar.rs:306-365`
- **Temuan**:
  - `input.rs` dan `timeline.rs` menyamakan `AppMode::Voxel | AppMode::LowPoly` untuk kontrol playback & timeline `character_rig`; `inspector.rs` juga menampilkan `show_node_transform_quick_key` di `AppMode::Voxel`.
  - Left toolbar `AppMode::Voxel` menempatkan pengaturan konversi `LowPolyMesh` (`Grd`/`DC`/`Lap`, `Sm`, `Vol`) di area tool sculpting voxel.

### 7. `VX-07` — Cakupan Tool MCP & Direct AI Domain `voxel` Terbatas
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-ai/src/tools/voxel.rs`
  - `crates/tessel-ai/src/tools/grouped.rs:300-321`
  - `crates/tessel-ai/src/translator/voxel.rs`
- **Temuan**:
  Tool `voxel` hanya menyediakan 7 action (`create_volume`, `set_voxels`, `inspect`, `import`, `fill_box`, `fill_ellipsoid`, `convert_to_lowpoly`). Kekurangan utama untuk workflow AI:
  - Tidak ada `read_voxels` / `sample_slice` agar AI bisa membaca isi voxel pada region tertentu (saat ini `inspect` hanya mengembalikan count dan bounds).
  - Tidak ada primitif prosedural 3D (`fill_cylinder`, `fill_cone`, `draw_line` 3D).
  - Tidak ada operasi volume langsung (`flood_fill`, `replace_color`, `hollow`/`shell`, `crop`, `mirror_volume`, `rotate_90`, voxel boolean `union`/`subtract`/`intersect`).
  - Tidak ada `export` `.vox` langsung di domain `voxel` (hanya lewat `project(action="export", format="vox")` tanpa parameter `node_id` di skema `project`).

### 8. `VX-08` — Batas Dimensi Senyap & Hardcoded Pixel-to-Voxel Depth
- **Severity**: `P3`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-core/src/voxel/mesher.rs:44-55`
  - `crates/tessel-io/src/vox.rs:13-18`
  - `crates/tessel-app/src/ui/toolbar.rs:1113-1116`
- **Temuan**:
  - `greedy_mesh_volume` mengembalikan mesh kosong tanpa error jika bounding box span `> 513` voxel; `export_vox_bytes` menolak span `> 256` (batas format `.vox` v150), namun GUI tidak memberi peringatan dini saat volume melewati batas tersebut.
  - `ConvertPixelToVoxel` di GUI mengunci `depth: 3` secara hardcoded (padahal core mendukung `1..=32`).
