# Roast: Audit Full Sources Lintas 5 Crate (`A1`–`A8`) & Opsi Arsitektur Optimal (2026-12-04)

- **Severity:** `P2`
- **Class:** `PERF` / `ARCH`
- **Status:** `CLOSED / FIXED` (`A1`–`A8` implemented across Phases `MF1a`, `MF1c`, `MF2a`, `MF4a`–`MF4b`)

Tanggal: 2026-12-04.
Konteks: Audit menyeluruh lintas kelima *crate* workspace (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-ai`, `tessel-app`) dan *shader* WGSL sebagai pelengkap [`runtime-gpu-and-spatial-optimizations_v1.md`](./runtime-gpu-and-spatial-optimizations_v1.md) (`O1`–`O7`). Ditemukan **8 *bottleneck* struktural tambahan (`A1`–`A8`)** beserta opsi desain yang lebih efisien agar Tessel Studio tetap mulus di 60+ FPS saat merakit ribuan modul dan tekstur 4K.

---

## 1. Ringkasan 8 Temuan Audit Lintas Crate (`A1`–`A8`)

| # | Crate & Lokasi Kode | Temuan Audit Aktual | Dampak Langsung |
|---|---|---|---|
| **A1** | **`tessel-app`** (`app.rs:1322, 1348`, `project_files.rs:297`) | `scene.clone()` melakukan *deep copy* seluruh `BTreeMap` (`VoxelVolume`, `LowPolyMesh`, dan buffer RGBA 4K `Vec<u8>`) di *UI thread* setiap kali *autosave*, *checkpoint*, atau *Live HTTP MCP render* (`McpRenderWorker`) dipicu. | *Main thread* mengalami *micro-freeze* puluhan milidetik saat MCP meminta *screenshot* atau saat *autosave* berjalan di *scene* besar. |
| **A2** | **`tessel-core`** (`lowpoly.rs:24-28`, `volume.rs:34-38`) | `MeshVersion::clone()` dan `VoxelChunkVersions::clone()` menghasilkan ID baru (`Self::next()`). Akibatnya, hasil *clone* `SceneState` kehilangan seluruh jejak versi *cache* geometri aslinya. | Setiap render *offscreen* MCP pada *scene* hasil *clone* dipaksa melakukan triangulasi ulang dan unggah ulang seluruh *mesh* dari nol. |
| **A3** | **`tessel-render`** (`viewport.rs:344-447`) | `hash_render_settings(scene)` menghitung ulang FNV-1a atas 50+ field *environment*, *lighting*, *post-process*, *sumie*, dan seluruh *active lights* **di setiap *frame*** sebelum mengecek *cache* *frame*. | Beban CPU terbuang setiap *frame* meskipun *scene* diam dan tidak ada parameter yang berubah. |
| **A4** | **`tessel-core`** (`lowpoly.rs:248-340`, `spatial.rs:413`) | `LowPolyMesh::bounds()` melakukan iterasi linear atas seluruh `vertices` setiap dipanggil (termasuk di dalam `to_triangulated_flat()`), dan `MeshBvh` dibangun ulang dari nol setiap kali `SceneRaycastCache::build()` dipanggil. | Mengakibatkan lonjakan CPU saat *raycast*, *snap-to-surface*, dan fisika *grounding* berulang. |
| **A5** | **`tessel-core`** (`state.rs:1231`) | `compute_node_world_matrix` menelusuri rantai *parent* hingga 16 tingkat secara berulang saat *render*, *culling*, *bounds*, dan *skinning*. | Mengulang perkalian matriks yang sama ribuan kali per *frame* pada hierarki grup bersarang (`group-scenes` → `child-group`). |
| **A6** | **`tessel-render`** (`mesh_3d.wgsl:64-212`, `mesh_pass.rs:140-260`) | Satu *uber-shader* `mesh_3d.wgsl` melakukan 5–9 *texture lookup* dan loop pencahayaan (IBL + Hemisphere + hingga 16 lampu + 16-tap PCF shadow) di setiap piksel, bahkan saat hanya merakit geometri struktural. | *Fragment shader* membebani iGPU saat merakit ribuan modul di `.tesselstudio`. |
| **A7** | **`tessel-ai`** (`history.rs:58-76`, `batch.rs:95-130`) | `HistoryStack` menyimpan hingga 256 entri `UndoDelta` tanpa batas memori (*byte budget*). Pada `scene_batch` besar, ratusan salinan `LowPolyMesh` / `VoxelVolume` lama menumpuk di RAM. | Konsumsi memori membengkak setelah beberapa kali iterasi AI massal. |
| **A8** | **`tessel-io`** (`project.rs:36-65`, `gltf/collect.rs:128-160`) | `serde_json::to_vec(scene)` mengonversi jutaan angka *float* ke teks ASCII ke dalam satu buffer raksasa sebelum dikompresi ZIP Deflate secara *single-thread*. | Proses *save/autosave* dan *load* lambat serta mengunci memori sementara dalam jumlah besar. |

---

## 2. Perbandingan Pendekatan Saat Ini vs Opsi Arsitektur yang Lebih Baik

| Domain | Pendekatan Saat Ini | Opsi yang Lebih Baik (*Recommended*) | Keuntungan Teknis |
|---|---|---|---|
| **1. Cloning State (`A1`, `A2`)** | *Deep copy* penuh `SceneState::clone()` dan reset `MeshVersion` saat *clone*. | **Copy-on-Write (`Arc<VoxelChunk>`, `Arc<LowPolyMesh>`, `Arc<MeshTexture>`)** + `MeshVersion` dipertahankan saat *clone* (hanya di-bump via `Arc::make_mut` saat mutasi). | `scene.clone()` untuk *autosave* & `McpRenderWorker` turun dari puluhan milidetik menjadi **< 0,1 ms** (*pointer ref-count* saja), dan *cache* GPU tetap *hit* 100%. |
| **2. Transform & Buffer GPU (`O1`, `O2`)** | Vertex disimpan dalam *world space* di CPU; 1 *node* berubah memicu penggabungan ulang mega-buffer `scratch_vertices`. | **Local-Space Vertex Arena + Storage Buffer `ModelMatrix` (`@group(3)`)** dengan `draw_indexed` per *group-scene* / zona. | Memindahkan/memutar modul 50.000 segitiga hanya memperbarui `64 byte` matriks di GPU (**0 beban CPU**, **0 *re-upload* vertex**). |
| **3. Cek Perubahan Frame (`A3`, `A5`)** | Menghitung *hash* puluhan field tiap *frame* (`hash_render_settings`) dan menghitung ulang matriks *parent* berulang kali. | **Monotonic Generation Counters (`u64`)** pada `SceneState` (di-bump hanya di `Command::apply`) + **Cached World Matrix Table** per `revision`. | Pengecekan *idle frame* menjadi $O(1)$ (1 perbandingan integer), dan matriks dunia tiap *node* hanya dihitung sekali per perubahan. |
| **4. Akselerasi Spasial (`O3`, `A4`)** | Membangun `MeshBvh` ulang tiap query dan iterasi linear semua *node* saat *picking* atau *collision*. | **Two-Level BVH Persisten**: Top-Level AABB Tree di atas `studio/ref` + Bottom-Level `Arc<MeshBvh>` yang di-cache per `(NodeId, MeshVersion)`. | *Picking*, *snap*, dan fisika kapsul **`Spawn Character Helper`** (dinding, tangga, lompat) berjalan konstan di **60+ FPS**. |
| **5. Mode Grafis Assembly (`A6`)** | Percabangan di dalam *uber-shader* `mesh_3d.wgsl` yang tetap mengikat 9 resource tekstur & buffer lampu. | **Pipeline Shader Terpisah `structural_clay.wgsl`** khusus mode *Assembly* & *View Renderer* `.tesselstudio` (hanya `CameraUniform` + *matcap/hemisphere* sederhana, tanpa tekstur/PCF/bloom). | Memangkas *bandwidth* memori GPU dan beban *fragment shader* secara drastis saat menampilkan ribuan modul sekaligus. |
| **6. Riwayat Undo/Redo (`A7`)** | Stack tunggal 256 entri tanpa batas ukuran memori. | **Two-Tier History (`tessel_change` ↔ `scene_change`) + Memory Byte Cap (mis. 128 MiB)** dengan eviksi FIFO berbasis ukuran byte. | `tessel_change` global tetap super ringan (`SceneBurst` ID + rentang waktu) sementara pemakaian RAM terkendali ketat. |
| **7. Storage & IO (`A8`)** | Satu arsip ZIP Deflate + JSON teks monolitik. | **Bundel Direktori `.tessel` / `.tesselstudio` dengan `MessagePack` (*named*) + `Zstd` paralel** (`rayon` / *worker threads*) + *atomic swap* `studio/ref`. | *Load* multi-thread berkali lipat lebih cepat dan *save* hanya menulis item yang bertanda `dirty`. |

---

## 3. Gelombang Eksekusi Prioritas (`Wave 1`–`Wave 3`)

1. **Gelombang 1 — Zero-Copy & Instant Transform (`A1`, `A2`, `A3`, `A4`, `A5`, `O2`):** Terapkan `Arc` CoW pada *payload* berat (`LowPolyMesh`, `VoxelChunk`, `MeshTexture`), pertahankan `MeshVersion` saat *clone*, simpan `cached_local_bounds`, ganti `hash_render_settings` dengan *generation counter* + *cached world matrix table*, dan pindahkan `model_matrix` ke vertex shader.
2. **Gelombang 2 — Per-Group GPU Arena, Structural Clay & Two-Level BVH (`O1`, `O3`, `O5`, `O6`, `A6`):** Pecah mega-buffer menjadi per-`group-scene`, tambahkan pipeline `structural_clay.wgsl`, batasi wireframe ke objek terpilih, fokuskan *shadow map* ke ring `0–45 m`, dan pasang Two-Level BVH persisten (`Arc<MeshBvh>`) untuk `Spawn Character Helper`.
3. **Gelombang 3 — Bundel `MessagePack + Zstd` & Two-Tier `tessel_change` (`A7`, `A8`, `O7`):** Migrasikan I/O ke format bundel `.tessel` (1 `group-scene`) dan `.tesselstudio` (`group-scenes/` + `child-group`) beserta *Converter* v1/v2 dan batas memori *history*.

Ditautkan ke [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md) (`Phase MF1`, `Phase MF2`, dan `Phase MF4`).
