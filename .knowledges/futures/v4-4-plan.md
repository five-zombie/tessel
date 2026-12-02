# v4.4 Plan — Smart Material Lite (`mesh_fill_smart_material`)

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Sesuai urutan prioritas nilai-per-biaya pada [`texturing-interop-strategy.md`](./texturing-interop-strategy.md), item #3 pasca-v4.3 adalah **Smart Material Lite** sebagai varian prosedural `mesh_fill_*`:
- Dengan peta **AO** dan **Curvature** deterministik dari v4.2 (`bake_mesh_maps`), Tessel dapat langsung menghasilkan tekstur PBR bergaya *hand-painted / worn* (warna dasar + *edge wear* pada sudut cembung + *cavity dirt* pada cekungan/oklusi + *subtle AO darkening*) dalam 1 perintah tanpa mesin node material yang rumit.

## 2. Rencana Implementasi

### A. Core Pure Generator (`crates/tessel-core/src/mesh/smart_material.rs`)
- **Konfigurasi (`SmartMaterialParams`)**:
  - `base_color: Rgba8`, `edge_wear_color: Rgba8`, `cavity_dirt_color: Rgba8`
  - `edge_strength`, `edge_threshold`, `cavity_strength`, `cavity_threshold`, `ao_darken`
  - `resolution`, `samples`, `dilation_px`
- **Algoritma (`generate_smart_material_texture`)**:
  - Memanggil `bake_mesh_maps(mesh, ...)` untuk membakar `[BakeMapKind::Ao, BakeMapKind::Curvature]`.
  - Memadukan per-texel: warna dasar → *cavity dirt* (dari AO rendah + kurvatur cekung) → *edge wear* (dari kurvatur cembung di atas `edge_threshold`) → *AO darken*.
  - Mengembalikan `(albedo_texture: MeshTexture, baked_ao: Option<MeshTexture>)`.

### B. MCP Tool (`crates/tessel-ai/src/tools.rs`, `translator.rs`)
- Tambah MCP tool **`mesh_fill_smart_material`**:
  - Parameter: `node_id`, `base_palette_index` (opsional, default warna material wajah pertama), `edge_palette_index` (opsional, default highlight otomatis dari base), `cavity_palette_index` (opsional, default grime gelap otomatis dari base), `edge_strength`, `edge_threshold`, `cavity_strength`, `cavity_threshold`, `ao_darken`, `resolution`, `samples`, `dilation_px`, `attach_ao` (default `true`).
  - Memakai `Command::SetMeshTexture` (dan `Command::SetMeshAoMap` dalam satu `Command::Transaction` bila `attach_ao: true`) agar 1x Undo mengembalikan state secara atomik.

## 3. Verifikasi
- Unit test `tessel-core`: determinisme, *edge wear* muncul kuat di puncak ridge cembung, *cavity dirt* muncul di sudut cekung L-corner.
- Unit test `tessel-ai`: `mesh_fill_smart_material` membuat tekstur, memasang `ao_map`, dan undo atomik.
- Quality Gate penuh: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
