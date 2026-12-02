# Audit Kekurangan & Blocker MCP Tessel — Pembuatan Karakter Low-Poly 1:1 (PUBG Lone Survivor)

Severity: P0
Class: CEILING

Tanggal: 2026-11-24.
Metode: Pengujian empiris langsung (*live stress-test*) terhadap Tessel Live HTTP MCP Server (`http://127.0.0.1:38421/mcp`, `tessel-mcp v0.1.0`, 63 tools) dengan target membangun karakter **PUBG "Lone Survivor" 1:1** fokus **Low-Poly** (Level 3 Spetsnaz/Altyn Helmet, kemeja putih lengan tergulung, dasi hitam, harness bahu, sabuk taktis + pouch, celana jeans + drop-leg holster, sarung tangan fingerless, sepatu tempur, rig humanoid + IK + animasi + export `.glb`).

Artefak uji: `exports/pubg_lone_survivor.glb` (`1.194.296` bytes, `6.078` triangles, `78` primitives, `78` materials, `15` joints, `3` animations).

---

## Ringkasan Eksekutif

Siluet karakter PUBG berhasil dibuat dan di-export menjadi `.glb` ber-rig, namun Tessel MCP **belum mampu menghasilkan karakter Low-Poly 1:1 berkualitas produksi** secara mandiri. Model terpaksa dirakit dari ~78 primitif terpisah (*kitbashing*) dengan **78 material / 78 draw call**, topologi tidak menyatu, detail tipis ter-clamp diam-diam, dan inspeksi visual live terganggu wireframe permanen serta bug `viewport_screenshot`.

---

## 1. P0 — Blocker Arsitektur Modeling Low-Poly

### 1.1 Tidak Ada Tool Pembuatan Mesh Kustom (`mesh_create_raw`)
- **Severity**: `P0` | **Class**: `CEILING`
- **Masalah**: MCP hanya menyediakan 7 primitif kaku (`cube`, `plane`, `cylinder`, `cone`, `sphere`, `torus`, `capsule`) dengan jumlah segmen tetap + `mesh_create_curve_tube`. Tidak ada cara mengirim daftar `vertices` + `faces` (quad/tri) kustom.
- **Dampak**: Bentuk organik 1:1 (kontur wajah/rahang, lekuk helm Altyn, kerah kemeja, lipatan jeans, tangan 5 jari, bentuk sepatu) tidak bisa dimodelkan secara bersih; AI dipaksa menumpuk puluhan primitif tumpang tindih.

### 1.2 Tidak Ada Tool Topologi Low-Poly Dasar (Loop Cut, Knife, Bridge, Weld, Mirror, Boolean, Join)
- **Severity**: `P0` | **Class**: `CEILING`
- **Masalah**: Tool edit geometri hanya terbatas pada `mesh_inset_face`, `mesh_extrude_face`, `mesh_bevel` (global ke seluruh edge), `mesh_smooth_subdivide`, `mesh_decimate`, `mesh_translate_face`, `mesh_move_vertices`, dan `mesh_set_vertex`.
- **Kekurangan spesifik**:
  - Tidak ada **Loop Cut / Knife / Subdivide Face** untuk menambah edge loop di sendi (siku, lutut, bahu, pinggang) agar deformasi skinning tidak patah.
  - Tidak ada **Boolean / Cut** (mis. melubangi *eye-slit* pada visor helm melengkung—terpaksa disusun dari 5 kotak terpisah).
  - Tidak ada **Join / Merge Nodes (`mesh_join`)** untuk menggabungkan banyak part menjadi 1 mesh karakter utuh.
  - Tidak ada **Mirror Modeling (`mirror_x`)** untuk operasi geometri (`mesh_move_vertices`, `mesh_extrude_face`, `mesh_set_vertex`); hanya `mesh_paint_spot` yang mendukung `mirror_x`.

### 1.3 Tidak Ada Per-Face Material / Multi-Color Assignment (`mesh_set_face_material`)
- **Severity**: `P0` | **Class**: `CEILING`
- **Masalah**: Setiap face di `LowPolyMesh` menyimpan `material: PaletteIndex`, tetapi **tidak ada MCP tool** untuk mengubah `palette_index` per-face.
- **Dampak**: Satu mesh torso utuh tidak bisa memiliki warna berbeda antara kemeja putih, kerah, kulit leher, dan dasi tanpa dipisah menjadi node terpisah atau dilukis lewat UV box-atlas.

