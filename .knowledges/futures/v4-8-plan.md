# v4.8 Plan — Docs Sync & P1/P2 Audit Hardening

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Menindaklanjuti audit 3 arah pasca-v4.7 (Docs Consistency, Rust Reliability, Security & Architecture), v4.8 menutup seluruh temuan **P1 dan P2** sebelum commit rilis.

## 2. Daftar Perbaikan

### A. Docs & MCP Instructions Sync
- Perbarui `tini-plan.md`, `texturing-interop-strategy.md`, `known-limitations.md`, `futures/README.md`, dan `map.json` (termasuk section `roasted/`).
- Sinkronkan `MCP_SERVER_INSTRUCTIONS` dan prompt skills di `crates/tessel-ai/src/mcp/mod.rs` agar seluruh fitur v4.1–v4.7 (`mesh_create_terrain`, surface-raycast grounding, `mesh_bake_maps`, `mesh_paint_spot` `across_seams`/`camera_pos`, `mesh_fill_smart_material`, `mesh_layer_*`, TGA/TIFF/EXR, `tessel batch`) terdokumentasi ke agen AI.

### B. Rust Reliability Hardening (`tessel-core`)
- Hapus `.expect("exactly one")` di `Command::ClearMeshTexture` (`bus.rs`).
- Sinkronkan `SetMeshTexture` & `ClearMeshTexture` dengan `paint_layers` (simpan & bersihkan `paint_layers` saat tekstur utama ditimpa/dihapus, dengan restore penuh saat undo).
- Guard `is_finite()` pada `MeshPaintLayer::new`, `AddMeshPaintLayer`, `SmartMaterialParams`, `bake_mesh_maps` (UV & work budget), dan `paint_mesh_spot_3d` (UV & `camera_pos`).
- Terapkan batas `MAX_PAINT_LAYERS = 32` di `AddMeshPaintLayer` agar mencegah amplifikasi memori `O(N²)`.

### C. Security & Bounds Hardening (`tessel-io`, `tessel-ai`, `tessel-app`)
- `mesh_io.rs`: batas ukuran file & `image::Limits` (`max_image_width/height = 4096`, `max_alloc = 64 MiB`) sebelum decode TGA/TIFF/EXR/PNG/JPEG.
- `project.rs`: batas dekompresi `.take(MAX_PROJECT_JSON_BYTES)` untuk `manifest.json` dan `scene.json` (anti ZIP bomb).
- `http.rs`: tambah `mesh_bake_maps` & `mesh_fill_smart_material` ke timeout 120s; batasi panjang baris header (8 KiB) dan jumlah header (64) serta `set_write_timeout`.
- `batch.rs` & `main.rs`: validasi `--export` lebih awal sebelum mutasi, batasi ukuran script (16 MiB) dan jumlah operasi (4,096), serta buang undo stack selama batch headless.
- `translator.rs`: validasi batas panjang `heights`/`palette_bands` dan dimensi `width`/`depth`/`height_scale` sebelum alokasi di `mesh_create_terrain`.
