# v4.2 Plan — CPU Map Baking (`mesh_bake_maps`: AO, Curvature, Thickness)

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Sesuai urutan prioritas nilai-per-biaya pada [`texturing-interop-strategy.md`](./texturing-interop-strategy.md), item #1 pasca-v4.1 adalah **CPU Map Baking** (`mesh_bake_maps`) untuk menghasilkan peta tekstur **Ambient Occlusion (AO)**, **Curvature**, dan **Thickness** secara deterministik dari geometri `LowPolyMesh`.

Versi CPU dikerjakan terlebih dahulu agar:
1. Langsung fungsional di lingkungan headless/CLI/MCP tanpa ketergantungan GPU compute pipeline lintas driver.
2. Menjadi *deterministic test oracle* jika kelak GPU baking dibuka dari status pending.
3. Menyediakan slot `ao_map` pada `LowPolyMesh` beserta ekspor `occlusionTexture` di glTF 2.0 (`.glb`) untuk Godot/Unity/Unreal.

## 2. Rencana Implementasi

### A. Core Pure CPU Baker (`crates/tessel-core/src/mesh/bake.rs`)
- **Nano-Unit / Konfigurasi**:
  - `BakeMapKind` (`Ao`, `Curvature`, `Thickness`)
  - `BakeParams` (`resolution: u32`, `samples: u32`, `max_distance: f32`, `bias: f32`, `dilation_px: u32`, `maps: Vec<BakeMapKind>`)
  - `BakedMaps` (`ao`, `curvature`, `thickness: Option<MeshTexture>`, `covered_texels: usize`)
- **Algoritma Deterministik**:
  - **Triangulasi & AABB Acceleration**: memakai `LowPolyMesh::to_triangulated_flat()` dengan AABB per-segitiga + Möller–Trumbore ray-triangle intersection.
  - **Ambient Occlusion (AO)**: rasterisasi UV texel per segitiga, menembakkan `samples` sinar kosinus-berbobot (hemisphere Fibonacci deterministik) di sekitar normal luar `n` dari `p + geo_n * bias` hingga `max_distance`.
  - **Curvature**: menghitung kurvatur rata-rata per-vertex dari tetangga edge terhadap normal halus vertex, dinormalisasi ke `[0, 1]` (`0.5` = datar, `>0.5` = cembung/ridge, `<0.5` = cekung/cavity), lalu diinterpolasi barycentric ke texel UV.
  - **Thickness**: menembakkan `samples` sinar hemisphere ke arah dalam (`-n`) dari `p - geo_n * bias` untuk mengukur jarak tembus rata-rata ternormalisasi terhadap `max_distance`.
  - **UV Border Dilation**: *edge padding* iteratif `dilation_px` piksel agar tepi pulau UV bebas artefak seam saat mipmapping.

### B. Mesh Slot, Command Bus & glTF 2.0 Export (`tessel-core`, `tessel-io`)
- Tambahkan `ao_map: Option<MeshTexture>` (`#[serde(default)]`) pada `LowPolyMesh` + `Command::SetMeshAoMap` + `UndoDelta::RestoreMeshAoMap` (undo/redo penuh).
- Tambahkan `export_mesh_texture_png_bytes(&MeshTexture)` di `tessel-io` untuk menulis hasil bake ke PNG.
- Ekspor `occlusionTexture` pada `crates/tessel-io/src/gltf.rs` (memakai `TEXCOORD_0` jika mesh punya base texture, atau `TEXCOORD_1` jika mesh memakai palette UV).

### C. MCP Tool (`crates/tessel-ai/src/tools.rs`, `translator.rs`)
- Tambah MCP tool **`mesh_bake_maps`** dengan parameter:
  - `node_id` (opsional, default mesh aktif)
  - `maps` (opsional, array `"ao" | "curvature" | "thickness"`, default ketiganya)
  - `resolution` (`16..=1024`, default `256`)
  - `samples` (`4..=64`, default `16`)
  - `max_distance` (opsional, default otomatis dari diagonal bounding box)
  - `dilation_px` (`0..=16`, default `4`)
  - `output_prefix` (opsional, menulis `<prefix>_ao.png`, `<prefix>_curvature.png`, `<prefix>_thickness.png` di dalam sandbox `allowed_export_dir`)
  - `attach_ao` (opsional bool, default `true` saat `"ao"` di-bake untuk memasang `ao_map` via `Command::SetMeshAoMap`).

## 3. Verifikasi
- Unit test `tessel-core`: determinisme bake, AO lebih gelap di cekungan/L-corner dibanding bidang datar, curvature membedakan ridge cembung vs cavity cekung, thickness membedakan objek tipis vs tebal, serta UV dilation & error pada mesh kosong.
- Unit test `tessel-io`: ekspor `.glb` dengan `ao_map` menghasilkan `occlusionTexture` valid.
- Unit test `tessel-ai`: eksekusi `mesh_bake_maps` via MCP translator (attach AO + undo + tulis PNG aman di sandbox).
- Quality Gate penuh: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
