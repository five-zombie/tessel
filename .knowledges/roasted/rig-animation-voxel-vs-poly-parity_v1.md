# Roast: Rig & Animation — Voxel vs Poly Separation & Parity (`v1`)

Audit pemisahan dan kesesuaian fitur **Rig & Animation** saat diterapkan pada domain **Voxel** vs **Poly** (`low-poly` .. `mid-high-poly`) per `2026-12-14`.

---

## Ringkasan Klasifikasi

| ID | Area | Ringkasan | Severity | Class |
| --- | --- | --- | --- | --- |
| `RV-01` | Core / Render (`tessel-core`, `tessel-render`) | `VoxelVolume` otomatis memakai smooth GPU vertex skinning (`AutoSkinSolver`) yang membuat kubus voxel melar/terdistorsi alih-alih rigid segment binding sebagai default | `P2` | `DEBT` |
| `RV-02` | Core / GUI (`tessel-core`, `tessel-app`) | Domain Voxel Rig belum memiliki *Per-Voxel/Region Bone Assignment*, *Auto-Split Part*, maupun *Voxel Flipbook / Frame-Swap Animation* | `P2` | `CEILING` |
| `RV-03` | GUI (`tessel-app`) | `Skinned by Rig` di Inspector & daftar rig target tetap menyertakan `VoxelVolume` tanpa membedakan workflow rigid voxel vs smooth mesh skinning | `P2` | `DEBT` |
| `RV-04` | Core / GUI (`tessel-core`, `tessel-app`) | Rig/Skinning pada Poly belum dibedakan per tier (`low-poly` hard/rigid skinning vs `low-mid-poly`..`mid-high-poly` smooth 4-bone, Weight Paint lengkap, Morph Targets, & Cloth) | `P2` | `CEILING` |

---

## Detail Temuan

### 1. `RV-01` — Smooth GPU Vertex Skinning Jadi Default untuk `VoxelVolume`
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-render/src/viewport.rs:2025-2055`
  - `crates/tessel-core/src/character/skin.rs:489-505`
  - `crates/tessel-core/src/character/rig.rs:582-584`
  - `crates/tessel-io/src/gltf/writer.rs:566`
- **Temuan**:
  `VoxelVolume` otomatis ikut di-skin (`should_skin_node` bernilai `true` kecuali dimasukkan ke `unrigged_nodes`) menggunakan greedy-mesh + `AutoSkinSolver` di GPU. Untuk aset voxel, deformasi vertex mulus sering merusak siluet kubus blocky; seharusnya default untuk Voxel adalah *Rigid Segment Binding* (`bind_node`) per bagian tubuh, sementara vertex skinning bersifat opsional/setelah konversi ke `LowPolyMesh`.

### 2. `RV-02` — Kekosongan Fitur Rig & Animasi Khas Voxel
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-core/src/voxel/`
  - `crates/tessel-core/src/character/`
- **Temuan**:
  - Tidak ada fitur *Per-Voxel / Per-Region Bone Assignment* atau auto-split 1 `VoxelVolume` utuh menjadi part-part rigid per bone.
  - Tidak ada *Voxel Flipbook / Frame-Swap Animation* (animasi ganti frame volume untuk efek atau karakter voxel bergaya stop-motion), tidak seperti `PixelCanvas` yang mendukung multi-frame.

### 3. `RV-03` — Tidak Ada Pemisahan Target Skinning Voxel vs Poly di GUI
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector.rs:1284-1287, 3459-3475`
  - `crates/tessel-app/src/ui/toolbar.rs:981`
- **Temuan**:
  *Weight Paint* di `toolbar.rs` terkunci hanya untuk `LowPolyMesh` (`active_lowpoly_node`), tetapi `inspector.rs` tetap menampilkan checkbox `"Skinned by Rig"` untuk `VoxelVolume` maupun `LowPolyMesh` tanpa indikasi bahwa `VoxelVolume` tidak mendukung custom vertex weight maupun morph targets.

### 4. `RV-04` — Rig & Skinning Poly Belum Dibedakan per Tier (`low-poly` .. `mid-high-poly`)
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-app/src/ui/toolbar.rs:981-1035`
  - `crates/tessel-app/src/ui/inspector_s5.rs`
- **Temuan**:
  - Tier `low-poly` (10k) idealnya berfokus pada *Rigid Bone Binding*, *Hard-Weight Skinning* (1–2 bone), dan interpolasi `Step`/`Linear`, serta membatasi cloth bone grid berat.
  - Tier `low-mid-poly` (30k) hingga `mid-high-poly` (250k) membutuhkan *Weight Paint* lengkap (*Mirror X Weight*, *Smooth*, *Normalize*), *Morph Targets / Facial Blend Shapes* di timeline, *Cloth & Spring Bones*, serta *IK Drag* langsung di viewport.
