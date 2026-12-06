# Pixel 4K Zoom-Out, Compact RLE Serialization & Compositing Optimization

**Status:** DONE (2026-11-27)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: medium
risk: high
required_model: neon
```

> **Alasan Routing (`neon`):** Menyentuh `5` crate (`tessel-core`, `tessel-io`, `tessel-render`, `tessel-app`, `tessel-ai`) serta shader WGSL (`assets/shaders/pixel_2d.wgsl`), mengubah format serialisasi `.tessel` untuk `PixelLayer.pixels` (compact RLE dengan batas DoS + backward-compat deserializer), dan memodifikasi kamera/shader/pipeline upload 2D berisiko regresi lintas viewport & headless MCP. Sub-tugas terisolasi berupa optimasi bitset flood-fill di `crates/tessel-core/src/pixel/ops.rs` dan sinkronisasi `.knowledges/` didelegasikan ke `hydrogen`.

---

## 1. Latar Belakang & Sumber Temuan

Dokumen ini menutup seluruh temuan teknis dari [`roasted/pixel-4k-live-findings_v1.md`](../roasted/pixel-4k-live-findings_v1.md) setelah uji live pembuatan aset 2D **4096×4096 (4K)** (*"Moonlit Torii Lake"*, 5 layer, 84 warna palet) via MCP HTTP:
1. Viewport 2D tidak dapat melakukan zoom-out di bawah `2.0` (`200%`) maupun `1.0` di shader/CPU, sehingga kanvas `4096×4096` tidak bisa dilihat secara utuh dan tidak otomatis *fit-to-viewport*.
2. `PixelLayer.pixels` diserialisasi sebagai flat JSON array (`Vec<Option<PaletteIndex>>`) yang membengkak hingga ratusan MB untuk 5 layer 4K, memicu `HTTP 504 Gateway Timeout` pada `project_save` dan risiko `PayloadTooLarge` (`MAX_SCENE_JSON_BYTES`) saat `.tessel` di-load kembali.
3. Operasi 4K mengalami tekanan memori dan CPU/GPU pada `flood_fill_edits` (`Vec<bool>` 16 MB + duplikasi antrean), `composite_frame_rgba` (lookup palet berulang + alokasi 64 MB berulang), serta upload tekstur pixel ke GPU yang tidak dibatasi mode aktif.

---

## 2. Perubahan yang Diselesaikan

### A. 2D Pixel Zoom-Out & Fit-to-Viewport (`tessel-render`, `tessel-app`, `tessel-ai`, `pixel_2d.wgsl`)
- **Rentang Zoom `0.01..=64.0` (`MIN_PIXEL_ZOOM = 0.01`):** `PixelCamera2D::zoom_by` dan `PixelCamera2D::zoom_step` (`crates/tessel-render/src/pixel_pass.rs`) diperluas dari `2.0..=64.0` menjadi `MIN_PIXEL_ZOOM..=MAX_PIXEL_ZOOM` (`0.01..=64.0`).
- **Koordinat CPU & Shader:** `PixelCamera2D::screen_to_canvas` dan fragment shader `assets/shaders/pixel_2d.wgsl` memakai `z = max(view.zoom, 0.01 * ppp)` (`MIN_PIXEL_ZOOM = 0.01`) sehingga kanvas `4096×4096` dapat di-zoom-out hingga muat di viewport 1080p/1440p maupun screenshot kecil dengan paritas CPU/GPU lintas skala HiDPI.
- **Checkerboard Bebas Moiré:** Di `assets/shaders/pixel_2d.wgsl`, dengan `logical_zoom = z / ppp` (`ppp = max(view.pixels_per_point, 0.5)`), saat `logical_zoom < 2.0` pola *checkerboard* beralih ke ubin screen-space `8.0 * ppp` piksel yang konsisten di layar HiDPI sehingga kanvas beresolusi besar yang di-zoom-out tetap bebas moiré.
- **Fit Canvas Otomatis, Reset (`F`) & Deduplikasi:** Menambahkan `PixelCamera2D::fit_canvas` dan helper `PixelCamera2D::fit_active_canvas` yang menyatukan 4 titik panggil menjadi satu (`crates/tessel-app/src/input.rs`, `crates/tessel-app/src/ui/command_palette.rs`, `crates/tessel-app/src/ui/viewport.rs`, dan `crates/tessel-ai/src/headless.rs`) untuk auto-fit saat resize/load, Reset Camera (`F`), serta rendering headless MCP `viewport_screenshot` di mode Pixel.

### B. Compact RLE Serialization untuk `PixelLayer.pixels` (`tessel-core`, `tessel-io`)
- **Format RLE Ringkas (`schema_version = 2`):** `PixelLayer.pixels` (`crates/tessel-core/src/pixel/layer.rs`) diserialisasi menggunakan encoding *Run-Length Encoding* (`{"rle": [[count, color_or_null], ...]}`), sementara `CURRENT_SCHEMA_VERSION` di `crates/tessel-io/src/project.rs` naik ke `2`, memangkas ukuran `scene.json` kanvas 4K multi-layer dari ratusan MB menjadi ratusan KB.
- **Kompatibilitas Mundur (`schema_version = 1`):** Deserializer kustom tetap menerima format flat JSON array lama (`Vec<Option<PaletteIndex>>`) untuk proyek `.tessel` versi `1`, dengan `PaletteIndex` berbasis `NonZeroU8` yang memangkas RAM sel menjadi 1 byte/piksel dan menolak nilai `0` saat deserialisasi.
- **Batas Keamanan DoS:** Deserializer RLE menegakkan batas per-layer (`<= 4096 * 4096`), validasi `count > 0`, dan `decode_tessel_project` menegakkan anggaran kumulatif **256M piksel** lintas seluruh scene (`MAX_SCENE_DECODED_PIXELS = 256 * 1024 * 1024` via `with_pixel_decode_budget`), mencegah *RLE OOM amplification bomb*, `HTTP 504` pada `project_save`, maupun `PayloadTooLarge` (`MAX_SCENE_JSON_BYTES = 256 MiB`) saat `.tessel` 4K dibuka kembali.

### C. Optimasi Performa 4K & Undo Memory (`tessel-core`, `tessel-render`, `tessel-ai`)
- **Flood-Fill Bitset, In-Place & RLE Undo (`crates/tessel-core/src/pixel/ops.rs`, `command/bus/`):** `flood_fill_edits` mengganti `Vec<bool>` (~16 MB pada 4K) dengan packed `u64` bitset (~2 MB pada 4K) dan pre-filter kesesuaian warna target (`pixels[idx] == target`) sebelum enqueue. Selain itu, ditambahkan `Command::FloodFillPixels` + `flood_fill_layer_in_place` + `UndoDelta::RestorePixelLayerRle` (snapshot RLE kanonik per-layer) yang memangkas retensi `HistoryStack` pada *full-canvas* 4K flood-fill dari ~402 MiB menjadi ~8 byte (kanvas kosong) / beberapa ratus KB (artwork kompleks); `DrawPixels` juga beralih ke `RestorePixelLayerRle` ketika `edits.len() > layer.pixels().len() / 8`.
- **Compositing LUT & Opaque Fast-Path (`crates/tessel-core/src/pixel/canvas.rs`):** `composite_frame_rgba_into` membangun 256-entry palette LUT di awal dan memakai *opaque fast-path* saat alpha efektif penuh atau piksel tujuan kosong, menghindari pencarian palet berulang dan pembagian float per piksel.
- **Mode-Gated GPU Upload, Buffer Reuse & Turntable Dirty Flag (`crates/tessel-render/src/viewport.rs`, `crates/tessel-ai/src/headless.rs`):** `ViewportRenderer` hanya menjalankan compositing dan `PixelPass::upload_canvas` ketika `scene.active_mode == AppMode::Pixel`, dengan *scratch buffer* RGBA8 yang dipakai ulang baik untuk frame utama maupun `onion_skin` (`scratch_onion_rgba` via `composite_viewport_rgba_with_scratch`) sehingga alokasi heap 64 MiB per revisi/frame nol. Pada `render_turntable_gif_with_renderer`, `work_scene.dirty_viewport = false` turut di-clear setelah `viewport.sync_scene`.