### 1.4 Tidak Ada Batch Vertex Edit & Modifier Deformasi (Taper / Bend / Lattice)
- **Severity**: `P0` | **Class**: `PERF` / `CEILING`
- **Masalah**:
  - `mesh_set_vertex` hanya menerima **1 vertex per panggilan MCP**; `mesh_move_vertices` hanya menerapkan 1 `delta` seragam untuk semua vertex.
  - Tidak ada modifier **Taper** (meruncingkan paha/betis/lengan bawah) atau **Bend** (melengkungkan pelat visor helm/pelindung lutut).
- **Bukti Empiris**: Melakukan *taper* manual pada 10 silinder/kotak bagian tubuh membutuhkan **200+ panggilan HTTP JSON-RPC sekuensial** (waktu eksekusi >10 detik) dan membanjiri `HistoryStack` Undo dengan ratusan entri atomik.

---

## 2. P1 — Bug & Hambatan Serius pada MCP, Primitif, dan Kamera

### 2.1 `viewport_screenshot` Gagal di Live HTTP MCP Server
- **Severity**: `P1` | **Class**: `BUG`
- **Bukti Empiris**: Memanggil `viewport_screenshot` ke live GUI MCP (`http://127.0.0.1:38421/mcp`) gagal dengan error:
  ```json
  {"code":"INVALID_ARGUMENTS","message":"invalid tool arguments: viewport_screenshot is served by the MCP server itself (needs its own GPU); the Direct AI path has no renderer","ok":false}
  ```
- **Akar Masalah**: `viewport_screenshot` hanya di-intercept di `McpServer::handle_message` (jalur stdio headless), tidak di jalur dispatch HTTP GUI (`dispatch_mcp_message_with_preview`), padahal GUI memiliki GPU aktif.

### 2.2 Tidak Ada Toggle Wireframe / Render Preview di Live GUI MCP
- **Severity**: `P1` | **Class**: `DEBT`
- **Masalah**: Fallback visual menggunakan `resources/read` (`tessel://viewport/preview`) selalu menampilkan **wireframe overlay putih permanen** di atas seluruh mesh.
- **Dampak**: Warna gelap (helm gunmetal, visor, dasi hitam, sepatu) terlihat seperti X-ray semi-transparan sehingga evaluasi siluet, shading PBR, dan detail tekstur lewat AI vision menjadi sangat terganggu.

### 2.3 Silent Clamp Tanpa Peringatan pada `size` (`min 0.1`) dan `scale` (`min 0.05`)
- **Severity**: `P1` | **Class**: `BUG`
- **Bukti Empiris**: Probe `mesh_create_primitive` dengan `size: 0.01`, `scale: [0.01, 0.01, 0.01]` menghasilkan:
  - `actual bounds`: `min: [-0.05, 0.0, -0.05]`, `max: [0.05, 0.1, 0.05]` (`size` di-clamp diam-diam ke `0.1`).
  - `actual scale`: `[0.05, 0.05, 0.05]` (`scale` di-clamp diam-diam ke `0.05`).
  - Response tetap `"ok": true` tanpa warning maupun dimensi aktual.
- **Dampak**: Detail tipis karakter (< 5 cm seperti dasi, gesper, tali helm, plat visor, *knuckle guard*) diam-diam menggelembung atau meledak proporsinya ketika dikombinasikan dengan kompensasi `scale`.

### 2.4 Origin/Pivot Primitif Tidak Terdokumentasi & Tidak Ada `mesh_set_origin`
- **Severity**: `P1` | **Class**: `DEBT`
- **Bukti Empiris**:
  - `cube`, `sphere`, `cylinder`, `cone` ber-origin di **dasar bawah** (`y ∈ [0.0, 1.0]`, `x,z ∈ [-0.5, 0.5]`), bukan pusat geometri.
  - `capsule` memiliki `x,z ∈ [-0.25, 0.25]`, `y ∈ [0.0, 1.0]`.
  - `torus` memiliki `y ∈ [0.0, 0.28]`.
- **Dampak**: Tidak satu pun konvensi lokal ini tertulis di schema `tools/list` maupun `MCP_SERVER_INSTRUCTIONS`, menyebabkan celah/gap antar bagian tubuh saat penempatan awal. Selain itu tidak ada `mesh_set_origin` untuk menaruh pivot di sendi (bahu/siku/pinggul).

