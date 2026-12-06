# `.tessel` & `.tesselstudio` File Format Spec

Dokumen ini mendefinisikan spesifikasi format penyimpanan modular target (**Schema v3**: bundel direktori **`.tessel`** untuk aset tunggal dan **`.tesselstudio`** untuk proyek perakitan *multi-group* dengan `MessagePack` *named* + `Zstd`, kontrak `type_file`, dan riwayat dua lapis `tessel_change` ↔ `scene_change`), serta referensi implementasi aktual **Schema v2** (`crates/tessel-io/src/project.rs`) yang akan menjadi sumber input **Converter** saat migrasi v3 dijalankan (lihat rencana lengkap di [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md)).

---

## Bagian A — Spesifikasi Target Modular (Schema v3: `.tessel` & `.tesselstudio`)

### A.1 Perbedaan Kontainer `.tessel` (Baru) vs `.tesselstudio`
1. **`.tessel` (Aset / Modul Mandiri):** Bundel direktori berisi `meta` dan **tepat 1 `group-scene/`** beserta item-itemnya (**strictly tanpa `child-group`**), diserialisasi dengan **`MessagePack` (`rmp_serde::to_vec_named`)** + kompresi **`Zstd`**.
2. **`.tesselstudio` (Proyek Perakitan & *Live Inspection*):** Bundel direktori khusus untuk menggabungkan modul **`.tessel`**, **`.glb`**, dan **`.obj`** (menolak import `.tesselstudio` ke dalam `.tesselstudio`) tanpa beban grafis (*bypass texture, coloring berat, glass refraction, & bloom* — fokus geometri struktural *clay/untextured*, sambil tetap menyimpan material/tekstur asli pada *payload* item untuk ekspor akhir ke *3rd party*). Saat impor `.glb`/`.obj`/`.tessel` ke `.tesselstudio`, satu file dikonversi menjadi satu unit grup utuh (`rig` + `animations/` ikut menyatu) yang masuk sebagai **main `group-scene` baru** di *root* secara default, atau sebagai **`child-group`** bila ada `group-scene` induk yang sedang dipilih (sedangkan impor `.glb`/`.obj` ke `.tessel` mandiri langsung masuk sebagai item di dalam 1 `group-scene` tunggalnya). Berisi `studio/config` (kamera, `StudioRenderConfig` untuk *structural_clay_only*, *3-ring view-range*, & *V-Fog*), `studio/ref` (pohon *parent-child*, `NodeId` ↔ *path*, *world AABB*, *dirty commit*, serta `RenderRefEntry` komposabel per grup), dan **`group-scenes/`** + **`child-group`**. Memiliki dua tahap kerja: **Assembly** (susun layout) dan **`View Renderer` (`Rendered`)** (*read-only* total: seluruh medium `Poly` + `Voxel` + `Pixel` aktif, seluruh pemindahan/edit objek dikunci, dan hanya `Camera Walk` *noclip* atau `Spawn Character Helper` fisik dengan *wall collision*, *step-up* tangga, & *jump* yang diizinkan).
3. **Kontrak `type_file` per Grup:** Setiap `group-scene` dan `child-group` wajib membawa `type_file` yang mengunci tepat 1 nilai: `pixel`, `voxel`, `low-poly`, `low-mid-poly`, `mid-poly`, atau `mid-high-poly` (`high-poly` tetap *non-goal*). Main Studio boleh menggabungkan lintas medium maupun lintas tier pada grup terpisah, tetapi dilarang mencampur dalam satu folder grup.
4. **Kesatuan Rig & Animasi:** File `rig` (1 *skeleton* utuh), *mesh* `scene_item_name`, dan `animations/<ani_name>` wajib berada dalam satu `group-scene` atau `child-group` yang sama.
5. **Riwayat Dua Lapis (`tessel_change` ↔ `scene_change`):**
   - `scene_change` menyimpan detail `LocalTurnRecord { change_id, timestamp_ms, command, delta }` di masing-masing grup.
   - `tessel_change` global menyimpan indeks ramping berupa `StudioGlobal` dan `SceneBurst { group_path, change_ids, active_len, time_range_ms: [start_ms, end_ms] }` (memisahkan blok non-kontigu saat diselingi grup lain) dengan pengaman `max_targets` (250–500), `gpu_rebuild_budget` (maks. 32 `ref`/frame), `execution_deadline_ms` (2500 ms), `next_cursor`, dan `dry_run`.
6. **Breaking Change v1/v2 & Wajib Converter:** Arsip `.tessel` v1/v2 (ZIP Deflate + JSON) **tidak lagi kompatibel langsung** dengan *loader* utama v3 dan wajib dikonversi melalui **Converter** (auto-detect saat *Open* + *Batch Converter*, dengan cadangan `.bak` otomatis).

---

## Bagian B — Referensi Implementasi Saat Ini: `.tessel` Atomic Save Spec (Schema v2 / Legacy Converter Source)

Bagian ini mendokumentasikan format **`.tessel`** (`CURRENT_SCHEMA_VERSION = 2`) yang saat ini masih aktif di `crates/tessel-io/src/project.rs` sebelum migrasi Schema v3 dieksekusi.

---

## 1. Struktur Arsip `.tessel` (v2 & v1)

File `.tessel` adalah arsip **ZIP** standar (kompresi `Deflated`, ekstensi `.tessel`) dengan `last_modified_time` tiap entri di-pin ke `zip::DateTime::default()` (`1980-01-01 00:00:00`) agar dua kali penyimpanan dari `SceneState` yang sama menghasilkan byte ZIP yang identik (*byte-stable*):

