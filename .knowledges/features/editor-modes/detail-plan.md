# Detail Plan — Editor Modes

## 1. Struktur Data Inti (`tessel-core`)

### Pixel (`pixel.rs`)
- `PixelCanvas { width: u32, height: u32, frames: Vec<PixelFrame>, active_frame: usize }`
- `PixelLayer { id: LayerId, name: String, visible: bool, opacity: f32, pixels: Vec<Option<PaletteIndex>> }`
- Menggunakan `PaletteIndex (u8)` agar perubahan warna di palet bisa opsional langsung memperbarui sprite (*indexed color workflow*).

### Voxel (`voxel.rs`)
- `ChunkCoord = IVec3`, ukuran chunk tetap `16 × 16 × 16` (`4096` byte per chunk dengan `u8`, `0` = kosong).
- `VoxelVolume { chunks: HashMap<ChunkCoord, Chunk>, dirty_chunks: HashSet<ChunkCoord> }`.
- **Greedy Meshing (`mesher.rs`)**:
  - Menggabungkan face voxel bertetangga dengan `PaletteIndex` dan kondisi *Ambient Occlusion (AO)* yang sama menjadi quad besar.
  - Hanya memproses ulang `dirty_chunks` (plus tetangga jika voxel di tepi chunk berubah) agar editing 60 FPS stabil.
- **Raycast Picking**: Algoritma 3D DDA (*Amanatides & Woo*) untuk mengembalikan `(hit_voxel, hit_normal)` dalam hitungan mikrodetik.

### Low-Poly (`mesh.rs`)
- `LowPolyMesh`: menyimpan `vertices: Vec<Vec3>`, `faces: Vec<Face>` (mendukung quad & triangle, ditriangulasi saat render/export), `face_materials: Vec<PaletteIndex>`.
- Operasi mesh (`extrude_faces`, `inset_faces`, `bevel_edges`, `weld_vertices`) bersifat pure function yang menghasilkan delta `Command` untuk undo/redo.
- **Voxel → Low-Poly Converter**: Mengambil hasil greedy mesh, menyatukan vertex berhimpit (*weld* berdasarkan epsilon), dan menyimpan quad face agar langsung enak diedit di Low-Poly mode.

### Character (`rig.rs`)
- `Skeleton { bones: Vec<Bone> }` dimana `Bone { id, name, parent: Option<BoneId>, rest_local: Transform, pose_local: Transform }`.
- `SkinBinding`:
  - **Rigid Part Binding** (default untuk Voxel/Low-Poly karakter modular): 1 node/part terikat penuh ke 1 `BoneId` (cepat, bebas distorsi aneh).
  - **Weighted Skinning**: hingga 4 `(BoneId, weight)` per vertex untuk mesh menyatu.
- `AnimationClip`: track per `BoneId` dengan interpolasi linear (translation/scale) dan SLERP (rotation).

## 2. Strategi Pengujian (`cargo test -p tessel-core`)
- Unit test greedy meshing: verifikasi jumlah quad berkurang drastis untuk kubus solid `16x16x16` (tepat 6 quad = 12 triangle).
- Unit test undo/redo roundtrip: state sebelum `apply` == state setelah `apply` + `undo` untuk setiap command di semua 4 mode.
- Unit test konversi: Pixel → Voxel mempertahankan dimensi & warna; Voxel → Low-Poly tidak menghasilkan *degenerate triangles*.
