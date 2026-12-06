# Audit MCP Tessel v2 — Karakter Low-Poly, Animasi & Duel 2 Karakter

Severity: P1
Class: CEILING

Tanggal: 2026-11-24.
Metode: stress-test langsung lewat Live HTTP MCP (`http://127.0.0.1:38421/mcp`, `tessel-mcp v0.1.0`, 90 → 94 tools) dalam 5 iterasi build. Semua mutasi lewat MCP, tanpa edit file langsung. Target akhir: dua soldier battle-royale orisinal yang saling tembak dan menghindar dalam satu scene, ber-rig, beranimasi, lalu di-export.

Artefak uji terakhir (iterasi v5):
- `exports/duel_v5.glb` — `634.436` bytes, `3.248` triangles, 22 node.
- `exports/duel_v5.tessel` — `23.942` bytes.
- `exports/duel_v5_firefight.gif` — 448², 24 frame, render 5,6 detik.
- Clip `Firefight` 3,0 detik, 42 channel. Build: 348 call MCP dalam 26,5 detik.

---

## Ringkasan Eksekutif

Pembuatan mesh karakter dan pose berbasis IK sudah layak dipakai lewat MCP. Batas terbesar yang tersisa ada di **animasi multi-karakter**: rig masih satu global dengan satu timeline, clip bawaan tidak ikut ke skeleton hasil append, dan rotasi untuk karakter yang di-yaw harus di-mirror manual. Ada satu bug validasi: `size` vector pada primitive diabaikan tanpa error.

---

## 1. Riwayat Perbaikan Selama Sesi Uji

| Iterasi | Temuan | Status |
| --- | --- | --- |
| v1 | `yaw`/`pitch` kamera dalam radian tanpa keterangan unit | FIXED — `yaw_deg`/`pitch_deg` |
| v1 | `scene_inspect` melaporkan `"Low-Poly"`, `scene_set_mode` hanya menerima `"lowpoly"` | FIXED — keduanya diterima |
| v2 | Hasil IK tidak bisa disimpan jadi keyframe | FIXED — `character_snapshot_pose_to_keyframe` |
| v2 | Morph target butuh `vertex_ids` manual | FIXED — `bounds_min`/`bounds_max` |
| v3 | `pole_vector` ambigu, `end_rotation_deg` hanya lokal | FIXED — `pole_target` + `end_world_rotation_deg` |
| v4 | Multi-karakter harus suntik 19 bone manual via `character_add_bone` | FIXED — `character_apply_biped_rig` `append/prefix/offset/yaw_deg` |
| v4 | `viewport_render_turntable_gif` 24 frame 448² → HTTP 504 | FIXED — selesai 5,6 detik |
| v1–v4 | Bentuk custom wajib dihitung vertex/face/winding di luar MCP | FIXED — `mesh_create_lathe`, `mesh_create_loft`, `mesh_create_extruded_polygon` |
| v1–v4 | `scene_batch` maks 128 call | FIXED — 512 call |

---

## 2. Temuan Terbuka

### 2.1 `mesh_create_primitive` mengabaikan `size: [sx, sy, sz]` tanpa error
- **Severity**: `P1` | **Class**: `BUG`
- **Bukti**: `{"kind":"cube","size":[0.3,0.1,0.05]}` menghasilkan `actual_size: 1.0`, `clamped: false`, bounds `[-0.5,0,-0.5]..[0.5,1,0.5]`. Instruksi server menyatakan `size` menerima scalar atau `[sx, sy, sz]`.
- **Dampak**: request tetap `ok`, hasilnya kubus 1 m. Workaround: `size: 1.0` + `scale` + `mesh_apply_transform`.
- **Perbaikan**: terapkan vector `size`, atau tolak dengan `INVALID_ARGUMENTS`. Jangan fallback diam-diam.

### 2.2 Satu timeline untuk semua karakter; clip bawaan tidak mencakup skeleton append
- **Severity**: `P1` | **Class**: `CEILING`
- **Bukti**: clip `Walk` hanya punya channel bone 6, 7, 10, 11, 13, 14, 16, 17 (P1). Saat `Walk` diputar, P2 hasil append tetap diam. Semua tool `character_*` beroperasi pada satu `CharacterRig` global tanpa `rig_id`/`character_id`, dan playback hanya bisa memutar satu clip.
- **Dampak**: karakter tidak bisa memutar clip berbeda secara bersamaan. Koreografi duel harus dijadikan satu clip gabungan (`Firefight`, 42 channel), sehingga clip tidak bisa dipakai ulang per karakter.
- **Perbaikan**: clip/track per sub-skeleton (filter per prefix atau `rig_id`), plus opsi `append` yang ikut membuat `Idle`/`Walk` untuk skeleton baru.