```text
character.tessel (ZIP / Deflated, deterministic mtime)
├── manifest.json   # Format ID, versi schema, versi aplikasi, mode aktif, skala unit
├── scene.json      # Serialisasi penuh SceneState (palette, nodes, pixel/voxel/mesh/rig/animations)
└── thumbnail.png   # Opsional — preview PNG untuk tampilan Quick Start / katalog
```

### Karakteristik & Batas Keamanan v2
- **Single-file JSON `scene.json` di dalam ZIP Deflate**: seluruh struktur `SceneState` memakai `BTreeMap` sehingga urutan key deterministik dan terkompresi langsung oleh ZIP Deflate tanpa dependensi kompresor tambahan.
- **Compact Deterministic RLE untuk `PixelLayer.pixels` (v2)**: di `crates/tessel-core/src/pixel/layer.rs`, `PixelLayer.pixels` diserialisasi sebagai `{"rle": [[count, color_or_null], ...]}` (dengan `PaletteIndex` berbasis `NonZeroU8` yang menolak `0` saat deserialisasi) sehingga kanvas 4K (`4096×4096`) multi-layer terkompresi menjadi ratusan KB di `scene.json`. Deserializer tetap menerima format flat JSON array lama (`[null, 1, 2, ...]`) dari arsip `schema_version = 1`.
- **Batas Baca / Dekompresi**:
  - Ukuran file `.tessel` di disk dibatasi maksimal **64 MiB**.
  - Pembacaan `manifest.json` dibatasi **64 KiB** (`MAX_MANIFEST_JSON_BYTES`).
  - Pembacaan `scene.json` dibatasi **256 MiB** terdekompresi (`MAX_SCENE_JSON_BYTES`, fail-closed terhadap *zip bomb*).
  - Dekode RLE `PixelLayer` saat `decode_tessel_project` dibatasi oleh anggaran kumulatif **256M piksel** lintas seluruh scene (`MAX_SCENE_DECODED_PIXELS = 256 * 1024 * 1024` via `with_pixel_decode_budget`), disertai batas `MAX_PIXEL_CANVASES = 64`, `MAX_PIXEL_CANVAS_DIM = 4096`, `MAX_PIXEL_CANVAS_FRAMES = 128`, dan `MAX_PIXEL_LAYERS_PER_FRAME = 32` untuk mencegah *RLE OOM amplification bomb*.

---

## 2. Schema Versioning & Backward Compatibility

`manifest.json` memuat:
```json
{
  "format": "tessel-project",
  "schema_version": 2,
  "app_version": "0.1.0",
  "active_mode": "Voxel",
  "unit_scale": 0.1
}
```
- **Format Check**: `format` wajib bernilai `"tessel-project"`; nilai lain ditolak dengan `IoError::InvalidFormat`.
- **Forward Check**: Jika `schema_version == 0` atau `schema_version > CURRENT_SCHEMA_VERSION` (`2`), pemuatan ditolak dengan `IoError::UnsupportedSchemaVersion` agar versi lama tidak memaksa membaca atau menimpa file versi baru.
- **Backward Compatibility v1**: Arsip `schema_version = 1` (termasuk arsip lama yang hanya memuat `format`, `schema_version`, `app_version`, serta `PixelLayer.pixels` berformat flat JSON array) tetap dapat dibuka sepenuhnya karena `active_mode` dan `unit_scale` memakai `#[serde(default)]` dan deserializer `PixelLayer` mendukung format RLE maupun array flat.
- **Tanpa Wall-Clock Timestamp di Manifest**: `created_at` / `updated_at` sengaja tidak ditanam di `manifest.json` agar byte output tetap deterministik untuk `SceneState` yang identik.

---

## 3. Atomic Save & Crash Recovery

1. **Atomic Save** (`crates/tessel-io/src/project.rs` — `save_tessel_project_atomic` / `save_tessel_project_with_thumbnail`):
   - Membuat direktori induk jika belum ada.
   - Menulis seluruh byte arsip ke `<filename>.tessel.tmp`.
   - Memanggil `file.sync_all()` untuk mem-flush data ke media penyimpanan.
   - Mengganti file target secara atomik via `std::fs::rename`.
   - Pada sistem Unix, memanggil `sync_all()` pada direktori induk untuk menjaga durabilitas metadata rename.
2. **Debounced Crash-Recovery Auto-Save** (`crates/tessel-app/src/project_files.rs` — `ProjectFileManager`):
   - `tick_autosave` menulis snapshot atomik ke `recovery_path` (default `<temp_dir>/tessel_recovery/autosave.tessel`, dapat dikonfigurasi via `with_recovery_path`) setelah edit tenang selama `AUTOSAVE_DEBOUNCE` (**5 detik**) dan paling cepat sekali tiap `AUTOSAVE_MIN_INTERVAL` (**30 detik**), tanpa mereset status *unsaved changes*.
   - File recovery dihapus saat project disimpan manual (`save_with_dialog`).
   - Saat aplikasi dibuka dan snapshot recovery terdeteksi (`has_recovery_snapshot`), Quick Start menyediakan aksi `RecoverSession` yang memuat ulang snapshot via `load_recovery_snapshot()` (`crates/tessel-app/src/app.rs`).

---

## 4. Belum Diimplementasikan (Out of Scope / Future Consideration)

- **Split binary payloads (`palette.json`, `animations.json`, `data/*.bin` Zstd)**: belum diimplementasikan di `schema_version = 2`; dicadangkan hanya jika suatu saat proyek membutuhkan `schema_version >= 3` untuk aset non-pixel berukuran sangat besar.
