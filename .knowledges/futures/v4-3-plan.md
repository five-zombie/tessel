# v4.3 Plan — Paint Across Seams & Visibility-Checked 3D Brush

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Sesuai urutan prioritas nilai-per-biaya pada [`texturing-interop-strategy.md`](./texturing-interop-strategy.md), item #2 pasca-v4.2 adalah **Paint Across Seams** dengan **camera visibility check**:
- Sebelumnya `mesh_paint_spot` memetakan titik 3D ke 1 koordinat UV (`box_atlas_uv`) lalu menggambar cakram 2D (`MeshTexture::paint_disc`). Saat kuas menyentuh tepi pulau UV (seam), sapuan terputus atau bocor ke pulau UV lain.
- Selain itu, kuas berbasis jarak 3D tanpa uji visibilitas kamera dapat menembus sisi belakang atau permukaan yang terhalang geometri di depannya.

## 2. Rencana Implementasi

### A. Core 3D Seam-Aware Brush (`crates/tessel-core/src/mesh/paint.rs`)
- **Konfigurasi**: `PaintSpot3DParams { center: Vec3, radius: f32, color: Rgba8, brush_normal: Option<Vec3>, camera_pos: Option<Vec3> }`.
- **Algoritma (`paint_mesh_spot_3d`)**:
  - Triangulasi `LowPolyMesh::to_triangulated_flat()` dan hitung AABB per segitiga.
  - Saring segitiga yang AABB-nya beririsan dengan bola kuas `[center - radius, center + radius]` (dan menghadap `brush_normal` bila disediakan).
  - Rasterisasi texel UV di setiap segitiga kandidat, interpolasi posisi 3D `pos`, lalu uji `(pos - center).length_squared() <= radius^2` sehingga sapuan melintasi batas seam antar-pulau UV secara mulus.
  - **Camera Visibility Check**: bila `camera_pos` diberikan, setiap texel wajib menghadap kamera (`geo_normal.dot(to_cam) > 0`) dan bebas halangan sinar (`pos + geo_normal * bias -> camera_pos`) terhadap segitiga lain sehingga sapuan tidak pernah bocor ke bagian belakang/teroklusi model.
  - Mengembalikan `Vec<(usize, [u8; 4])>` untuk undo/redo ringan via `UndoDelta::RestoreMeshTexturePixels`.

### B. Command Bus & MCP (`tessel-core`, `tessel-ai`)
- Tambah `Command::PaintMeshSpot3D` di `crates/tessel-core/src/command/bus.rs`.
- Perluas MCP tool **`mesh_paint_spot`** dengan parameter opsional:
  - `across_seams: bool` (otomatis aktif bila `radius_world` atau `camera_pos` diberikan; default `false` agar kompatibel 100% dengan pemanggil 2D UV lama)
  - `radius_world: number` (radius kuas 3D dalam satuan lokal mesh; auto-skala dari `radius_px` bila tidak diisi)
  - `camera_pos: [x, y, z]` (posisi kamera untuk *occlusion & back-face culling*, ditransformasikan ke ruang lokal mesh).

## 3. Verifikasi
- Unit test `tessel-core`: sapuan di tepi kubus melintasi seam UV ke 2 wajah bersebelahan; `camera_pos` memblokir cat pada plat belakang yang teroklusi; `brush_normal` memblokir tembus sisi belakang dinding tipis.
- Unit test `tessel-ai`: `mesh_paint_spot` dengan `across_seams`, `camera_pos`, `mirror_x`, dan undo/redo via MCP translator.
- Quality Gate penuh: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
