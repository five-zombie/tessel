# Roast: Deep Audit Lintas Crate (`B1`–`B8`) — Batch Rollback, Outliner Virtualization, Back-Face Culling, Vertex Packing & Binary Greedy Meshing (2026-12-04)

- **Severity:** `P2`
- **Class:** `PERF` / `ARCH`
- **Status:** `CLOSED / FIXED` (`B1`–`B8` implemented across Phases `MF1b`–`MF1c`, `MF3`, `MF4a`–`MF4b`, `MF5b`, finalized in `MF6`)

Tanggal: 2026-12-04.
Konteks: Audit lanjutan mendalam terhadap subsistem yang belum tercakup pada [`runtime-gpu-and-spatial-optimizations_v1.md`](./runtime-gpu-and-spatial-optimizations_v1.md) (`O1`–`O7`) dan [`full-sources-structural-optimizations_v1.md`](./full-sources-structural-optimizations_v1.md) (`A1`–`A8`). Inspeksi langsung pada `tessel-ai`, `tessel-app`, `tessel-render`, `tessel-core`, dan `tessel-io` menemukan **8 *bottleneck* baru (`B1`–`B8`)** dengan dampak besar pada performa CPU, bandwidth VRAM, ukuran `.glb`, dan latensi UI/MCP.

---

## 1. Ringkasan 8 Temuan Deep Audit (`B1`–`B8`)

| # | Crate & Lokasi Kode | Bukti Kode Aktual | Dampak |
|---|---|---|---|
| **B1** | **`tessel-ai`** (`translator/scene.rs:403-405`) | Setiap panggilan atomik `scene_batch` melakukan `(!dry_run && !continue_on_error).then(|| (scene.clone(), history.clone()))` — menyalin **seluruh `SceneState` + 256 entri `HistoryStack` (beserta seluruh `UndoDelta` mesh/voxel/tekstur 4K, checkpoints, & diff snapshots)** sebelum batch berjalan, padahal `Command::Transaction` sudah punya rollback delta deterministik. | Lonjakan RAM & jeda CPU besar setiap kali MCP mengirim `scene_batch`. |
| **B2** | **`tessel-app`** (`ui/inspector.rs:1890-1924, 2167-2341, 1079-1140`) | `show_outliner_section` membangun ulang `build_outliner_tree_rows` (`BTreeMap` + `BTreeSet` + `Vec`) **setiap frame** dan membuat 4–5 widget `egui` untuk **semua 4.700+ baris** meski berada di luar area scroll. `show_character_rig_section` juga merender checkbox untuk seluruh node 3D setiap frame. | Beban CPU UI (`egui` layout & tessellation) membengkak saat *scene* memiliki ribuan *node*. |
| **B3** | **`tessel-render`** (`mesh_pass.rs:627, 657`) | `tessel-mesh-3d-pipeline` dan `tessel-shadow-depth-pipeline` mengunci `cull_mode: None` untuk seluruh geometri opaque, meskipun `material.double_sided == false`. | GPU me-rasterize dan me-shade **2× lipat jumlah segitiga/fragmen** (termasuk sisi dalam tembok, lantai, dan *voxel chunk* tertutup). |
| **B4** | **`tessel-render`** (`vertex.rs:36-53`) | Setiap vertex `StudioVertex3D` berukuran **88 byte** (`position` 12B, `normal` 12B, `palette_uv` 8B, `ao` 4B, `tangent` 16B, `outline_normal` 12B, `surface_uv` 8B, `vertex_color` 16B) dan dipakai penuh pada main pass maupun shadow pass. | Pemborosan VRAM dan *memory bandwidth* vertex fetch ~2× lipat dari kebutuhan riil. |
| **B5** | **`tessel-render`** (`mesh_pass.rs:1540`, `viewport.rs`) | `SceneState::mesh_instances` sudah ada di `tessel-core`, tetapi `MeshPass::draw_opaque` selalu memanggil `draw_indexed(..., 0..1)` tanpa *hardware GPU instancing*. | Modul berulang (tiang, kursi, lampu, segmen jalan) dikirim sebagai ratusan *draw call* terpisah. |
| **B6** | **`tessel-core`** (`voxel/mesher.rs:384-396`) | `greedy_mesh_chunk_split` mengalokasikan 3 `Vec<Option<MaskCell>>` di heap tiap *chunk* dan melakukan `13.056` kali lookup `BTreeMap` (`volume.get`) per `16×16×16` *chunk*. | Rebuild *voxel chunk* lambat dan memicu fragmentasi alokasi heap saat edit massal. |
| **B7** | **`tessel-io`** (`gltf/collect.rs`, `gltf/writer.rs`) | `to_triangulated_flat()` mengeluarkan vertex duplikat tanpa deduplikasi indeks (`3N` vertex untuk `N` segitiga) dan meng-encode ulang PNG tekstur secara sinkron per ekspor. | Ukuran file `.glb` membengkak 40–65% dan proses *loading* di Godot 4 lebih berat. |
| **B8** | **`tessel-ai`** (`translator/mod.rs:306-445`, `mcp/http.rs`) | `scene_inspect` default membangun pohon `serde_json::Value` raksasa untuk seluruh 4.700+ *node* sekaligus menghitung ulang *world bounds* tiap *node* dan memserialisasi pengaturan global lengkap. | Respons MCP lambat dan memicu *timeout* pada koneksi terowongan (*tunnel*). |