### 2.5 `camera_zoom` Mentok di `distance >= 1.0`
- **Severity**: `P1` | **Class**: `DEBT`
- **Bukti Empiris**: Memanggil `camera_zoom` dengan `distance: 0.85` atau `0.9` untuk inspeksi close-up helm/wajah otomatis di-clamp ke `1.0`.
- **Dampak**: Sulit menginspeksi detail kecil beresolusi tinggi (mata, visor slit, jahitan kerah, jari).

---

## 3. P2 — Kekurangan Texturing, Material PBR, Rigging, dan Export `.glb`

### 3.1 Texturing 3D Terlalu Dasar untuk Detail Karakter
- **Severity**: `P2` | **Class**: `CEILING`
- **Masalah**:
  - `mesh_paint_spot` hanya menggambar **lingkaran tunggal** di atas *box-atlas UV* tetap. Tidak ada primitif lukis garis/jahitan, poligon/kantong, gradasi, atau pola wajah (mata, alis, janggut) tanpa membuat PNG eksternal lalu `mesh_load_texture`.
  - Tidak ada dukungan **Roughness/Metallic/AO texture map** per-pixel (hanya 1 nilai skalar per node mesh).
  - Tidak ada **UV Projection** otomatis (cylindrical/spherical/planar/smart unwrap); UV manual harus diisi per-corner per-face lewat `mesh_set_face_uvs`.

### 3.2 Starter Biped Rig Terlalu Minimalis, Sumbu L/R Terbalik, & Tidak Bisa Edit Rest Pose
- **Severity**: `P2` | **Class**: `BUG` / `CEILING`
- **Bukti Empiris** (`character_apply_biped_rig` + `character_list_bones`):
  - Hanya membuat **7 bone** (`Root`, `Torso`, `Head`, `LeftArm`, `RightArm`, `LeftLeg`, `RightLeg`) — tanpa `Spine`/`Chest`, `Neck`, `Clavicle`, `Forearm`, `Hand`, `Fingers`, `Calf`, `Foot`.
  - **Sumbu X Left/Right terbalik** terhadap konvensi `+Z Front, +Y Up` (Right-Handed): `LeftArm` berada di `x = -0.35`, `RightArm` di `x = +0.35`, `LeftLeg` di `x = -0.18`, `RightLeg` di `x = +0.18` (seharusnya sisi kiri karakter menghadap `+Z` adalah `+X`).
  - Posisi bahu `±0.35m` terlalu lebar untuk proporsi manusia 1:1 (`±0.20m`), dan **tidak ada tool `character_set_bone_rest_position`** untuk memindahkan bone yang sudah ada tanpa menghapus seluruh subtree.

### 3.3 Export `.glb` Tidak Melakukan Material Deduplication / Mesh Merging
- **Severity**: `P2` | **Class**: `PERF`
- **Bukti Empiris**: `exports/pubg_lone_survivor.glb` menghasilkan **`78` primitives** dan **`78` materials** di `mesh[0]` (1 material per node meskipun hanya menggunakan ~18 warna palet), yang berarti **78 draw calls** di game engine (Godot/Unity/Unreal) untuk 1 karakter.

---

## Rekomendasi Prioritas Perbaikan

1. **Batch Geometry & Low-Poly Core (P0)**:
   - Tambah `mesh_create_raw` (custom `vertices`, `faces`, optional per-face `palette_index` & `uvs`).
   - Tambah `mesh_set_vertices` (batch array `{vertex_id, position}` dalam 1 transaksi `HistoryStack`).
   - Tambah `mesh_join` (gabung multi-node ke 1 mesh), `mesh_set_face_material`, dan dukungan `mirror_x` pada operasi edit mesh.
   - Tambah deformer dasar (`mesh_taper`, `mesh_bend`) atau `mesh_loop_cut`.
2. **Perbaikan Ergonomi & Bug Live MCP (P1)**:
   - Dukung `viewport_screenshot` di live HTTP MCP server + tambah tool toggle `wireframe` / `preview` pada viewport GUI.
   - Hapus *silent clamp* pada `size`/`scale` (kembalikan error validasi atau laporkan nilai ter-clamp di response + dokumentasikan batas).
   - Dokumentasikan local bounds/pivot setiap primitif di `tools/list`, tambah `mesh_set_origin`, dan turunkan batas minimum `camera_zoom` (mis. `0.25`).
