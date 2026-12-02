# v4.1 Plan — Low-Poly Heightmap/Noise Terrain Generator & Surface-Raycast Grounding

**Status:** `COMPLETED` (2026-11-24)

## 1. Latar Belakang
Saat ini Tessel sudah mendukung pembuatan aset low-poly dan grounding terhadap bidang lantai datar (`y = floor_y`), namun:
1. Belum ada generator khusus untuk membuat **low-poly terrain / diorama** (bukit, pulau, lembah, tebing) secara cepat dari *heightmap* atau *procedural noise* (Perlin/Simplex/fBm) dengan pewarnaan otomatis berbasis elevasi/kemiringan.
2. `character_clamp_to_floor` dan `character_clamp_clip_to_floor` baru menghitung bidang datar `y = floor_y`, belum mendukung **surface-raycast grounding** agar karakter & kaki (*foot IK*) dapat menapak permukaan mesh terrain yang miring atau berkontur.

## 2. Rencana Fitur (Siap Dikerjakan Bila Disetujui)

### A. Procedural Low-Poly Heightmap / Noise Terrain Generator
- **Core (`tessel-core/src/mesh/ops.rs`)**:
  - Fungsi murni `create_terrain_mesh(width, depth, subdiv_x, subdiv_z, height_scale, seed, octaves, frequency, falloff, palette_bands)` yang menghasilkan `LowPolyMesh` low-poly berfaset (*flat-shaded* atau *smooth*) dengan UV planar dan pewarnaan palet opsional berdasarkan ketinggian/kemiringan (*water → sand → grass → rock → snow*).
  - Mendukung input `heights: Vec<f32>` (heightmap eksplisit) maupun *deterministic seeded fBm noise* tanpa dependensi eksternal berat.
- **Command Bus & MCP (`tessel-core`, `tessel-ai`)**:
  - `Command::CreateTerrainMesh` (undoable) + MCP tool **`mesh_create_terrain`** (`name`, `width`, `depth`, `subdiv_x`, `subdiv_z`, `height_scale`, `seed`, `octaves`, `frequency`, `island_falloff`, `heights` opsional, `palette_bands` opsional).

### B. Surface-Raycast Grounding (Uneven Terrain & Slope Contact)
- **Core (`tessel-core/src/character/`)**:
  - Raycast vertikal (`-Y`) dari posisi root & telapak kaki (`LeftFoot` / `RightFoot` atau joint terendah) terhadap mesh permukaan target (`surface_node_id`) menggunakan `raycast_mesh_hit`.
  - Menyesuaikan `Root.translation.y` (serta opsional *two-bone leg IK* pada `LeftThigh/LeftShin/LeftFoot` dan `RightThigh/RightShin/RightFoot`) agar kedua kaki menapak pas di permukaan miring/berkontur tanpa tembus atau melayang.
- **MCP (`tessel-ai`)**:
  - Perluas `character_clamp_to_floor` dan `character_clamp_clip_to_floor` dengan parameter opsional `surface_node_id` (dan `solve_foot_ik: bool`) untuk grounding langsung ke mesh terrain/diorama yang ada di scene.

## 3. Batasan Lingkup (Tetap Dijaga)
- Tetap berfokus pada **aset terrain low-poly / diorama / modular tile** yang diekspor ke `.glb` (bukan *open-world terrain runtime* seperti streaming LOD atau splatmap jutaan pohon milik game engine).

## 4. Keputusan Scoping (2026-11-24)
1. **Aset Terrain = project yang SAMA di Tessel (mode Low-Poly).** Potongan bukit, pulau, tebing, jalan, atau diorama arena (berbasis grid/mesh) lalu diekspor `.glb` sepenuhnya dalam ruang lingkup Tessel. Secara teknis ground/terrain low-poly sudah bisa dibuat hari ini (`Plane` / `mesh_create_raw` / `mesh_create_loft` + sculpt vertex); yang belum ada hanya generator heightmap/noise khusus (Bagian A) dan surface-raycast grounding (Bagian B).
2. **Open-World Terrain Runtime = tugas game engine.** Heightmap streaming/LOD, multi-layer splatmap, jutaan foliage instancing, navmesh, dan real-time foot IK mengikuti kontur saat berjalan adalah domain Godot/Unity/Unreal — dikerjakan di engine setelah aset `.glb` diekspor. Bukan non-goal yang ditolak, melainkan lapisan yang berbeda.
