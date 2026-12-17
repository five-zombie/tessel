# Raw Workspace Audit v2 (2026-12-17)

Audit read-only langsung terhadap kode sumber mentah di seluruh 5 crate (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-ai`, `tessel-app` — ~224.362 LOC Rust) tanpa membaca `audit.md` maupun menggunakan `knl-view`. Fokus utama: **hardcode**, **duplikasi fungsi/konstanta bermakna sama**, **keamanan/reliabilitas**, dan **paritas kontrak**.

---

## Baseline Positif Terverifikasi

- **0** non-test `unwrap()` / `expect()` / `panic!()` / `todo!()` / `unimplemented!()` di kode produksi.
- **0** blok `unsafe` di seluruh workspace.
- **0** mutasi langsung `self.scene.*` di `tessel-app` yang mem-bypass `Command` bus.

---

## Ringkasan Klasifikasi

| ID | Area | Ringkasan | Severity | Class |
| :--- | :--- | :--- | :---: | :--- |
| `RA-01` | `tessel-io` | Unbounded `Vec::with_capacity(acc.count())` pada parser GLB sebelum cek batas buffer (OOM crash via `.glb` 1 KB) | `P1` | `VULN` |
| `RA-02` | `tessel-ai` | Confirmation gate Direct AI (`is_destructive_or_file_write_tool`) melewatkan 4 tool I/O file (`voxel_export`, `project_import_module`, `project_convert_legacy`, `character_retarget_mixamo` ber-`filename`) | `P1` | `VULN` |
| `RA-03` | `tessel-ai`, `tessel-app` | Divergensi hardcode batas koordinat Voxel antara GUI (`±512`) vs MCP (`±256`) | `P2` | `BUG` |
| `RA-04` | `tessel-ai`, `tessel-app` | Hardcode limit `mesh_preflight` & `inspector_s4` (`10_000` / `500_000` / `50_000`) mengabaikan `GroupTypeFile` aktif & `ABSOLUTE_POLYGUARD_MAX_TRIANGLES` (`250_000`) | `P2` | `BUG` |
| `RA-05` | `tessel-core` | 5 implementasi paralel procedural noise 2D/3D (`value_noise_2d`, `fbm_2d`, `simplex_noise_3d`, dll.) di luar `math/procedural.rs` | `P2` | `DEBT` |
| `RA-06` | `tessel-core`, `tessel-render`, `tessel-app` | 5 implementasi paralel BVH (`MAX_LEAF_TRIS` divergen `4` vs `8`), **5x** `aabbs_overlap`, **5x** `transform_aabb*`, **5x** `ray_aabb*` | `P2` | `DEBT` |
| `RA-07` | `tessel-core`, `tessel-io` | Konstanta batas rig/animasi (`MAX_RIG_BONES`, `MAX_RIG_CLIPS`, `MAX_KEYFRAMES_PER_CHANNEL`, dll.) & `CHUNK_SIZE = 16` diduplikasi 2–4x lintas file/crate | `P2` | `DEBT` |
| `RA-08` | `tessel-core`, `tessel-render`, `tessel-ai`, `tessel-app` | Duplikasi fungsi geometri (`count_boundary_edges` 4x, `face_centroid_and_normal` 3x), quaternion (`safe_quat_normalize` 3x), `sRGB <-> Linear` (4 file), `default_true` (12x), `default_one` (4x), & konstanta ganda di `scene.rs` | `P2` | `DEBT` |
| `RA-09` | `tessel-app` | Silent error swallowing (`let _ = studio.settings.save(...)`) di `app.rs` & penulisan token MCP non-atomik (`fs::write`) pada non-Unix di `settings.rs` | `P2` | `BUG` |
| `RA-10` | `tessel-ai` | `character_sample_pose` (read-only) belum masuk `is_allowed_in_view_renderer` di `guards.rs` | `P2` | `BUG` |
| `RA-11` | `tessel-ai` | Stale hardcoded count `16` (seharusnya `17`) di doc comment `grouped.rs` & `dispatch.rs` | `P3` | `DEBT` |
| `RA-12` | All Crates | God-files ekstrem (5k–12.6k LOC), `94x #[allow(clippy::too_many_arguments)]`, dan `2x #[allow(dead_code)]` | `P3` | `DEBT` |

---

## Detail Temuan

### 1. `RA-01` — Unbounded `Vec::with_capacity(count)` pada Parser GLB
- **Severity:** `P1`
- **Class:** `VULN`
- **Lokasi:** `crates/tessel-io/src/mesh_io.rs:467-479`
- **Temuan:** `let count = acc.count(); let mut out = Vec::with_capacity(count);` mengalokasikan memori langsung berdasarkan `acc.count()` dari header JSON `.glb` sebelum memvalidasi apakah `base_offset + count * stride <= buf.len()`. File `.glb` malformed berukuran kecil dengan `count` besar dapat memicu OOM abort sebelum iterasi loop pertama.

### 2. `RA-02` — Confirmation Gate Direct AI Melewatkan 4 Tool File I/O
- **Severity:** `P1`
- **Class:** `VULN`
- **Lokasi:** `crates/tessel-ai/src/direct/mod.rs:104-146`
- **Temuan:** `is_destructive_or_file_write_tool` dan `tool_call_is_conditionally_gated` tidak mencakup:
  - `voxel_export` (menulis `.vox` ke disk)
  - `project_import_module` (membaca `.tessel`/`.glb`/`.obj` dari disk & memutasi scene)
  - `project_convert_legacy` (menulis `.tessel` hasil konversi + `.bak` ke disk)
  - `character_retarget_mixamo` saat parameter `filename` diisi (membaca `.glb`/`.tesselrig.json` dari disk).

### 3. `RA-03` — Divergensi Hardcode Batas Koordinat Voxel GUI vs MCP
- **Severity:** `P2`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-ai/src/translator/helpers.rs:9` (`MAX_COORD_ABS: i32 = 256`)
  - `crates/tessel-app/src/ui/viewport.rs:7495` (`MAX_VOXEL_SCULPT_COORD_ABS: i32 = 512`)
- **Temuan:** GUI mengizinkan sculpting voxel hingga `±512`, sedangkan MCP menolak koordinat di luar `±256` karena tidak berbagi konstanta tunggal di `tessel-core`.

### 4. `RA-04` — Hardcode Limit `mesh_preflight` & `inspector_s4` Mengabaikan Tier Aktif
- **Severity:** `P2`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-ai/src/translator/mesh.rs:5150-5155` (default `10_000`, upper bound `500_000` vs `ABSOLUTE_POLYGUARD_MAX_TRIANGLES = 250_000` di `crates/tessel-core/src/mesh/polyguard.rs:18`)
  - `crates/tessel-app/src/ui/inspector_s4.rs:601` (`preflight_max_tris: 10_000`)
  - `crates/tessel-app/src/ui/inspector.rs:5026` (fallback `50_000` saat `tier_cap == 0`)
- **Temuan:** Default dan batas atas preflight masih memakai angka hardcoded yang tidak sinkron dengan `GroupTypeFile::max_triangles_per_mesh()` dan ceiling `250_000`.

### 5. `RA-05` — 5 Implementasi Paralel Procedural Noise 2D/3D
- **Severity:** `P2`
- **Class:** `DEBT`
- **Lokasi:**
  - `value_noise_2d` & `fbm_2d` (**3x**): `crates/tessel-core/src/mesh/smart_material.rs:498-515`, `crates/tessel-core/src/mesh/ops/billboard.rs:333-349`, `crates/tessel-core/src/math/procedural.rs:337-649`
  - `terrain_value_noise_2d` & `terrain_fbm_2d`: `crates/tessel-core/src/mesh/ops/primitives.rs:200-227`
  - `simplex_noise_3d` (**2x** + `F3`/`G3` duplikat): `crates/tessel-core/src/mesh/ops/displace.rs:188-190` vs `crates/tessel-core/src/math/procedural.rs:462-467`
- **Temuan:** Modul lama belum dikonsolidasi ke `tessel_core::math::procedural`.

### 6. `RA-06` — 5 Implementasi Paralel BVH & Duplikasi Helper AABB/Raycast
- **Severity:** `P2`
- **Class:** `DEBT`
- **Lokasi:**
  - **5x BVH `update_bounds`/`subdivide`** (`MAX_LEAF_TRIS` divergen `4` vs `8`): `crates/tessel-core/src/mesh/bvh.rs:6`, `crates/tessel-core/src/mesh/bake.rs:128`, `crates/tessel-core/src/mesh/bake_gi.rs:230`, `crates/tessel-core/src/mesh/ops/bridge.rs:1082`, `crates/tessel-core/src/mesh/ops/csg.rs:200`
  - **5x `aabbs_overlap`/`aabb_overlaps`**: `crates/tessel-render/src/mesh_pass.rs:128`, `crates/tessel-core/src/mesh/bvh.rs:379`, `crates/tessel-core/src/scene/bvh.rs:753`, `crates/tessel-core/src/scene/character_physics.rs:1475`, `crates/tessel-core/src/mesh/paint.rs:424`
  - **5x `transform_aabb*`**: `crates/tessel-core/src/scene/bvh.rs:762`, `crates/tessel-core/src/scene/spatial.rs:917`, `crates/tessel-core/src/scene/state.rs:2494`, `crates/tessel-render/src/arena.rs:955`, `crates/tessel-app/src/ui/viewport.rs:8550`
  - **5x `ray_aabb*`**: `crates/tessel-core/src/mesh/bake.rs:912`, `crates/tessel-core/src/mesh/paint.rs:473`, `crates/tessel-core/src/scene/character_physics.rs:1419`, `crates/tessel-core/src/scene/spatial.rs:972`, `crates/tessel-app/src/ui/viewport.rs:2743`

### 7. `RA-07` — Duplikasi Konstanta Batas Rig/Animasi & `CHUNK_SIZE`
- **Severity:** `P2`
- **Class:** `DEBT`
- **Lokasi:**
  - `MAX_RIG_BONES (1024)` & `MAX_RIG_CLIPS (256)` (**4x**): `crates/tessel-core/src/command/bus/character_cmd.rs:76-85`, `crates/tessel-core/src/character/cloth.rs:156`, `crates/tessel-core/src/character/rig.rs:639`, `crates/tessel-io/src/rig_io.rs:17-19`
  - `MAX_KEYFRAMES_PER_CHANNEL (16_384)`, `MAX_EVENTS_PER_CLIP (1024)`, `MAX_EVENT_PAYLOAD_LEN (1024)`, `MAX_TRACKS_PER_CLIP (512)`, `MAX_CONSTRAINTS/SOCKETS/BONE_GROUPS (256)` (**2–3x**): `character_cmd.rs`, `scene_cmd.rs:2244-2245`, `rig.rs`, `rig_io.rs`
  - `CHUNK_SIZE = 16`: `crates/tessel-core/src/voxel/chunk.rs:5` vs `crates/tessel-io/src/bundle/converter.rs:19`

### 8. `RA-08` — Duplikasi Fungsi Geometri, Quaternion, sRGB, & Serde Defaults
- **Severity:** `P2`
- **Class:** `DEBT`
- **Lokasi:**
  - `count_boundary_edges` / `count_mesh_boundary_edges` (**4x**): `crates/tessel-ai/src/translator/mesh_m2.rs:37`, `crates/tessel-ai/src/translator/mesh_d2.rs:87`, `crates/tessel-core/src/mesh/ops/bridge.rs:176`, `crates/tessel-core/src/mesh/ops/csg.rs:1526`
  - `face_centroid_and_normal` (**3x**): `crates/tessel-core/src/mesh/ops/bridge.rs:310`, `crates/tessel-core/src/mesh/ops/spatial_select.rs:70`, `crates/tessel-core/src/mesh/ops/symmetry.rs:95`
  - `safe_quat_normalize` (**3x**): `crates/tessel-app/src/ui/rotate_gizmo.rs:92`, `crates/tessel-core/src/math/transform.rs:11`, `crates/tessel-core/src/character/constraints.rs:145`
  - `sRGB <-> Linear` (**4 file**): `crates/tessel-core/src/mesh/bake_gi.rs:540-568`, `crates/tessel-render/src/vertex.rs:40-50`, `crates/tessel-render/src/mipmap.rs:20-37`, `crates/tessel-render/src/viewport.rs:48`
  - `default_true` (**12x**) & `default_one`/`default_one_f32` (**4x**) di `tessel-core` & `tessel-app`
  - Konstanta ganda dalam satu file (`MAX_ZFIGHT_NODES`, `COPLANAR_EPS`, `OVERLAP_EPS`, `MAX_WARNINGS`): `crates/tessel-ai/src/translator/scene.rs:3226-3230` & `3322-3326`

### 9. `RA-09` — Silent Error Swallowing & Non-Atomic Token Write
- **Severity:** `P2`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-app/src/app.rs:2774, 2889, 2923` (`let _ = studio.settings.save(&studio.paths);` tanpa log/toast)
  - `crates/tessel-app/src/settings.rs:844` (non-Unix `fs::write(&token_path, token)` non-atomik)

### 10. `RA-10` — `character_sample_pose` Belum Masuk Whitelist `ViewRenderer`
- **Severity:** `P2`
- **Class:** `BUG`
- **Lokasi:** `crates/tessel-ai/src/translator/guards.rs:14-93`
- **Temuan:** `character_sample_pose` (read-only) tidak tercantum di `is_allowed_in_view_renderer`, sehingga diblokir saat mode View Renderer aktif.

### 11. `RA-11` — Stale Hardcoded Count `16` pada Doc Comment `tessel-ai`
- **Severity:** `P3`
- **Class:** `DEBT`
- **Lokasi:** `crates/tessel-ai/src/tools/grouped.rs:6, 70`, `crates/tessel-ai/src/translator/dispatch.rs:1803`
- **Temuan:** Masih tertulis `16` padahal jumlah grouped domain tool aktual adalah `17` (setelah penambahan `scene_anim`).

### 12. `RA-12` — God-Files, `94x too_many_arguments`, & `2x dead_code`
- **Severity:** `P3`
- **Class:** `DEBT`
- **Lokasi:**
  - God-files: `crates/tessel-app/src/ui/viewport.rs` (12.679 LOC), `crates/tessel-app/src/ui/inspector.rs` (10.720 LOC), `crates/tessel-app/src/app.rs` (7.031 LOC), `crates/tessel-render/src/viewport.rs` (5.706 LOC), `crates/tessel-ai/src/translator/mesh.rs` (5.241 LOC)
  - `94x #[allow(clippy::too_many_arguments)]`
  - `2x #[allow(dead_code)]`: `crates/tessel-core/src/voxel/volume.rs:94`, `crates/tessel-io/src/gltf/optimize.rs:409`
