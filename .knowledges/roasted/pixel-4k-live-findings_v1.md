# Pixel 4K Live Execution & GUI Zoom-Out Findings v1

**Status:** CLOSED (2026-11-27) — Seluruh temuan pada Seksi 1 dan 2 telah diselesaikan melalui [`futures/pixel-4k-zoom-rle-perf-plan.md`](../futures/pixel-4k-zoom-rle-perf-plan.md).
**Tanggal:** 2026-11-27
**Konteks Pengujian:** Pembuatan aset 2D 4K (`4096×4096`, 84 warna palet, 5 layer — *"Moonlit Torii Lake"*) langsung ke GUI Tessel melalui **MCP HTTP** (`pixel_resize_canvas`, `palette_set_color`, `pixel_add_layer`, `pixel_draw_line`, `pixel_draw_rect`, `pixel_flood_fill`, `pixel_draw`, `project_export`, `project_save`).
**Artefak uji:** `exports/moonlit_torii_4k.png` (`555 KB`, `4096×4096` RGBA) & `exports/moonlit_torii_4k.tessel` (`1.9 MB`).

---

## 1. Masalah GUI: Batas Zoom-Out 2D Tidak Bisa Menampilkan Kanvas 4K Secara Utuh *(RESOLVED — 2026-11-27)*

**Gejala:**
Saat membuka atau me-resize kanvas ke **4096×4096 (4K)** di mode Pixel, pengguna tidak dapat melakukan zoom-out cukup jauh untuk melihat keseluruhan kanvas di viewport GUI — hanya sebagian kecil area kanvas yang terlihat.

