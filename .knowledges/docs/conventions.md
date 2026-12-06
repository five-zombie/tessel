# Coordinate System, Math & Rust Coding Conventions

Dokumen ini mengunci standar matematika, sistem koordinat, dan aturan penulisan kode Rust di seluruh workspace **Tessel** agar tidak terjadi bug rotasi, mirroring, atau inkonsistensi saat berpindah mode maupun export ke game engine.

---

## 1. Sistem Koordinat & Unit (Single World Standard)

| Aspek | Standar Tessel | Alasan |
| --- | --- | --- |
| Handedness | **Right-Handed** | Sama persis dengan spesifikasi **glTF 2.0 / `.glb`**, Godot, dan Three.js |
| Up Axis | **`+Y`** | Standar glTF 2.0 |
| Forward Axis | **`+Z` Front** (wajah karakter menghadap `+Z` di glTF 2.0) | Mengikuti standar resmi glTF 2.0 (*+Z is front of asset*) |
| Lateral Axis (Character) | **Left = `+X`**, **Right = `-X`** (Right-handed rule `X × Y = Z` saat menghadap `+Z`) | Konsisten pada `biped_template`, `humanoid_template`, `AutoSkinSolver`, dan MCP |
| Face Winding | **Counter-Clockwise (CCW)** untuk front-face | Standar `wgpu` dan glTF 2.0 |
| Default Scale | **`1 voxel = 0.1 meter`** (`10 voxel = 1.0 m`) | Karakter tinggi 18–20 voxel otomatis berukuran ~1.8–2.0 meter di game engine |
| Pixel 2D Origin | Top-Left `(0, 0)` dengan `+X` ke kanan, `+Y` ke bawah | Standar editor 2D & buffer `image::RgbaImage` |
| Texture UV Origin | Top-Left `(0.0, 0.0)` ke `(1.0, 1.0)` | Sama dengan `wgpu` dan glTF 2.0 |

### Aturan Konversi Export per Engine
- **Godot 4 & Three.js**: Export langsung (`1:1`, Y-up, Right-handed, scale `1.0`).
- **Unity**: glTFast / Unity importer menangani konversi handedness otomatis dari glTF 2.0 standar; Tessel tetap mengeluarkan glTF 2.0 valid tanpa hack sumbu.
- **Unreal Engine**: Terapkan skala preset `100.0` (cm) jika pengguna memilih preset *Unreal*, atau `1.0` sesuai preferensi importer.
- **Pixel → Voxel**: Baris `y = 0` pada Pixel 2D (atas) dipetakan ke `voxel.y = height - 1` (atas di 3D) agar sprite tidak terbalik vertikal.

---

## 2. Rust Engineering & Coding Rules

1. **Zero `unwrap()` / `expect()` di Production Path**:
   - Semua fungsi di `tessel-core`, `tessel-io`, `tessel-ai`, dan `tessel-app` wajib mengembalikan `Result<T, E>` menggunakan `thiserror` (untuk library crates) atau `anyhow` (hanya di top-level binary startup).
   - `unwrap()` hanya diizinkan di dalam `#[cfg(test)]`.
2. **Headless Purity di `tessel-core`**:
   - Dilarang mengimpor `wgpu`, `winit`, `egui`, `tokio`, atau `reqwest` di `tessel-core`.
   - Semua state mutasi wajib melalui `Command` agar UI, Direct AI, dan MCP otomatis deterministik dan *undoable*.
3. **Alokasi Memori di Render Loop**:
   - Dilarang melakukan alokasi `Vec` atau `HashMap` baru setiap frame di `tessel-render` untuk data statis. Gunakan buffer reuse dan update GPU hanya saat `DirtyFlags` aktif.
4. **Determinisme & Pengujian**:
   - Hindari iterasi `HashMap` untuk urutan output serialisasi (`.glb`, `.obj`, `.tessel`). Gunakan `BTreeMap` atau urutkan key terlebih dahulu agar hasil export byte-for-byte deterministik.
5. **Linter & Formatting Wajib**:
   - `cargo fmt --check` dan `cargo clippy --workspace --all-targets -- -D warnings` wajib bersih sebelum merge.

---

## 3. Anchoring Object Type Architecture (Unit → Sub-Unit → Nano-Unit) & Strict SRP

Untuk menjaga codebase Rust tetap mudah ditelusuri, aman dimodifikasi, bebas boilerplate, dan tidak pernah *trashing* file lama saat fitur bertambah, seluruh modul domain **wajib** mengikuti pola **Anchoring Object Type** dan **Single Responsibility Principle (SRP)**.

### 3.1 Hierarki Tipe (3 Lapisan + Root Anchor)
1. **Nano-Unit (Atom Data — Value Object)**
   - Menggunakan Rust **Newtype** (`struct NodeId(u64);`, `struct PaletteIndex(u8);`, `struct VoxelCoord(IVec3);`, `struct PixelCoord(UVec2);`).
   - **SRP**: Hanya menyimpan 1 nilai atomik + aturan validasi/konversi lokalnya. Tidak memiliki referensi ke scene, UI, atau I/O.
   - Menggunakan `#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]` untuk zero boilerplate.
2. **Sub-Unit (Komponen Internal)**
   - Contoh: `VoxelChunk` (`16×16×16`), `PixelLayer`, `Bone`, `PaletteEntry`.
   - **SRP**: Mengelola struktur penyimpanan dan operasi lokalnya sendiri (`get`/`set`). Tidak mengetahui keberadaan modul lain.
3. **Unit (Anchor Object — Pintu Masuk Domain)**
   - Contoh: `VoxelVolume`, `PixelCanvas`, `LowPolyMesh`, `CharacterRig`.
   - **SRP**: Menjangkarkan kumpulan Sub-Unit dan menjaga *invariants* domain (mis. `dirty_chunks`, validasi bounds).
   - Semua Unit diikat ke **Root Anchor** tunggal (`SceneState`) melalui `NodeId`.

### 3.2 Aturan Layout Modul (1 File = 1 Tanggung Jawab)
Setiap domain di `tessel-core` dipecah berdasarkan peran, bukan ditumpuk di satu file besar:

```text
tessel-core/src/<domain>/
├── mod.rs        # Pintu publik Anchor (re-export minimal & bersih)
├── nano.rs       # Nano-Units (Newtypes, koordinat, ID, bounds)
├── <sub_unit>.rs # Sub-Unit terisolasi (mis. chunk.rs, layer.rs, bone.rs)
├── <unit>.rs     # Unit Anchor utama (mis. volume.rs, canvas.rs, mesh.rs, rig.rs)
├── ops.rs        # Pure transforms / algoritma (mis. mesher.rs, converter.rs)
└── commands.rs   # Mutasi state + Undo delta terisolasi
```

### 3.3 Aturan Ekstensi Tanpa Menyentuh Sumber Asli (Trait Anchoring)
- **Komposisi > Inheritance**: Gunakan `struct` untuk data dan `trait` untuk kontrak perilaku.
- **Ekstensi Lintas Crate**: Penambahan kapabilitas baru (rendering di `tessel-render`, serialisasi `.glb`/`.vox` di `tessel-io`, atau tool schema di `tessel-ai`) dilakukan dengan mengimplementasikan `trait` atau adapter di crate masing-masing—**bukan** dengan menambah method/dependensi ke Unit Anchor di `tessel-core`.
- **Single-Change Blast Radius**: Mengubah algoritma di `ops.rs` atau menambah command di `commands.rs` tidak boleh mengharuskan perubahan pada `nano.rs` atau `<sub_unit>.rs`.