### 2.3 `yaw_deg` saat append hanya memutar posisi bone, bukan sumbunya
- **Severity**: `P2` | **Class**: `DEBT`
- **Bukti**: `rest_position` P2 sudah terputar 180° (mis. `P2_RightUpperArm` = `[0.12, -0.02, 0]`), tetapi rotasi pose/keyframe tetap memakai sumbu dunia. Rotasi paha `[-55, 0, 0]` yang menekuk lutut P1 ke depan justru menekuk lutut P2 ke belakang.
- **Dampak**: pemanggil harus me-mirror manual (negasi komponen X dan Z) untuk setiap rotasi karakter yang menghadap −Z.
- **Perbaikan**: simpan orientasi rest per sub-skeleton dan tafsirkan `rotation_deg` dalam ruang lokal karakter, atau dokumentasikan konvensinya di schema.

### 2.4 Tidak ada keyframe visibility
- **Severity**: `P2` | **Class**: `CEILING`
- **Bukti**: muzzle flash dan tracer hanya bisa disembunyikan dengan scale keyframe 0,01 pada bone khusus. `scene_set_node_visibility` tidak bisa di-key.
- **Dampak**: pada rest pose dan `.glb` statis, flash dan tracer tetap terlihat.
- **Perbaikan**: channel visibility per node di clip (export glTF: scale 0 atau extension `KHR_node_visibility`).

### 2.5 Pose tidak bisa menyimpan translasi
- **Severity**: `P2` | **Class**: `CEILING`
- **Bukti**: `character_set_bone_pose` hanya menerima `rotation_deg`, sehingga `character_snapshot_pose_to_keyframe` tidak merekam geseran root saat menghindar.
- **Dampak**: root harus di-key terpisah lewat `character_set_keyframe` (`translation`) dan bone root dikecualikan dari snapshot agar tidak tertimpa nol.
- **Perbaikan**: tambah `translation` di `character_set_bone_pose` dan ikutkan di snapshot.

### 2.6 `scene_batch` tidak bisa memakai hasil call sebelumnya
- **Severity**: `P2` | **Class**: `PERF`
- **Bukti**: `node_id` dari `mesh_create_*` tidak bisa dirujuk oleh `mesh_join`, `character_bind_node`, atau `character_set_node_bone_mask` dalam batch yang sama.
- **Dampak**: 348 call berurutan untuk 2 karakter. Hanya palette dan keyframe yang bisa di-batch.
- **Perbaikan**: placeholder referensi hasil (mis. `"$0.node_id"`) di argumen `scene_batch`.

### 2.7 Tidak ada primitif efek atau gameplay
- **Severity**: `P3` | **Class**: `CEILING`
- **Bukti**: tidak ada particle, trail, collision, atau reaksi kena tembak. Tracer dibuat dari kubus emissive di bone root dan menghindar diatur manual lewat waktu keyframe.
- **Dampak**: adegan aksi butuh choreografi manual penuh.
- **Catatan**: wajar untuk tool aset. Cukup didokumentasikan sebagai batas lingkup, bukan prioritas perbaikan.

---

## Rekomendasi Prioritas

1. **P1**: perbaiki `size` vector pada `mesh_create_primitive` (2.1), lalu clip per sub-skeleton (2.2).
2. **P2**: rotasi lokal per sub-skeleton (2.3), keyframe visibility (2.4), translasi di pose/snapshot (2.5), referensi hasil di `scene_batch` (2.6).
3. **P3**: dokumentasikan batas lingkup efek/gameplay (2.7).

---

## Status Resolusi (v3.3 – v3.4)

| Item | Status | Resolusi |
| --- | --- | --- |
| **2.1** (`size: [sx,sy,sz]`) | **FIXED (v3.3)** | Dimensi `[sx, sy, sz]` dibakar langsung ke vertex mesh; `actual_size` dan `bounds` melaporkan ukuran aktual. |
| **2.2** (Clip bawaan sub-skeleton) | **FIXED (v3.4)** | `character_apply_biped_rig` (`append: true`, default `include_default_clips: true`) otomatis me-remap channel `Idle`/`Walk` ke sub-skeleton baru. |
| **2.3** (`yaw_deg` orientasi lokal) | **FIXED (v3.4)** | `yaw_deg` diterapkan ke `rest_local.rotation` Root sub-skeleton (`Command::SetBoneRestRotation`) sehingga semua rotasi child bone tetap character-local tanpa mirror manual. |
| **2.4** (Keyframe visibility) | **FIXED (v3.4)** | `VisibilityTrack` + `Command::SetVisibilityKeyframe` + MCP tool `character_set_visibility_keyframe` dievaluasi live di `tessel-render` (`viewport_screenshot` & turntable GIF). |
| **2.5** (Translasi pose/snapshot) | **FIXED (v3.4)** | `Command::SetBoneTranslation` + parameter `translation` pada `character_set_bone_pose` dan perekaman delta translasi di `character_snapshot_pose_to_keyframe`. |
| **2.6** (Chained `scene_batch`) | **FIXED (v3.3)** | `resolve_batch_refs` mendukung placeholder `"$N.field"` / `"$N.a.b"` (mis. `"$0.node_id"`). |
| **2.7** (Efek/particle/gameplay) | **DOCUMENTED (v3.4)** | Dicatat eksplisit sebagai batas lingkup di `mcp-contract.md` (Tessel adalah studio authoring aset, bukan runtime game engine). |