**Akar Masalah (Kode Terverifikasi):**
1. **`PixelCamera2D` membatasi zoom minimal `2.0` (200%)**:
   - [pixel_pass.rs:30](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/pixel_pass.rs#L30) (`zoom_by`) dan [pixel_pass.rs:34](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/pixel_pass.rs#L34) (`zoom_step`) melakukan `.clamp(2.0, 64.0)`.
   - Nilai `zoom` merepresentasikan *screen pixels per canvas pixel*, sehingga pada `zoom = 2.0`, kanvas `4096×4096` dirender sebesar **8192×8192 piksel layar** (jauh melampaui viewport monitor 1080p/1440p).
   - Default `PixelCamera2D::new()` dan `reset()` juga hardcoded `zoom: 14.0` ([pixel_pass.rs:18-26](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/pixel_pass.rs#L18-L26)) tanpa memperhitungkan ukuran kanvas aktif (*Fit to Viewport*).
2. **Hard clamp `>= 1.0` pada pemetaan koordinat CPU & Shader GPU**:
   - `PixelCamera2D::screen_to_canvas` ([pixel_pass.rs:47-48](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/pixel_pass.rs#L47-L48)) memakai `self.zoom.max(1.0)`.
   - Fragment shader [pixel_2d.wgsl:42](file:///home/natadana/rahman-project/tessel/assets/shaders/pixel_2d.wgsl#L42) juga memakai `max(view.zoom, 1.0)`.
   - Akibatnya, sekalipun batas `clamp` kamera diturunkan, zoom di bawah `1.0` (<100%) tetap tertahan di `1.0` (4096×4096 piksel layar).

**Status Penyelesaian (`futures/pixel-4k-zoom-rle-perf-plan.md`):**
- Batas zoom minimum di `PixelCamera2D` diturunkan ke `MIN_PIXEL_ZOOM = 0.01` (`0.01..=64.0`), `screen_to_canvas` dan `pixel_2d.wgsl` memakai `max(view.zoom, 0.01)` dengan *checkerboard* bebas moiré (`8.0 * ppp` ubin layar saat `logical_zoom < 2.0`), serta ditambahkan `PixelCamera2D::fit_canvas` dan `PixelCamera2D::fit_active_canvas` untuk menyatukan seluruh 4 titik panggil auto-fit/Reset Camera (`F`)/headless MCP `viewport_screenshot`.

---

## 2. Temuan Performa & Serialisasi 4K Multi-Layer (`.tessel` & MCP HTTP) *(RESOLVED — 2026-11-27)*

### A. `project_save` 5 Layer 4K Memicu `HTTP 504 Gateway Timeout`
- **Gejala:** Panggilan MCP HTTP `project_save` untuk kanvas `4096×4096` dengan 5 layer mengembalikan `HTTP 504 Gateway Timeout`, meskipun file `exports/moonlit_torii_4k.tessel` (`1.9 MB` terkompresi ZIP) pada akhirnya tetap selesai ditulis ke disk.
- **Penyebab:**
  - `PixelLayer.pixels` ([layer.rs:16](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/pixel/layer.rs#L16)) diserialisasi sebagai array JSON flat `Vec<Option<PaletteIndex>>` (`"null,"` = 5 byte/piksel).
  - Untuk 5 layer `4096×4096` (~83,8 juta sel), ukuran `scene.json` mentah mencapai **~300–400 MB** sebelum kompresi ZIP.
  - Serialisasi + kompresi Deflate JSON sebesar itu di main thread memblokir UI cukup lama sehingga melampaui batas waktu respons MCP HTTP.
  - **Risiko Load Kembali:** `MAX_SCENE_JSON_BYTES` di [project.rs:72](file:///home/natadana/rahman-project/tessel/crates/tessel-io/src/project.rs#L72) saat ini `256 MiB`, sehingga file `.tessel` 4K dengan >= 4–5 layer akan gagal di-load kembali (`PayloadTooLarge`) jika format serialisasi `PixelLayer.pixels` masih flat JSON array.
- **Status Penyelesaian (`futures/pixel-4k-zoom-rle-perf-plan.md`):** `PixelLayer.pixels` kini diserialisasi memakai compact RLE (`{"rle": [[count, color_or_null], ...]}`) dengan batas dekode DoS (`<= 4096*4096`) dan backward-compat deserializer untuk array flat lama, sehingga `project_save` dan reload `.tessel` 4K bebas `HTTP 504` maupun `PayloadTooLarge`.

### B. Latensi Compositing CPU & Undo Memory pada Batch Drawing 4K
- **Gejala:** Melukis 5 layer `4096×4096` via MCP HTTP memakan total ~`332s` (`Layer 1: 35.85s`, `Layer 2: 58.11s`, `Layer 3: 29.16s`, `Layer 4: 75.65s`, `Layer 5: 133.33s`).
- **Penyebab:**
  - Setiap commit `scene_batch` menaikkan `scene.revision` sehingga viewport memanggil `composite_viewport_rgba` (CPU full-frame 5 layer × 16,7 juta piksel) lalu mengunggah tekstur **64 MB RGBA8** penuh ke GPU via `PixelPass::upload_canvas` ([viewport.rs:271-281](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/viewport.rs#L271-L281)).
  - Operasi `pixel_flood_fill` mengalokasikan `visited: Vec<bool>` 16 MB per pemanggilan dan menyimpan seluruh piksel terdampak di `UndoDelta::RestorePixels`.
- **Status Penyelesaian (`futures/pixel-4k-zoom-rle-perf-plan.md`):** `flood_fill_edits` memakai packed `u64` bitset (`visited` turun 8× dari `16 MiB` menjadi `2 MiB`) + pre-filtered neighbor enqueue; untuk menutup temuan memori undo 4K, ditambahkan `Command::FloodFillPixels` + `flood_fill_layer_in_place` + `UndoDelta::RestorePixelLayerRle` (snapshot RLE kanonik per-layer yang memangkas retensi `HistoryStack` dari ~`402 MiB` pada *full-canvas* 4K flood-fill menjadi ~`8 byte` pada kanvas kosong / beberapa ratus KB pada artwork kompleks, dan `DrawPixels` otomatis memakai `RestorePixelLayerRle` saat `edits.len() > layer.pixels().len() / 8`). Selain itu `Option<PaletteIndex>` dipadatkan menjadi 1 byte/sel melalui `NonZeroU8` (menghemat 50% RAM layer), `composite_frame_rgba_into` memakai 256-entry palette LUT + opaque fast-path, dan `ViewportRenderer` melakukan upload GPU khusus `scene.active_mode == AppMode::Pixel` dengan reuse scratch buffer (`scratch_onion_rgba` ikut di-reuse).
- **Hasil Positif:** Export PNG 4K (`project_export`) dan rendering tekstur `4096×4096` di GPU berjalan normal tanpa crash, menghasilkan PNG `4096×4096` berukuran `555 KB`.
