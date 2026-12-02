# Testing, Verification & Benchmark Strategy

Dokumen ini menetapkan standar pengujian otomatis dan pengukuran performa di seluruh workspace **Tessel** agar kualitas tetap terjaga sesuai aturan `GEMINI.md` dan target rilis v1.0.

---

## 1. Piramida Pengujian per Crate

| Crate | Fokus Pengujian | Perintah |
| --- | --- | --- |
| **`tessel-core`** | Pure logic: Nano/Sub-Unit/Unit invariants, Undo/Redo roundtrip setiap `Command`, Greedy Meshing correctness, DDA raycast, konversi lintas mode | `cargo test -p tessel-core` |
| **`tessel-io`** | Export `.glb`/`.gltf` (parse-back validation), `.obj`, `.stl`, `.vox`, `.png`/`.gif`, dan roundtrip save/load `.tessel` + schema migration | `cargo test -p tessel-io` |
| **`tessel-ai`** | Tool schema validity, bounds/quota rejection, path traversal guard pada `project_export`, dan integration test JSON-RPC MCP | `cargo test -p tessel-ai` |
| **`tessel-render`** | Shader WGSL compile check (`naga`), camera math, frustum/ray math (headless, tanpa butuh display server di CI) | `cargo test -p tessel-render` |
| **`tessel-app`** | UI smoke tests (Inspector, Export Dialog, Command Palette, Timeline, Status Bar, Viewport brackets, Shortcuts, Window Title) | `cargo test -p tessel-app` |
| **Workspace Gate (v3.2: 132 tests)** | Format + Clippy strict + Seluruh unit & integration test (`core` 53, `ai` 36, `app` 23, `io` 18, `render` 2) | `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` |

---

## 2. Tes Invariant Wajib (Zero Regression)

1. **Command Undo/Redo Roundtrip**:
   - Setiap implementasi `Command` baru **wajib** memiliki test yang membuktikan: `state_before == apply -> undo`, dan `state_after == apply -> undo -> redo`.
2. **Greedy Meshing Minimality & Winding**:
   - Kubus solid `16×16×16` dengan 1 warna menghasilkan tepat **6 quad (12 triangle)** dengan normal menghadap luar (CCW).
   - Perubahan 1 voxel hanya menandai chunk bersangkutan (dan tetangga jika di koordinat tepi `0` atau `15`) sebagai *dirty*.
3. **glTF 2.0 / `.glb` Structural Validation**:
   - Setiap test export `.glb` wajib membaca balik buffer hasil dengan parser `gltf::Gltf::from_slice`, memverifikasi:
     - Header GLB dan alignment 4-byte chunk JSON & BIN valid.
     - Semua `accessor` memiliki `min`/`max` akurat dan tidak ada indeks out-of-bounds.
     - Node hierarchy, material palet, dan animation channel sesuai `SceneState`.
4. **MCP Security & Error Contract Tests**:
   - Koordinat voxel di luar `±256` mengembalikan `OUT_OF_BOUNDS`.
   - Batch > `50_000` voxel mengembalikan `BATCH_LIMIT_EXCEEDED`.
   - Filename `../../etc/passwd` pada `project_export` ditolak dengan `EXPORT_PATH_DENIED`.

---

## 3. Target Benchmark (`criterion` di `tessel-core`)
Jalankan `cargo bench -p tessel-core` sebelum release milestone untuk mencegah regresi performa:

| Operasi | Target Anggaran Waktu |
| --- | --- |
| Greedy mesh 1 chunk (`16×16×16`, checkerboard worst-case) | `< 0.5 ms` |
| Greedy mesh model karakter penuh (`64×64×64`, ~30k voxel) | `< 4.0 ms` |
| 3D DDA Raycast picking (jarak 256 voxel) | `< 5 µs` |
| Export `.glb` karakter beranimasi (~5.000 triangle) | `< 50 ms` |
