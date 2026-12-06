# Roast: 7 Bottleneck Runtime GPU, Spatial Query & Initial Meshing pada Scene Padat (2026-12-04)

- **Severity:** `P2`
- **Class:** `PERF`
- **Status:** `CLOSED / FIXED` (`O1`–`O7` implemented across Phases `MF1a`, `MF1c`, `MF2a`, `MF4a`–`MF4c`)

Tanggal: 2026-12-04.
Konteks: Evaluasi lanjutan setelah penguncian arsitektur `.tesselstudio` (*MessagePack + Zstd*, *structural clay pass*, dan *3-ring view-range*). Meskipun format disk dan shader sudah diringankan, inspeksi kode pada `tessel-render`, `tessel-core`, dan `tessel-app` menemukan **7 *bottleneck* runtime CPU/GPU** yang akan tetap menahan FPS pada *scene* ribuan *node* (seperti `mall_grand_kencana_interior` ~4.700+ *node* / 118.000+ segitiga) jika tidak dioptimisasi bersamaan.

---

## 1. Ringkasan 7 Titik Bottleneck & Solusi Target

| # | Area / Lokasi Kode | Bottleneck Aktual | Solusi Target |
|---|---|---|---|
| **O1** | Mega-buffer `scratch_vertices` (`tessel-render/src/viewport.rs`) | Setiap 1 node opaque berubah (`batched_opaque_fp`), seluruh vertex & index scene digabung ulang di CPU dan diunggah penuh ke GPU (`mesh_pass.upload_mesh`). | Pecah buffer GPU menjadi **per-`group-scene` / per-zona** (atau *sub-allocated vertex arena*), sehingga edit 1 modul hanya mengunggah ulang buffer grup terkait. |
| **O2** | Transformasi Vertex di CPU (`build_lowpoly_studio_vertices`, `transform_voxel_vertex`) | `node_mat` di-hash ke `node_fp` dan `wp = node_mat.transform_point3(...)` dihitung di CPU. Menggeser/memutar 1 modul memicu *cache miss* + *re-upload* seluruh vertex. | Simpan vertex dalam **local space** secara permanen di VRAM dan kirim `model_matrix` (`64 B`) via *storage/uniform buffer* ke vertex shader (0 beban CPU saat *transform*). |
| **O3** | Iterasi Linear Picking & Fisika (`raycast_placement_point`, `spatial.rs`) | Setiap klik raycast, *snap*, *overlap*, dan langkah kapsul `Spawn Character Helper` melakukan iterasi linear ke seluruh `lowpoly_meshes` & `voxel_volumes`. | Bangun **Two-Level BVH / Uniform Spatial Grid** di atas `world_aabb` milik `studio/ref` sehingga query hanya menguji 2–5 modul di sel spasial terkait. |
| **O4** | Hitung Ulang AABB (`selected_node_geometry_bounds`, `scene_world_bounds`) | Menghitung ulang *bounding box* dengan melintasi vertex/voxel ketika cache ter-invalidate. | Simpan `cached_local_bounds: Option<(Vec3, Vec3)>` langsung di `LowPolyMesh` & `VoxelVolume` (dirty hanya saat geometri berubah); *world bounds* dihitung $O(1)$ via `transform_aabb`. |
| **O5** | Wireframe Penuh di `OverlayPass` (`tessel-render/src/overlay_pass.rs`) | Membangun dan menggambar garis wireframe untuk seluruh mesh aktif sekaligus, membebani vertex buffer & *overdraw* pada *scene* padat. | Terapkan **Selected-Only Wireframe** secara default pada *scene* besar (hanya tampil pada `group-scene` / *node* terpilih) dengan batas segmen garis maksimum per frame. |
| **O6** | Frustum Shadow Map Penuh (`compute_light_view_proj` di `mesh_pass.rs`) | Shadow map `2048×2048` membungkus seluruh `scene_bounds` (`200 m+`), menurunkan kepadatan texel bayangan (`~10 cm/texel`) dan merender area jauh di luar pandang. | Fokuskan frustum *shadow map* hanya pada ring **Near + Mid (`0–45 m` dari kamera)** dan pisahkan *cache* bayangan statis (`Occluder`) dari objek dinamis. |
| **O7** | Single-Thread Initial Meshing (`sync_scene_with_draft`) | Saat membuka `.tesselstudio` besar, *greedy meshing* voxel dan triangulasi *low-poly* berjalan berurutan di *main thread*, memicu *freeze* sesaat. | Jalankan dekompresi `MessagePack + Zstd` dan triangulasi/meshing awal secara paralel di *worker pool* per grup/chunk, lalu unggah ke GPU bertahap (`<= 32 ref/frame`). |

---

## 2. Prioritas Dampak & Pemetaan Fase

- **Prioritas 1 (Interaktivitas Assembly 60+ FPS):** **O2 (GPU `Model Matrix`) + O1 (Per-Group GPU Buffer) + O4 (Cached `local_bounds`)** → memindahkan/memutar modul besar di Main Studio menjadi $O(1)$ tanpa *re-upload* vertex.
- **Prioritas 2 (Kelancaran `View Renderer` & `Spawn Character Helper`):** **O3 (Two-Level BVH / Spatial Grid) + O6 (Near+Mid Shadow Frustum)** → memastikan *wall collision*, *stair step-up*, dan *jump* berjalan mulus di 60 FPS dengan bayangan dekat yang tajam.
- **Prioritas 3 (Zero-Freeze Loading & Viewport Bersih):** **O7 (Parallel Initial Meshing + `gpu_rebuild_budget`) + O5 (Selected-Only Wireframe)** → membuka mal ribuan *node* tanpa membekukan UI.

Ditautkan ke [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md) (`Phase MF1`, `Phase MF2`, dan `Phase MF4`).
