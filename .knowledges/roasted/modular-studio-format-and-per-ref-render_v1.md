# Roast: Format Monolitik `.tessel` (ZIP+JSON) vs Modular Studio (`MessagePack+Zstd`) & Per-Ref Render (2026-12-03)

- **Severity:** `P2`
- **Class:** `PERF` / `DEBT`
- **Status:** `CLOSED / FIXED` (implemented across Phases `MF1c`–`MF6`)

## 1. Ringkasan

Spesifikasi format proyek saat ini (`.knowledges/docs/file-format-spec.md`, schema v2) menyimpan seluruh proyek sebagai **satu arsip ZIP Deflate** berisi `manifest.json` dan **satu `scene.json` monolitik**. Pada *scene* besar (`~4.700 node` / `118.000+ segitiga`), arsitektur monolitik ini menimbulkan beban ganda pada siklus buka proyek, simpan/autosave, serta menjadi hambatan menuju pembaruan render yang terisolasi.

> Catatan bukti: bagian kondisi saat ini bersumber dari `.knowledges/docs/file-format-spec.md`. Inspeksi kode langsung pada `crates/tessel-io/src/project.rs` dan cache mesh di renderer belum dilakukan pada audit ini.

## 2. Temuan & Batasan Format Saat Ini

| Aspek | Kondisi Sekarang (Schema v2) | Dampak |
|---|---|---|
| **Kontainer ZIP Deflate** | Satu arsip ZIP berisi `manifest.json` + `scene.json` | Harus parse *Central Directory* ZIP saat buka; setiap save/autosave menulis ulang seluruh arsip, tidak bisa *write-only-dirty* per item maupun decode paralel antar item. |
| **Serialisasi JSON (`scene.json`)** | Seluruh `SceneState` (palette, node, pixel, voxel, mesh, rig, animasi) diserialisasi sebagai JSON teks | Angka float (vertex, transform) harus dikonversi ke/dari teks saat save/load; memperbesar waktu parse saat membuka *scene* padat dan memperlama jeda autosave (debounce 5s, min interval 30s). |
| **Batas Pemisahan** | Split binary payloads (`*.bin` + Zstd) baru dicadangkan untuk `schema_version >= 3` | Belum ada batas modular per grup atau per item di level disk. |
| **Batas Dampak Format vs Render** | Format file hanya memengaruhi **load, save, dan autosave** | Mengganti JSON/ZIP ke format biner saja **tidak** menghilangkan lag saat kerja di viewport (`scene_batch`, geser kamera, edit), karena selama sesi aktif data berada di memori dan bottleneck-nya adalah rebuild mesh, undo stack, z-fighting check, dan render pass. |

## 3. Arsitektur Target yang Diusulkan (Tiga Lapisan Terpisah)

### 3.1 Lapisan Penyimpanan: Bundel `<namafile>.tessel/` + `MessagePack` + `Zstd`

```text
<namafile>.tessel/
├── scene_group_name/
│   ├── type_file              # Config scene group (menyimpan poly_type: low-poly | low-mid-poly | mid-poly | mid-high-poly)
│   ├── rig                    # Opsional (jika ber-rig): 1 file skeleton utuh (bone hierarchy, rest pose, IK/constraints)
│   ├── animations/            # Opsional: 1 file per clip animasi (ani*_name)
│   │   ├── idle
│   │   └── walk
│   ├── scene_item_name        # Payload item: MessagePack (named) + Zstd
│   └── scene_item_name
├── scene_group_name/
│   ├── type_file
│   └── scene_item_name
└── studio/
    ├── config                 # Studio config: bg viewport, lighting/IBL, kamera, palette tunggal, metadata schema
    └── ref                    # Indeks/manifest: daftar grup/item, relasi parent-child (NodeId <-> path), dirty/commit point
```

**Keputusan kunci pada lapisan penyimpanan:**
- **Lepas dari ZIP, pakai `Zstd` per `scene_item_name`:** Menghilangkan overhead parsing kontainer ZIP, mempercepat dekompresi berkali lipat dibanding Deflate, memungkinkan *parallel decode* multi-thread saat membuka proyek, dan mendukung *write-only-dirty* (level 1–3 untuk autosave cepat).
- **Gunakan `rmp_serde::to_vec_named` (bukan posisional):** Wajib menyimpan nama field agar `#[serde(default)]` dan kompatibilitas mundur antar versi schema tetap aman tanpa pergeseran posisi field.
- **Pemisahan `studio/config` vs `studio/ref`:**
  - `studio/config` menyimpan metadata proyek (`format`, `schema_version`, `app_version`, `active_mode`, `unit_scale`), tampilan studio (**viewport background `bg`**, sky/IBL, pencahayaan global, kamera/bookmark), serta **palette tunggal** lintas item.
  - `studio/ref` menyimpan indeks struktur grup/item, pemetaan `NodeId` ↔ path file, dan menjadi **titik commit atomik terakhir** saat save (tulis file item yang berubah ke temp dulu, swap `studio/ref` paling akhir).