---

## 2. Perbandingan Pendekatan Saat Ini vs Opsi Arsitektur yang Lebih Baik

| Domain | Pendekatan Saat Ini | Opsi yang Lebih Baik (*Recommended*) | Estimasi Dampak |
|---|---|---|---|
| **1. Rollback `scene_batch` (`B1`)** | `scene.clone() + history.clone()` (menyalin seluruh riwayat 256 langkah). | **Delta-Journal Rollback**: catat hanya `Vec<UndoDelta>` yang dieksekusi selama batch + `history.truncate_to(prev_len)` bila gagal. | Menghilangkan 100% kloning `HistoryStack` pada `scene_batch` (**~10–50× lebih cepat & hemat RAM**). |
| **2. Outliner & Inspector UI (`B2`)** | Rebuild pohon tiap *frame* + render ribuan baris off-screen. | **Cached Tree Rows** (keyed by `scene_uid + revision + collapsed_hash`) + **`egui::ScrollArea::show_rows`** (virtual scrolling). | Waktu render UI panel kanan turun dari O(N) ribuan node menjadi **O(1) (~30 baris terlihat)**. |
| **3. Pipeline Culling (`B3`)** | Satu pipeline opaque dengan `cull_mode: None`. | Dua pipeline opaque: **`opaque_culled` (`Face::Back`)** untuk mesh tertutup & voxel, serta **`opaque_double_sided` (`None`)** khusus `double_sided == true`. | Memangkas beban *fragment shader* & *shadow depth rasterization* hingga **~45–50%**. |
| **4. Layout Vertex (`B4`)** | 88-byte `StudioVertex3D` seragam untuk semua mode. | **Packed `StudioVertex3D` (44 byte)** (`Snorm8x4` normal/tangent, `Unorm8x4` color/ao) + **`StructuralVertex` (24 byte)** khusus *clay mode* `.tesselstudio` & *shadow pass*. | Menghemat **50–72% bandwidth VRAM & vertex fetch**. |
| **5. Modul Berulang (`B5`)** | 1 *draw call* per node/instance (`0..1`). | **Hardware GPU Instancing (`@step_mode(Instance)`)** memakai `InstanceBuffer` (`model_matrix` + `color_tint`) untuk modul/prefab identik. | 500 tiang/kursi identik diringkas dari 500 *draw call* menjadi **1 *draw call***. |
| **6. Voxel Mesher (`B6`)** | 3 heap `Vec` + 13.056 `BTreeMap::get` per chunk. | **18×18×18 Padded Stack Staging Array** (sekali salin chunk + 6 tetangga) + **Binary Greedy Meshing (`u16` bitmask)**. | Rebuild *voxel chunk* **5–10× lebih cepat** dengan **0 alokasi heap** per slice. |
| **7. Ekspor `.glb` (`B7`)** | Unwelded flat triangles + encode PNG berulang. | **Vertex Index Deduplication** (hash posisi+normal+UV+skin) + **Encoded PNG Cache** + opsi `KHR_mesh_quantization` untuk Godot 4. | Ukuran `.glb` turun **40–65%** dan *import* Godot 4 jauh lebih ringan. |
| **8. Inspeksi MCP (`B8`)** | Dump seluruh node + hitung ulang *bounds* tiap panggilan. | **Paginated / Scoped `scene_inspect`** (`group_path`, `limit`, `offset`, `include_bounds: false`) membaca `world_aabb` langsung dari `studio/ref`. | Payload JSON MCP turun dari megabyte menjadi **beberapa kilobyte (< 5 ms)**. |

---

## 3. Integrasi ke Rencana Implementasi (`Phase MF1`–`MF6`)

- **`Phase MF1` (`tessel-core`):** Tambah *18×18×18 padded staging + Binary Greedy Meshing* (`B6`) serta *Delta-Journal Rollback* untuk batch tanpa kloning `HistoryStack` (`B1`).
- **`Phase MF3` (`tessel-io`):** Tambah *vertex index deduplication* dan *PNG texture cache* pada pipeline ekspor `.glb` modular (`B7`).
- **`Phase MF4` (`tessel-render`):** Pisahkan pipeline `opaque_culled` (`Face::Back`) vs `opaque_double_sided` (`B3`), kompres `StudioVertex3D` ke 44B + `StructuralVertex` 24B (`B4`), dan aktifkan *hardware GPU instancing* (`B5`).
- **`Phase MF5` (`tessel-app`):** Terapkan *cached tree rows* + virtual scrolling `ScrollArea::show_rows` pada *Scene Outliner* dan daftar *Rig Target Objects* (`B2`).
- **`Phase MF6` (`tessel-ai`):** Terapkan paginasi & pembacaan langsung `studio/ref` pada `scene_inspect` (`B8`).

Ditautkan ke [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md).