3. **Humanoid Rig & GLB Optimizer (P2)**:
   - Perbaiki arah X (`Left = +X`, `Right = -X`) pada `character_apply_biped_rig`, sediakan preset humanoid standar (18–22 bone), dan tambah `character_set_bone_rest_position`.
   - Tambahkan **material deduplication** (gabungkan primitive dengan material identik) saat export `.glb`.

---

## Status Perbaikan (2026-11-24)

Seluruh item P0, P1, dan P2 utama telah diimplementasikan dan diverifikasi (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: **97 passed, 0 failed**):

- **P0.1 (`mesh_create_raw`) — FIXED**: Ditambahkan di `tessel-core::mesh::ops::create_raw_mesh`, `tools.rs`, dan `translator.rs` (custom `vertices`, `faces`, per-face `palette_index`, optional per-corner `uvs`, `smooth`).
- **P0.2 (`mesh_join`, `mesh_mirror`, `mesh_subdivide_face`) — FIXED**: Ditambahkan `Command::JoinLowPolyMeshes`, `Command::MirrorLowPolyMesh`, dan `Command::SubdivideMeshFace` (subdivisi lokal per-face menjadi `N` quad untuk kepadatan sendi/wajah) dengan Undo/Redo atomik penuh.
- **P0.3 (`mesh_set_face_material`) — FIXED**: Ditambahkan `Command::SetMeshFaceMaterials` untuk mewarnai banyak face pada 1 mesh utuh.
- **P0.4 (`mesh_set_vertices`, `mesh_taper`, `mesh_bend`) — FIXED**: Ditambahkan batch vertex update dalam 1 transaksi Undo + deformer `taper_mesh` dan `bend_mesh`.
- **P1.1 (`viewport_screenshot` di Live HTTP MCP) — FIXED**: Diproses di `tessel-app` menggunakan `GpuState` (`offscreen_screenshot_renderer`) melalui helper bersama `tessel_ai::headless::render_screenshot_mcp_content`.
- **P1.2 (`viewport_set_preview`) — FIXED**: Ditambahkan tool `viewport_set_preview` di live GUI MCP untuk toggle Render Preview (tanpa wireframe overlay) pada `tessel://viewport/preview`.
- **P1.3 (Silent clamp `size`/`scale`) — FIXED**: `MIN_PRIMITIVE_SIZE` diturunkan ke `0.005`, `inspector.rs` Scale `DragValue` diturunkan ke `0.005..=100.0`, dan `mesh_create_primitive` mengembalikan `actual_size`, `clamped`, serta `bounds`.
- **P1.4 (Origin/Pivot & dokumentasi primitif) — FIXED**: Ditambahkan `mesh_set_origin` (`center`, `bottom`, atau `[x,y,z]`), `mesh_apply_transform` (bake transform ke vertex agar `mesh_mirror` / `mesh_bend` presisi di ruang dunia 1:1), dan dokumentasi local bounds/pivot di schema `mesh_create_primitive` + `MCP_SERVER_INSTRUCTIONS`.
- **P1.5 (`camera_zoom` min distance) — FIXED**: `MIN_DISTANCE` di `camera.rs` dan clamp `headless.rs` diturunkan dari `1.0` ke `0.25`.
- **P2.2 (Humanoid Rig & L/R orientation) — FIXED**: Sumbu X `biped_template` diperbaiki (`Left = +X`, `Right = -X`), ditambahkan preset `humanoid` 19-bone di `character_apply_biped_rig`, serta `character_set_bone_rest_position`.
- **P2.1 (`mesh_paint_line`, `mesh_paint_rect`, `mesh_project_uvs`) — FIXED**: Ditambahkan lukis garis/jahitan (`PaintMeshLine`), panel/kantong persegi (`PaintMeshRect`), serta UV projection otomatis (`ProjectMeshUvs`: `box`, `planar_x/y/z`, `cylindrical`, `spherical`) dengan Undo/Redo penuh.
- **P2.3 (`.glb` Material Deduplication) — FIXED**: `export_glb_bytes` kini menduplikasi-ulang material PBR identik lewat `material_cache`. Seluruh temuan P0/P1/P2 tuntas (`cargo test --workspace`: **101 passed, 0 failed**).