- **Pemisahan `rig` & `animations/` per `scene_group_name`:** Jika grup memiliki karakter/objek ber-rig, seluruh pohon bone disimpan sebagai **1 file `rig` utuh** (tidak dipecah per `bone_name` agar hierarki parent-child tetap atomik), sedangkan setiap klip animasi dipisah menjadi **`animations/<ani_name>`** (`MessagePack + Zstd`) agar edit satu animasi hanya menulis ulang file klip tersebut.
- **Load penuh di memori tetap dipertahankan:** Semua item di-load menjadi satu `SceneState` penuh di memori agar `Command` bus, Undo/Redo, dan kontrak tool MCP tidak berubah.
- **Single-file packaging & UX Open/Save:** Di dialog Open/Save milik Tessel, folder berakhiran `.tessel/` yang memiliki `studio/ref` diperlakukan sebagai satu proyek `<namafile>.tessel` (bukan folder biasa). Jika butuh mengirim proyek sebagai satu file tunggal (chat/email), bungkus direktori menjadi arsip tunggal hanya pada alur *Export/Package*, bukan format kerja harian.

### 3.2 Lapisan Runtime: Render & Rebuild Per `ref` / Item

- Perubahan pada satu `scene_item_name` (atau satu `scene_group_name`) hanya memicu rebuild mesh/GPU cache dan cek *z-fighting* untuk node terkait, bukan seluruh scene.
- Perubahan pada `studio/config` (seperti mengganti `bg` viewport atau setting lighting studio) hanya memperbarui pass environment/tampilan tanpa rebuild mesh item sama sekali.

### 3.3 Lapisan Workflow GUI: Main Studio ↔ Virtual Studio Modeling (Smart Object Isolation)

Mengadopsi pola **Smart Object / Symbol Isolation** (seperti Photoshop/Illustrator) di atas struktur `<namafile>.tessel/`:

```text
Main Studio (Scene Assembly penuh: layout, transform, lighting, kamera)
   └─ Edit Object/Group (mis. conc_sports_coupe_group)
         └─ Virtual Studio Modeling (window/tab terisolasi, hanya memuat 1 objek/grup)
               ├─ 1. Modeling         (tampilan clay/solid ala Blender, fokus geometri & normal)
               ├─ 2. Color Studio     (pewarnaan palette / material)
               └─ 3. Texturing Studio (memberi tekstur hanya jika diperlukan)
                     └─ Save & Close ──▶ update scene_item_name ──▶ Main Studio rebuild hanya ref terkait
```

- **Isolasi beban & fokus:** Virtual Studio Modeling hanya memuat `scene_group_name` / `scene_item_name` yang sedang diedit (ratusan node, bukan ribuan node scene penuh), sehingga viewport, cek *z-fighting*, undo stack, dan panggilan MCP `scene_batch` tetap ringan.
- **Tiga tahap terpisah (1 tanggung jawab per tahap):** Memisahkan tahap *Modeling* (clay/solid tanpa beban render penuh), *Color Studio*, dan *Texturing Studio* di atas data item yang sama.
- **Siklus sinkronisasi deterministik:** Perubahan di Virtual Studio tidak memengaruhi Main Studio sampai pengguna melakukan **Save → Close**, yang menulis ulang `scene_item_name` terkait lalu memicu Main Studio me-reload dan me-rebuild **hanya ref tersebut** (termasuk semua instance jika objek direferensikan ulang).

### 3.4 Potensi Ekspor Modular Per Grup (`.glb`, `.obj`, dll. untuk Godot / Engine Lain)

Struktur `scene_group_name/` membuka peluang ekspor aset secara **terpisah per grup** (bukan hanya satu bundel scene besar), sehingga game engine seperti **Godot** dapat merender dan mengelola tiap objek secara mandiri:

- **Rendering & culling terpisah di Godot:** Setiap `scene_group_name` diekspor menjadi aset tersendiri (`MeshInstance3D` / sub-scene terpisah), sehingga *frustum culling* dan *occlusion culling* Godot bekerja per objek, bukan menganggap seluruh mall sebagai satu *bounding box*.
- **Kontrol engine per objek:** Shadow casting, *visibility range* (LOD), material override, dan collision shape bisa diatur terpisah per grup.
- **Ekspor ulang inkremental:** Jika hanya satu objek (mis. `conc_sports_coupe_group`) yang diubah di Virtual Studio Modeling, cukup ekspor ulang aset grup tersebut tanpa mengekspor ulang seluruh scene.
- **Cakupan format:**
  - **`.glb` (utama untuk Godot):** Menyimpan hierarki node, material PBR penuh (roughness/metallic/emissive), normal, serta rig/animasi.
  - **`.obj` (kompatibilitas ringan):** Cocok untuk *static mesh* sederhana atau pipeline eksternal yang membutuhkan `.obj` (tanpa rig/animasi dan PBR lengkap).
  - **Manifest transform Main Studio (opsional):** Posisi/rotasi/skala tiap grup di Main Studio bisa ikut diekspor agar susunan di Godot langsung cocok tanpa merakit manual.

