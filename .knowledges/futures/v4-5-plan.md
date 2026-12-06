# v4.5 Plan — Non-Destructive Paint Layers (`mesh_layer_*`)

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Sesuai urutan prioritas nilai-per-biaya pada [`texturing-interop-strategy.md`](./texturing-interop-strategy.md), item #4 pasca-v4.4 adalah **Non-Destructive Paint Layers** (base + N layer + opacity):
- Sebelumnya semua perintah lukis (`mesh_paint_spot`, `mesh_paint_line`, `mesh_paint_rect`, `mesh_fill_texture`) langsung menimpa `LowPolyMesh::texture` secara destruktif.
- Dengan tumpukan layer non-destruktif yang otomatis dikompositkan ke `LowPolyMesh::texture`, pengguna dan agen AI dapat memisahkan lapisan warna dasar, decal, kotoran, atau *wear* dengan kontrol `visible` & `opacity` tanpa mengubah shader viewport maupun pipeline ekspor `.glb`.

## 2. Rencana Implementasi

### A. Core Paint Layer Stack (`crates/tessel-core/src/mesh/layer.rs`, `lowpoly.rs`)
- **Sub-Unit (`MeshPaintLayer`)**: `id: u32`, `name: String`, `visible: bool`, `opacity: f32` (`0.0..=1.0`), `texture: MeshTexture`.
- **Kompositing Deterministik (`composite_paint_layers`)**:
  - Porter-Duff *source-over* alpha compositing dari bawah ke atas dengan bobot `layer.opacity`, melewati layer yang `visible == false` atau `opacity <= 0.0`.
- **Integrasi `LowPolyMesh`**:
  - Tambah `#[serde(default)] pub paint_layers: Vec<MeshPaintLayer>` dan `#[serde(default)] pub active_paint_layer: Option<u32>`.
  - Helper `recomposite_paint_layers(&mut self)` menjaga `mesh.texture` selalu sinkron dengan tumpukan layer.

### B. Command Bus (`crates/tessel-core/src/command/bus.rs`)
- `Command::AddMeshPaintLayer` (otomatis mempromosikan `mesh.texture` lama menjadi layer `"Base"` bila stack masih kosong, lalu menambah layer baru dan mengaktifkannya).
- `Command::SetMeshPaintLayer` (ubah `name`, `visible`, `opacity`, atau `set_active`, lalu rekomposit).
- `Command::DeleteMeshPaintLayer` (hapus layer & rekomposit).
- Perintah lukis (`PaintMeshTexture`, `PaintMeshLine`, `PaintMeshRect`, `PaintMeshSpot3D`, `FillMeshTexture`) otomatis melukis ke layer aktif dan merekomposit bila `paint_layers` tidak kosong, dengan undo/redo penuh (`UndoDelta::RestoreMeshPaintLayers` & `UndoDelta::RestoreMeshPaintLayerPixels`).

### C. MCP Tools (`crates/tessel-ai/src/tools.rs`, `translator.rs`)
- `mesh_layer_add`: tambah layer baru (transparan atau warna palet) dan jadikan aktif.
- `mesh_layer_set`: atur `visible`, `opacity`, `name`, dan `active`.
- `mesh_layer_delete`: hapus layer berdasarkan `layer_id`.
- `mesh_layer_list`: tampilkan daftar layer, status aktif, visibilitas, dan opasitas.

## 3. Verifikasi
- Unit test `tessel-core`: kompositing 2+ layer dengan opacity 50%, toggle visibility, penghapusan layer, dan undo/redo.
- Unit test `tessel-ai`: alur lengkap `mesh_layer_add` → `mesh_paint_spot` pada layer atas → `mesh_layer_set` (opacity/visibility) → `mesh_layer_list` → `mesh_layer_delete` → undo.
- Quality Gate penuh: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
