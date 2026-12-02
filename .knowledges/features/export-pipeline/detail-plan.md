# Detail Plan — Export Pipeline

## 1. Arsitektur Crate `tessel-io`

```text
tessel-io/src/
├── lib.rs              # ExportRequest, ExportPreset, ExportReport
├── gltf_export.rs      # Builder glTF 2.0 / GLB (JSON chunk + BIN chunk)
├── obj_export.rs       # Writer .obj + .mtl
├── stl_export.rs       # Binary STL writer
├── vox_io.rs           # Reader & Writer .vox (MagicaVoxel)
├── sprite_export.rs    # PNG single, sprite sheet packer, GIF encoder, JSON metadata
└── project_io.rs       # Save/Load .tessel (ZIP + versioned manifest JSON + binary blobs)
```

## 2. Detail Implementasi `.glb` (glTF 2.0 Binary)
1. **Mesh Normalization**:
   - Mengumpulkan seluruh node visible dari `SceneState` (otomatis menjalankan greedy meshing jika sumbernya `VoxelVolume`).
   - Mengonversi quad ke triangle, menerapkan transform skala/sumbu sesuai `ExportPreset`.
2. **Material & Warna**:
   - Menghasilkan 1 tekstur palet kecil (`256×1` PNG embedded di buffer `.glb`) dengan UV sampling *nearest-neighbor* agar seluruh mesh menggunakan **1 draw call / 1 material** di game engine.
   - Mendukung opsi fallback ke `COLOR_0` vertex colors.
3. **Skeleton & Animasi**:
   - Menyusun `skins` (`inverseBindMatrices` dihitung dari rest pose bone), atribut vertex `JOINTS_0` (`u16x4`) dan `WEIGHTS_0` (`f32x4`).
   - Menyusun `animations` dengan sampler keyframe (`translation`, `rotation`, `scale`) langsung dari `AnimationClip`.
4. **GLB Framing**:
   - Menulis header 12-byte (`glTF`, version `2`, total length), JSON chunk (4-byte aligned padding `0x20`), dan BIN chunk (4-byte aligned padding `0x00`).

## 3. Pengujian & Verifikasi (`cargo test -p tessel-io`)
- Test roundtrip `.tessel` (save → load menghasilkan state identik).
- Test `.glb` parser check: hasil byte `.glb` dibaca ulang menggunakan crate `gltf` untuk memastikan struktur node, accessor min/max, buffer alignment, dan animasi valid 100%.
- Test `.png` & `.gif` export: verifikasi dimensi sprite sheet dan jumlah frame sesuai `PixelCanvas`.