### 3.5 Batasan Tier Geometri Per `scene_group_name` (`type_file`)

Agar AI maupun pengguna tidak mencampuradukkan kepadatan poligon/sculpting di satu objek, Tessel menetapkan **4 tier geometri resmi** dan menolak **high-poly**:

| Tier | Cakupan | Batasan Poligon & Sculpting |
|---|---|---|
| `low-poly` | **Low-Poly Murni** (fondasi inti) | Siluet tegas, dominan *flat/hard-edge*, tanpa subdivision/sculpting padat. |
| `low-mid-poly` | **Low-to-Mid Poly** (ekspansi batas atas low-poly) | Memaksimalkan ujung atas low-poly (bevel/chamfer terbatas) tanpa masuk kepadatan mid-poly penuh. |
| `mid-poly` | **Mid-Poly** (fitur baru) | Bevel halus, lekukan terdefinisi, dan kontrol shading/normal yang rapi; bukan sculpting padat. |
| `mid-high-poly` | **Mid-to-High Poly** (fitur baru, batas atas Tessel) | Detail *hero asset* yang rapat namun tetap terstruktur dan *game-ready*; tidak menyentuh high-poly. |
| ~~`high-poly`~~ | **Non-Goal** | Sculpting/subdivision jutaan poligon **bukan tujuan Tessel** dan tidak disediakan. |

**Aturan pencampuran Studio vs `scene_group_name`:**
- **Main Studio boleh campur tier:** Satu studio boleh menggabungkan `scene_group_name` dengan tier berbeda (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) secara bersamaan, **selama berada di grup yang berbeda**.
- **Satu `scene_group_name` wajib satu tier tunggal lewat `type_file`:** Setiap folder `scene_group_name/` membawa satu `type_file` (config scene group) yang menetapkan `poly_type` (`low-poly` | `low-mid-poly` | `mid-poly` | `mid-high-poly`). Seluruh `scene_item_name` di dalam grup tersebut otomatis mewarisi tier dari `type_file` dan dilarang mencampur tier lain.
- **Guardrail AI & Sculpting:** Tool AI/MCP, Virtual Studio Modeling, dan operasi sculpting/subdivision wajib membaca `type_file` milik `scene_group_name` sebelum memodifikasi geometri, agar AI tidak menyelipkan geometri rapat ke grup `low-poly` atau melampaui batas menuju high-poly.

## 4. Invarian Wajib Sebelum Implementasi

1. **Palette tunggal di `studio/config`:** Node memakai `PaletteIndex`; palette tidak boleh dipecah per item agar indeks warna tidak bentrok saat digabung.
2. **`NodeId` stabil & unik lintas item:** `studio/ref` harus menjadi *source of truth* pemetaan `NodeId` ↔ path file agar rename/reparent di editor tidak rapuh terhadap nama folder/file di OS.
3. **Karakter ber-rig tetap dalam 1 `scene_group_name`:** `rig` (1 skeleton utuh), mesh `scene_item_name`, dan `animations/<ani_name>` harus berada dalam satu `scene_group_name` yang sama (skeleton tidak dipecah per `bone_name` dan tidak dipisah lintas grup).
4. **Kompatibilitas mundur v1/v2:** Arsip `.tessel` lama harus tetap bisa dibuka atau diimpor ke struktur `<namafile>.tessel/`.
5. **Satu tier per `scene_group_name` via `type_file`:** Setiap `scene_group_name/` wajib membawa `type_file` yang mengunci tepat 1 `poly_type` (`low-poly`, `low-mid-poly`, `mid-poly`, atau `mid-high-poly`) untuk seluruh `scene_item_name` di dalamnya; Main Studio boleh menggabungkan lintas tier hanya antar-grup yang terpisah.

## 5. Tindak Lanjut yang Belum Diverifikasi

- Audit kode `crates/tessel-io/src/project.rs` untuk memastikan metode parse (`from_reader` vs `from_slice`) dan thread eksekusi autosave (main thread vs background).
- Audit pipeline renderer di `tessel-render` / `tessel-app` untuk memeriksa apakah cache mesh per node sudah ada atau masih full-scene rebuild.
- Audit exporter di `crates/tessel-io/` untuk melihat apakah ekspor terpisah per grup (`.glb` / `.obj` / format lain) sudah didukung atau perlu ditambahkan.
