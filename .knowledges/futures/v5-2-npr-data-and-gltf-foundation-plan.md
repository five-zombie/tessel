# v5.2 Plan — NPR / Sumi-e Data & glTF 2.0 Foundation (Core + IO)

**Status:** `COMPLETED` (2026-11-25) — Implemented `AlphaMode`, `unlit` (`KHR_materials_unlit`), `vertex_colors` (`COLOR_0`), `crease_edges`, `proxy_normals`, `compute_smooth_outline_normals`, `validate_mesh_topology`, painted UV gutter dilation on glTF export, and MCP tools `mesh_set_vertex_colors`/`mesh_set_crease_edges`/`mesh_validate_topology`.

## 1. Latar Belakang & Batasan yang Diselesaikan
Membangun seluruh fondasi data, validasi topologi, dan paritas ekspor glTF 2.0 yang disyaratkan pada [`docs/known-limitations.md`](../docs/known-limitations.md) (Bagian 4 #1, #2, #5, #6, #11, #13, #15, #16, #17) **sebelum** menulis shader preview NPR di `tessel-render`.

## 2. Proses & Rencana Implementasi
1. **Vertex Attributes & Smooth Outline Normals (`tessel-core/src/mesh/`)**:
   - Tambah kanal `vertex_colors: BTreeMap<usize, [f32; 4]>` (`COLOR_0` glTF: R = outline weight, G = shadow bias, B = ink density, A = cavity/curvature) + command lukis/bake `COLOR_0`.
   - Tambah komputasi **Baked Smooth Outline Normal** (rata-rata normal per posisi vertex, mengabaikan hard-edge/UV split) + dukungan **Proxy/Transferred Normal** untuk area wajah.
   - Tambah penandaan eksplisit *ink crease edges* pada `LowPolyMesh`.
2. **Material Alpha Modes & Unlit (`MeshMaterial`, `tessel-io/src/gltf.rs`)**:
   - Tambah `alpha_mode: AlphaMode` (`Opaque`, `Mask { cutoff }`, `Blend`) dan `unlit: bool` (`KHR_materials_unlit`) pada `MeshMaterial` dengan ekspor glTF 2.0 1:1.
3. **Mesh Hygiene, Texel Density & Painted UV Dilation**:
   - Tambah validator topologi (`mesh_validate_topology`: deteksi *sliver triangles*, *degenerate normals*, *non-manifold edges*, dan *non-uniform bone scale*).
   - Tambah *uniform texel density check* dan otomatis UV gutter dilation untuk `MeshTexture` hasil lukisan saat ekspor `.glb`.
4. **Skinned Outline Normal Convention**:
   - Pastikan skinning pipeline memutar smooth outline normal mengikuti matriks tulang tanpa distorsi *non-uniform scale*.

## 3. Kriteria Selesai
- Semua atribut NPR (`COLOR_0`, `alphaMode`, `KHR_materials_unlit`, smooth outline normal) teruji round-trip `.tessel` & valid di ekspor `.glb`.
- Validator topologi & UV dilation teruji di `tessel-core` dan `tessel-io`.
- Quality Gate penuh lulus.
