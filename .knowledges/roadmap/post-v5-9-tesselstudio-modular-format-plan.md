# [URGENT / P0] Post-v5.9 Modular `.tessel` & `.tesselstudio` Architecture, `type_file`, Two-Tier `tessel_change`, `View Renderer` & Performance Plan

**Status:** `DONE` (**`MF1a–MF6: DONE`** — `0` sub-fase `hydrogen` tersisa, `0` sub-fase `neon` tersisa; seluruh Wave 1 `tessel-core`, Wave 2 `MF2a+MF2b+MF3`, Wave 3 `MF4a+MF4b+MF4c`, dan Wave 4 `MF5a+MF5b+MF5c+MF5d+MF6` selesai melalui commit `30a1cbb`; antrean backlog `C1c–D3b` berjalan: `C1c`, `C2b`, & `C2c–C2d` `DONE` via commit `ee9c76c`, `0e9cb7e`, & `354388d`, sisa backlog `C2e–D3b`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
priority: P0_URGENT
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

## 0. Audit & Rekonsiliasi Seluruh `.knowledges/roasted/` (45 File)

Sebelum menyusun eksekusi urgent ini, seluruh **45 laporan di `.knowledges/roasted/`** telah diaudit satu per satu:
- **35 laporan historis (`v1.0`–`v5.9`, `X1–X6d`, `W1–W4`, `B1–B4`, `C1a–C1b`, `Q1–R2`, `N1–P1`, `mcp-lowpoly-character-1to1-gaps_v1/v2`):** Seluruh temuan telah **`CLOSED / FIXED`** (ditambah 3 laporan `kolaborasi-multi-agent_v1..v3` yang dipisahkan ke produk premium [`futures/multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md)).
- **7 laporan konsolidasi (`2026-12-03`–`2026-12-04`) — seluruhnya berfokus pada `tessel` & `tesselstudio`, dikonsolidasikan 100% ke dalam roadmap ini, dan kini seluruhnya `DONE` / `CLOSED / FIXED` across `MF1a–MF6`:**
  0. [`roasted/gui-tessel-vs-tesselstudio-workspace-and-poly-tiers_v1.md`](../roasted/gui-tessel-vs-tesselstudio-workspace-and-poly-tiers_v1.md) → Pemisahan workspace GUI **`New → Tessel`** (mode switcher `Pixel | Voxel | Poly ▾ | Character`, di mana `Poly ▾` berisi 2 menu awal **`Low-Poly`** & **`Mid-Poly`** + tombol 1-klik **`Upgrade to Low-Mid-Poly` / `Upgrade to Mid-High-Poly`**) vs **`New → Tessel Studio`** (workspace khusus `.tesselstudio` tanpa pembatas switcher Pixel/Voxel/Poly, seluruh medium tampil bersamaan & tiap `group`/`child-group` menyesuaikan `type_file`, dilengkapi toolbar/helper khusus Import Asset, Group/Occluder config, Assembly Transform, & `View Renderer`) (`MF5d: DONE` — `CLOSED / FIXED`).
  1. [`roasted/modular-studio-format-and-per-ref-render_v1.md`](../roasted/modular-studio-format-and-per-ref-render_v1.md) → Format bundel direktori `.tessel` (1 `group-scene` tanpa `child-group`) & `.tesselstudio` (`group-scenes/` + `child-group`) berbasis `MessagePack` *named* + `Zstd`, kontrak `type_file` lintas medium, riwayat dua lapis `tessel_change` ↔ `scene_change`, Main Studio ↔ Virtual Studio 3-tahap, & mode `View Renderer` (*read-only walkthrough* dengan `Camera Walk` *noclip* & `Spawn Character Helper`) (`MF1c`–`MF6: DONE` — `CLOSED / FIXED`).
  2. [`roasted/mcp-tunnel-connecting-latency_v1.md`](../roasted/mcp-tunnel-connecting-latency_v1.md) → Mengatasi HTTP `530`/`502` & status *"connecting"* lama di jalur MCP → Cloudflare Tunnel → Tessel GUI pada *scene* padat lewat paginasi `tessel_change` (`max_targets`, `execution_deadline_ms`, `next_cursor`, `dry_run`), *structural clay pass*, dan `gpu_rebuild_budget <= 32 ref/frame` (`MF4b`–`MF6: DONE` — `CLOSED / FIXED`).
  3. [`roasted/unbounded-pan-and-bottom-right-camera-helpers_v1.md`](../roasted/unbounded-pan-and-bottom-right-camera-helpers_v1.md) → Mengunci *Bounded Pan* (`PanBounds` berbasis AABB scene + kalibrasi FOV/tinggi layar) dengan 3 kunci sumbu (`Free`, `Horizontal XZ`, `Vertical Y`) + *Floating Camera Helper Dock* kanan bawah **`[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]`** (`MF5a: DONE` — `CLOSED / FIXED`).
  4. [`roasted/runtime-gpu-and-spatial-optimizations_v1.md`](../roasted/runtime-gpu-and-spatial-optimizations_v1.md) → 7 optimisasi runtime (`O1`–`O7`: Per-Group GPU Arena, GPU `ModelMatrix`, Two-Level BVH, Cached `local_bounds`, Selected-Only Wireframe, Near+Mid Shadow Frustum `0–45m`, Parallel Initial Meshing) (`MF1a`, `MF1c`, `MF2a`, `MF4a`–`MF4c: DONE` — `CLOSED / FIXED`).
  5. [`roasted/full-sources-structural-optimizations_v1.md`](../roasted/full-sources-structural-optimizations_v1.md) → 8 optimisasi struktural lintas 5 crate (`A1`–`A8`: `Arc` Copy-on-Write + preservasi `MeshVersion`, $O(1)$ generation counters, Cached World Matrix Table, pipeline shader terpisah `structural_clay.wgsl`, History memory byte cap) (`MF1a`, `MF1c`, `MF2a`, `MF4a`–`MF4b: DONE` — `CLOSED / FIXED`).
  6. [`roasted/deep-crate-and-pipeline-optimizations_v1.md`](../roasted/deep-crate-and-pipeline-optimizations_v1.md) → 8 optimisasi mendalam (`B1`–`B8`: Delta-Journal Rollback `scene_batch`, Cached Outliner Tree Rows + Virtual Scrolling `show_rows`, `opaque_culled` `Face::Back` vs `opaque_double_sided`, Packed Vertex `44B`/`24B`, Hardware GPU Instancing, `18×18×18` Padded Binary Greedy Meshing, Vertex Index Deduplication `.glb`, & Scoped/Paginated `scene_inspect`) (`MF1b`–`MF6: DONE` — `CLOSED / FIXED`).

> **Kepatuhan Aturan [`docs/plan-model-routing-rule.md`](../docs/plan-model-routing-rule.md#plan-model-routing-v1) (`plan-model-routing-v1`):**
> Evaluasi deterministik: `IF crates_touched >= 2 OR contract_change == true OR complexity == "high" OR risk == "high" THEN neon ELSE hydrogen`.
> - Secara keseluruhan plan berlabel **`neon`** karena menyentuh 5 crate dan mengubah kontrak format `.tessel`/`.tesselstudio`, `Command` bus, MCP schema, dan glTF 2.0.
> - Untuk efisiensi eksekusi, roadmap dipecah menjadi **14 sub-fase (`MF1a`–`MF6`)**: **5 sub-fase lokal 1-crate (`MF1a`, `MF1b`, `MF2b`, `MF4a`, `MF5b`)** memenuhi syarat **`hydrogen`**, sedangkan **9 sub-fase lintas-crate / perubahan kontrak / risiko tinggi (`MF1c`, `MF2a`, `MF3`, `MF4b`, `MF4c`, `MF5a`, `MF5c`, `MF5d`, `MF6`)** wajib dieksekusi oleh **`neon`**.

> **Sumber**: Sintesis dari [`roasted/modular-studio-format-and-per-ref-render_v1.md`](../roasted/modular-studio-format-and-per-ref-render_v1.md), [`roasted/mcp-tunnel-connecting-latency_v1.md`](../roasted/mcp-tunnel-connecting-latency_v1.md), [`roasted/unbounded-pan-and-bottom-right-camera-helpers_v1.md`](../roasted/unbounded-pan-and-bottom-right-camera-helpers_v1.md), [`roasted/runtime-gpu-and-spatial-optimizations_v1.md`](../roasted/runtime-gpu-and-spatial-optimizations_v1.md), [`roasted/full-sources-structural-optimizations_v1.md`](../roasted/full-sources-structural-optimizations_v1.md), [`roasted/deep-crate-and-pipeline-optimizations_v1.md`](../roasted/deep-crate-and-pipeline-optimizations_v1.md), [`post-v5-9-camera-walk-tool-plan.md`](./post-v5-9-camera-walk-tool-plan.md), dan spesifikasi final `.tessel` vs `.tesselstudio`, `type_file` lintas medium, riwayat dua lapis `tessel_change` ↔ `scene_change`, serta mode `View Renderer` (*Read-Only Walkthrough* dengan `Camera Walk` *noclip* & `Spawn Character Helper`).

---

## 1. Latar Belakang & Tujuan Arsitektur

1. **Mengatasi Beban *Scene* Padat di Memori, GPU & MCP Bridge:** Proyek skala besar (seperti `mall_grand_kencana_interior` dengan `~4.700+` *node* dan `118.000+` segitiga) membebani *undo stack*, pengecekan *z-fighting*, unggahan buffer GPU, serta menahan HTTP *bridge* MCP hingga memicu jeda *"connecting"* atau *timeout* tunnel saat eksekusi batch besar.
2. **Menghapus Format Monolitik ZIP + JSON (`schema_version` 1 & 2):** Arsip tunggal ZIP Deflate berisi `scene.json` monolitik memaksa penulisan/pembacaan ulang seluruh proyek saat buka/simpan/autosave dan tidak memiliki batas isolasi per modul. Format lama dinyatakan **tidak kompatibel langsung (*breaking change*)** dan wajib melewati **Converter** resmi.
3. **Pemisahan Tegas Aset Mandiri (`.tessel`) vs Studio Perakitan & Live Inspection (`.tesselstudio`):**
   - **`.tessel` (Baru):** Bundel direktori ringan berbasis `MessagePack` (*named fields*) + `Zstd` yang berisi **tepat 1 `group-scene`** beserta item-itemnya (**tanpa `child-group`**) untuk authoring satu aset mandiri lengkap dengan warna/tekstur/materialnya.
   - **`.tesselstudio`:** Bundel direktori modular berbasis `MessagePack` (*named fields*) + `Zstd` yang berisi banyak **`group-scenes/`** dan **`child-group`**, khusus untuk **menggabungkan modul-modul (`.tessel`, `.glb`, `.obj`)** dan melakukan **live view / inspeksi kekurangan** (celah sambungan, skala, aksesibilitas tangga/lorong) **sebelum ditransfer ke *3rd party engine* (Godot 4 / Blender)**.
4. **Render Struktural Tanpa Beban Grafis di `.tesselstudio`:** Selama proses penggabungan dan penelusuran di `.tesselstudio`, renderer **tidak memuat/menjalankan *texture*, *coloring* berat, *glass refraction*, *bloom*, atau shader berat** yang menghambat FPS. Tampilan difokuskan pada geometri struktural bersih (*clay / untextured structural view*) agar penggabungan ribuan modul tetap ringan dan cacat geometri langsung terlihat.
5. **Load Penuh di Memori (`SceneState`):** Saat proyek atau aset dibuka, seluruh item tetap di-*decode* paralel menjadi satu `SceneState` di memori agar `CommandBus`, standar koordinat glTF 2.0 (*Right-Handed*, `+Y` Up, `+Z` Front, `+X` Left), dan kontrak 214 *tool* MCP tetap berjalan deterministik.

---

## 2. Perbandingan & Struktur Bundel `.tessel` vs `.tesselstudio`

### 2.1 Matriks Perbandingan Format

| Aspek | `.tessel` (Baru — Aset / Modul Mandiri) | `.tesselstudio` (Proyek Perakitan & *Live Inspection*) |
|---|---|---|
| **Cakupan Hierarki** | **1 `group-scene`** tunggal + item di dalamnya (**strictly tanpa `child-group`**) | **`group-scenes/`** (banyak grup) **+ `child-group`** (grup bersarang di dalam `group-scene`) |
| **Peran Utama** | Authoring satu aset/objek mandiri (*prop*, kendaraan, karakter, *sprite*, modul bangunan) beserta warna & teksturnya | Menggabungkan modul (`.tessel`, `.glb`, `.obj`), mengatur tata letak, dan melakukan *live view walkthrough* sebelum ke *3rd party* |
| **Aturan Import** | Impor aset mentah (`.vox`, `.obj`, `.glb`, `.png`) ke dalam 1 `group-scene` | Hanya bisa mengimpor **`.glb`, `.obj`, dan `.tessel`** — **TIDAK bisa mengimpor `.tesselstudio`** ke dalam `.tesselstudio` |
| **Pipeline Grafis** | Mendukung penuh *palette/coloring*, *texturing*, *glass*, *NPR Sumi-e*, dan *HDR* | **Bypass *texture*, *coloring* berat, *glass*, & shader berat**; fokus geometri struktural (*clay/untextured*) agar ringan saat menggabungkan banyak modul |
| **Serialisasi & Kompresi** | Bundel direktori + `MessagePack` (`rmp_serde::to_vec_named`) + `Zstd` | Bundel direktori + `MessagePack` (`rmp_serde::to_vec_named`) + `Zstd` |
| **Kontrak `type_file`** | Mengunci **tepat 1 `type_file`** untuk seluruh isi aset | Tiap `group-scene` dan `child-group` memiliki **`type_file` sendiri** (boleh beda lintas grup) |
| **Toolbar `New` & Mode GUI** | `New → Tessel`: mode switcher **`Pixel` \| `Voxel` \| `Poly ▾` \| `Character`** (`Poly ▾` berisi 2 menu awal `Low-Poly` & `Mid-Poly` + tombol 1-klik Upgrade ke `Low-Mid-Poly` / `Mid-High-Poly`) | `New → Tessel Studio`: workspace terpisah **tanpa switcher Pixel/Voxel/Poly** (semua medium tampil terpadu, `group`/`child-group` menyesuaikan `type_file`), dengan toolbar/helper khusus perakitan & **`View Renderer`** |
| **Riwayat Perubahan** | `scene_change` lokal aset | `tessel_change` global (koordinator blok putaran) + `scene_change` lokal per grup |
| **Kompatibilitas v1/v2** | `.tessel` lama (ZIP+JSON) **tidak kompatibel langsung** — wajib melalui **Converter** | `.tessel` lama wajib dikonversi ke `.tessel` baru terlebih dahulu sebelum diimpor ke `.tesselstudio` |

### 2.2 Struktur Direktori Bundel `.tessel` (1 `group-scene` Tanpa *Child-Group*)

```text
sports_coupe.tessel/
├── meta                       # Metadata format ("tessel-asset-v3"), active_mode, unit_scale, palette aset
└── group-scene/
    ├── type_file              # Mengunci 1 medium/tier (pixel | voxel | low-poly | low-mid-poly | mid-poly | mid-high-poly)
    ├── rig                    # Opsional: 1 file skeleton utuh jika aset ber-rig
    ├── animations/            # Opsional: 1 file per klip animasi (MessagePack + Zstd)
    └── <scene_item_name>      # Payload item: MessagePack (named) + Zstd
```

### 2.3 Struktur Direktori Bundel `.tesselstudio` (`group-scenes` + `child-group`)

```text
mall_kobar.tesselstudio/
├── studio/
│   ├── config                 # Studio config: kamera/bookmark, StudioRenderConfig (view-range & V-Fog), metadata schema
│   └── ref                    # Indeks pohon hierarki (group-scenes -> child-group -> item), NodeId <-> path, world_aabb, render/collision policy & dirty commit
└── group-scenes/
    ├── zona_f_showroom/               # group-scene #1
    │   ├── type_file                  # Misal: low-poly (struktur arsitektur ruangan)
    │   ├── lantai_dan_dinding         # Item langsung milik group-scene
    │   └── sports_coupe/              # child-group (hasil import dari sports_coupe.tessel / .glb / .obj)
    │       ├── type_file              # Misal: mid-poly (terisolasi dari parent)
    │       ├── rig                    # Opsional: 1 skeleton utuh milik child-group
    │       ├── animations/            # Opsional: klip animasi child-group
    │       └── body_dan_roda          # Item milik child-group
    └── papan_menu_digital/            # group-scene #2
        ├── type_file                  # Misal: pixel
        └── layar_promo                # Item PixelCanvas 2D
```

### 2.4 Invarian Penyimpanan & Import Bundel
1. **Larangan Nesting `.tesselstudio`:** `.tesselstudio` adalah kontainer *root assembly* teratas. Import ke `.tesselstudio` hanya menerima **`.glb`**, **`.obj`**, dan **`.tessel`** (dan menolak berkas/direktori `.tesselstudio`).
2. **Pemetaan `NodeId` Stabil di `studio/ref`:** `studio/ref` menjadi *source of truth* relasi `NodeId` ↔ *path* direktori, *parent-child*, *world AABB* akumulatif, dan titik *commit* atomik terakhir (tulis item yang berubah ke file sementara terlebih dahulu, lalu lakukan *atomic swap* pada `studio/ref`).
3. **Kesatuan Rig & Animasi:** File `rig` (1 *skeleton* utuh), *mesh* `scene_item_name`, dan `animations/<ani_name>` wajib berada di dalam satu `group-scene` atau `child-group` yang sama; *skeleton* tidak dipecah per *bone* dan tidak dipisah lintas grup.

---

## 3. Kontrak `type_file` Lintas Medium & Tier Geometri

Setiap `group-scene` (di `.tessel` maupun `.tesselstudio`) dan setiap `child-group` (di `.tesselstudio`) wajib memiliki file `type_file` yang mengunci **tepat satu nilai** berikut:

| Nilai `type_file` | Domain / Medium | Aturan & Batasan Isi Grup |
|---|---|---|
| **`pixel`** | 2D Pixel Art | Hanya berisi `PixelCanvas` berlapis (*frame-by-frame* hingga `4096×4096`). |
| **`voxel`** | 3D Voxel Volume | Hanya berisi `VoxelVolume` berbasis grid kubus (*chunk* `16×16×16` + *greedy meshing*). |
| **`low-poly`** | 3D Mesh (Low-Poly Murni) | Siluet tegas, dominan *flat/hard-edge*, tanpa *subdivision/sculpting* padat. |
| **`low-mid-poly`** | 3D Mesh (Low-to-Mid) | Batas atas *low-poly* (*bevel/chamfer* terbatas) tanpa kepadatan *mid-poly* penuh. |
| **`mid-poly`** | 3D Mesh (Mid-Poly) | *Bevel* halus, lekukan terdefinisi, dan kontrol *normal* rapi (bukan *sculpting* padat). |
| **`mid-high-poly`** | 3D Mesh (Mid-to-High) | Detail *hero asset* terstruktur dan *game-ready* (batas atas Tessel; `high-poly` jutaan poligon tetap *non-goal*). |

**Aturan Penegakan & Alur UI:**
- **Menu `Poly ▾` di `Tessel` (2 Entry-Point + 1-Klik Upgrade):** Dropdown `Poly ▾` pada toolbar **Tessel** cukup menampilkan **2 menu titik mulai** agar tidak membingungkan awal pembuatan aset:
  1. **`Low-Poly`** *(fondasi hard-edge & siluet hemat)* → dapat dinaikkan via tombol 1-klik **`Upgrade to Low-Mid-Poly`** di panel properti aset.
  2. **`Mid-Poly`** *(fondasi lekuk halus & bevel penuh)* → dapat dinaikkan via tombol 1-klik **`Upgrade to Mid-High-Poly`** di panel properti aset.
- **Lintas Medium & Tier di `Tessel Studio`:** **Tessel Studio** tidak membatasi *switcher* `Pixel` / `Voxel` / `Poly`—semua medium tampil bersamaan di satu 3D Assembly View, dan masing-masing `group-scene` atau `child-group` menyesuaikan `type_file`-nya sendiri (pencampuran medium/tier hanya dilarang di dalam satu folder grup yang sama).
- **Konversi Lintas Medium & Guardrail Ekspor:** Operasi konversi (mis. *extrude* `pixel` ke `voxel` atau *bake* `voxel` ke `low-poly`) menghasilkan `group-scene` atau `child-group` baru dengan `type_file` tujuan; alat AI/MCP memvalidasi `type_file` sebelum mutasi; dan saat ekspor ke *3rd party* (Godot 4 / Blender), setiap grup tetap membawa data material/warna/tekstur aslinya.

---

## 4. Sistem Riwayat Perubahan Dua Lapis: `tessel_change` ↔ `scene_change`

Untuk menjaga tumpukan *Undo/Redo* global tetap ramping pada *scene* besar sekaligus mendukung isolasi edit per grup, sistem riwayat dipisah menjadi dua lapisan:

### 4.1 Struktur Data Lokal (`scene_change`) & Global (`tessel_change`)

```rust
/// Disimpan terisolasi di dalam masing-masing group-scene / child-group (`scene_change`)
pub struct LocalTurnRecord {
    pub change_id: ChangeId,     // ID unik putaran (mis. 101, 102, 103)
    pub timestamp_ms: u64,       // Waktu eksekusi putaran (epoch ms)
    pub command: Command,        // Perintah yang dijalankan pada grup ini
    pub delta: UndoDelta,        // Payload delta geometri/voxel/pixel/rig
}

/// Disimpan ramping di level global studio (`tessel_change`) tanpa payload geometri
pub enum GlobalChangeNode {
    /// Mutasi tingkat studio (transform layout grup, import/delete grup, config view-range/fog)
    StudioGlobal {
        change_id: ChangeId,
        time_range_ms: [u64; 2], // [ts_ms, ts_ms]
        command: Command,
        delta: UndoDelta,
    },
    /// Referensi ringan ke rangkaian putaran berurutan pada satu group-scene / child-group
    SceneBurst {
        group_path: GroupPath,      // mis. "group-scenes/zona_f_showroom/sports_coupe"
        change_ids: Vec<ChangeId>,  // urutan ID putaran berurutan, mis. [101, 102, 103]
        active_len: usize,          // jumlah putaran yang masih aktif (belum di-undo)
        time_range_ms: [u64; 2],    // [waktu_putaran_awal_ms, waktu_putaran_akhir_ms]
    },
}
```

### 4.2 Aturan Pengelompokan Blok, *Undo/Redo*, dan *Truncation*
1. **Pemisahan Blok Non-Kontigu:** Putaran berurutan pada grup yang sama digabung ke dalam satu `SceneBurst`, tetapi jika diselingi grup lain akan dicatat sebagai blok baru. Contoh urutan **`Scene A (3 putaran) → Scene B (5 putaran) → Scene A (4 putaran)`** membentuk 3 blok di `tessel_change`:
   - Blok #1: `SceneBurst { group_path: "scene_a", change_ids: [101, 102, 103], active_len: 3, time_range_ms: [t_101, t_103] }`
   - Blok #2: `SceneBurst { group_path: "scene_b", change_ids: [201, 202, 203, 204, 205], active_len: 5, time_range_ms: [t_201, t_205] }`
   - Blok #3: `SceneBurst { group_path: "scene_a", change_ids: [104, 105, 106, 107], active_len: 4, time_range_ms: [t_104, t_107] }`
2. **Alur *Undo* Global:** Kursor membaca blok aktif paling akhir (`Blok #3`), mengambil `change_ids[active_len - 1]` (`107`), mendelegasikan *revert* ke `scene_change` milik `scene_a`, lalu menurunkan `active_len -= 1`. Saat `active_len == 0`, kursor otomatis mundur ke `Blok #2` (`scene_b`, mulai dari `205`), lalu setelah habis mundur ke `Blok #1` (`scene_a`, mulai dari `103`).
3. **Alur *Redo* & *History Truncation*:** Menekan *Redo* saat `active_len < change_ids.len()` menerapkan ulang `change_ids[active_len]` dan menaikkan `active_len += 1`. Jika muncul perubahan baru saat kursor berada di tengah *Undo*, sisa ekor `change_ids[active_len..]` dipangkas dari blok tersebut maupun `scene_change` terkait, `time_range_ms[1]` diperbarui ke *timestamp* putaran aktif terakhir, dan mutasi baru dicatat sebagai blok berikutnya.

### 4.3 Batas Putaran & Pengaman Mutasi Massal (`tessel_change`)
- **`max_targets` (`250–500` item/panggilan):** Membatasi jumlah target per eksekusi; jika terlampaui, mengembalikan `next_cursor` untuk dilanjutkan bertahap.
- **`gpu_rebuild_budget` (maks. `32` `ref`/`frame`):** Membatasi unggahan ulang buffer/mesh ke GPU per *frame* agar *viewport* dan *bridge* MCP tetap responsif.
- **`execution_deadline_ms` (`2500 ms`):** Menghentikan iterasi secara bersih sebelum batas *timeout* tunnel tercapai dan mengembalikan `next_cursor`.
- **`dry_run`:** Pratinjau daftar grup dan jumlah item terdampak sebelum mutasi massal dijalankan.

---

## 5. Alur Kerja `.tesselstudio`: Assembly → `View Renderer` Walkthrough & Unified Pipeline

### 5.1 Dua Tahap Kerja di `.tesselstudio` (Assembly vs `View Renderer`)

```text
[Tahap 1: Assembly / Penggabungan Modular]
  ├─ Import modul: .tessel | .glb | .obj (ditolak jika .tesselstudio)
  ├─ Susun posisi/rotasi/skala antar group-scenes & child-group
  └─ Render Struktural Ringan (NO texture, NO coloring berat, NO glass refraction, NO bloom)
          │
          ▼  (Klik tombol / masuk ke mode "View Renderer")
[Tahap 2: Mode View Renderer — Proses "Rendered" (Read-Only Inspection)]
  ├─ Semua fitur geometri aktif bersamaan: Poly (all tiers) + Voxel + Pixel
  ├─ MUTASI DIKUNCI TOTAL: Dilarang memindahkan, memutar, menskalakan, atau mengedit objek
  └─ Hanya 2 Helper Penelusuran yang aktif:
       ├─ 1. Camera Walk (Free-Cam): Bebas jalan/terbang & BISA TEMBUS DINDING (noclip)
       └─ 2. Spawn Character Helper (Player Sim): Ikut fisika/collision nyata
             ├─ Dinding TIDAK boleh ditembus (wall collision blocking)
             ├─ Tangga / ramp wajib diikuti cara naiknya (step-up & slope traversal)
             └─ Potensi lompat (jump + gravity + ground check untuk uji rintangan/platform)
```

**Aturan Ketat Mode `View Renderer` (`Rendered`):**
1. **Aktivasi Seluruh Medium:** Saat masuk ke mode `View Renderer`, seluruh node `Poly` (`low-poly` s.d. `mid-high-poly`), `Voxel`, dan `Pixel` di dalam `.tesselstudio` aktif dan ter-render bersamaan di *viewport* 3D (tetap menggunakan *clay/untextured structural shading* agar FPS maksimal).
2. **Penguncian Edit & Transformasi (*Strict Read-Only*):** Setelah proses `Rendered` aktif, seluruh gizmo transformasi, *drag* objek, penghapusan, maupun *command* mutasi posisi/geometri **diblokir sepenuhnya** hingga pengguna keluar dari mode `View Renderer` kembali ke mode Assembly.
3. **Helper #1 — `Camera Walk` (*Noclip*):** Memperluas `OrbitCamera::walk` (`WASD` / `Arrow` + `Shift` sprint + `Q/E` naik-turun) tanpa *collision* sehingga kreator bisa menembus tembok/lantai untuk memeriksa sambungan belakang modul atau rongga struktur.
4. **Helper #2 — `Spawn Character Helper` (*Grounded Physics Capsule*):**
   - Pengguna menempatkan/memunculkan karakter uji berbentuk kapsul/silinder ber-rig sederhana dengan ukuran standar manusia (mis. tinggi `1.75 m`, radius `0.30 m`).
   - **Collision Dinding (*Wall Slide & Block*):** Menggunakan uji tabrakan kapsul/raycast terhadap *mesh/voxel* dengan `collision_profile != None` (serta tembok `Occluder` / `TransparentDivider`) sehingga karakter tertahan dan meluncur di sepanjang dinding tanpa pernah menembus tembok.
   - **Navigasi Tangga & Tanjakan (*Step-Up & Slope*):** Mendukung *step-up height* (mis. maks `0.35 m` per anak tangga) dan batas sudut kemiringan (*max slope* `45°`) agar karakter otomatis menaiki/menuruni anak tangga dan *ramp* secara mulus—sekaligus langsung mengungkap jika ada anak tangga yang terlalu tinggi atau celah lantai.
   - **Potensi Lompat (*Jump & Gravity*):** Tombol `Space` memicu impuls vertikal ke atas (*jump velocity*) dengan gravitasi deterministik dan deteksi pendaratan (*ground check*) untuk menguji apakah pagar pembatas cukup aman atau apakah celah antar-platform bisa dilompati pemain.

### 5.2 Unified Composable Rendering Pipeline (`studio/config` + `studio/ref`)

Seluruh mekanisme optimasi render (**Clay/Untextured Structural Pass**, **Block Rendering**, **View-Range + V-Fog**, **Pembatas/Tembok Occluder & Zone Portal**, **Shadow Policy**, **Static Batching / Instancing**, serta **Collision Profile**) digabungkan menjadi **satu *pipeline* komposabel** pada tiap entri `RenderRefEntry` di `studio/ref` dan dikendalikan secara global oleh `StudioRenderConfig` di `studio/config`.

#### A. Skema Data Gabungan (`StudioRenderConfig` & `RenderRefEntry`)

```rust
/// Disimpan di `studio/config` — mengontrol pipeline ringan, jarak pandang & V-Fog
pub struct StudioRenderConfig {
    // 0. Mode Grafis Assembly/Inspection (default true di .tesselstudio)
    pub structural_clay_only: bool, // Bypass texture, coloring berat, glass refraction & bloom

    // 1. Default 3 Ring Jarak Pandang Global
    pub near_max_m: f32,            // default: 15.0 (Detail penuh sesuai type_file)
    pub mid_max_m: f32,             // default: 45.0 (Geometri utama, bayangan detail mati)
    pub far_max_m: f32,             // default: 100.0 (Struktur makro saja, prop kecil di-cull)
    pub cull_beyond_m: f32,         // default: 100.0 (Di luar batas ini dilewati GPU)

    // 2. Sinkronisasi V-Fog (terhubung ke PostProcessSettings Distance + Height Fog)
    pub fog_enabled: bool,
    pub fog_start_m: f32,           // diset sedikit sebelum transisi Mid->Far (mis. 40.0 m)
    pub fog_density: f32,           // kepekatan kabut jarak agar batas cull mulus tanpa pop-in
    pub fog_height_falloff: f32,    // kabut vertikal antar-lantai / ketinggian
    pub fog_color: [f32; 3],
}

/// Peran pembatas/tembok dalam Occlusion & Transparency Pass
pub enum OccluderRole {
    /// Tembok masif / lantai / core lift yang memblokir pandangan objek di belakangnya
    Occluder,
    /// Kaca / pagar balkon / void atrium: transparan, TIDAK memblokir objek di baliknya
    TransparentDivider,
    /// Isi ruangan / tenant / prop yang otomatis di-cull jika tertutup Occluder
    Occludee,
    /// Tidak ikut perhitungan occlusion (mis. elemen langit / landmark luar)
    IgnoreOcclusion,
}

/// Strategi penggabungan draw call & mapping Godot 4
pub enum BatchingMode {
    None,
    StaticBatch, // Gabung mesh statis sejenis dalam satu blok/zona
    Instanced,   // Objek berulang (kursi, tiang, lampu) -> MultiMeshInstance3D di Godot
}

/// Profil collision untuk Spawn Character Helper di Tessel & ekspor Godot 4
pub enum CollisionProfile {
    None,
    StaticTrimesh, // Tembok, lantai, tangga
    ConvexOrBox,   // Prop fisik / kendaraan
}

/// Disimpan per group-scene / child-group di `studio/ref` — menggabungkan semua fungsi render
pub struct RenderRefEntry {
    pub group_path: GroupPath,
    pub zone_id: String,                          // 1. Block Rendering: pengelompokan zona/lantai
    pub world_aabb: [[f32; 3]; 2],                // AABB akumulatif parent -> child-group
    pub macro_landmark: bool,                     // Tetap tampil dari jauh meski melewati batas prop kecil
    pub occluder_role: OccluderRole,              // 3. Pembatas/Tembok & Transparansi
    pub view_range_override: Option<[f32; 3]>,    // 2. Override jarak [near, mid, far] per grup
    pub cast_shadow: bool,                        // 4. Kontrol shadow caster per grup
    pub receive_shadow: bool,
    pub shadow_cull_distance_m: f32,              // Matikan bayangan jauh agar shadow map 2048px hemat
    pub batching_mode: BatchingMode,              // Penggabungan draw call / instancing
    pub collision_profile: CollisionProfile,      // Collider untuk Spawn Character Helper & Godot 4
}
```

#### B. Urutan Evaluasi Gabungan Per-Frame (Tanpa Saling Bertabrakan)
1. **Structural Clay Pass (`structural_clay_only == true`):** Mem-bypass *texture sampling*, *glass refraction*, dan *post-process bloom* sehingga GPU hanya merender *flat/smooth clay shading* berkecepatan tinggi.
2. **Isolasi Rebuild & `gpu_rebuild_budget` (`<= 32 ref/frame`):** Mengubah *fog*/pencahayaan di `studio/config` hanya memperbarui *uniform* lingkungan; mengubah item hanya me-*rebuild* buffer GPU dan mengecek *z-fighting* pada `RenderRefEntry` yang bertanda `dirty`.
3. **Zone & Portal Culling (`zone_id` + `connected_zones`):** Jika kamera berada di dalam ruangan tertutup (`zone_id`) yang tidak memiliki *portal* terbuka ke zona lain, blok di zona terisolasi langsung dilewati.
4. **Frustum & View-Range Ring Culling + V-Fog:** Menguji `world_aabb` terhadap frustum kamera dan jarak pandang (`view_range_override` atau `StudioRenderConfig` global: **Near `0–15 m`** → **Mid `15–45 m`** → **Far `45–100 m`** → **Cull `> 100 m`**, kecuali `macro_landmark == true`). *V-Fog* (`fog_start_m` + `fog_height_falloff`) membaurkan batas **Mid → Far** secara halus.
5. **Wall Occlusion & Transparent Divider Pass (`occluder_role`):** Grup bertanda `Occluder` menggugurkan `Occludee` di belakangnya, sedangkan `TransparentDivider` (kaca/pagar/void) tidak memblokir objek di belakangnya.
6. **Shadow Culling & Batching/Instancing Execution:** Grup yang lolos tahap 1–5 dirender menggunakan `StaticBatch` atau `Instanced` draw call, dengan `cast_shadow` otomatis dimatikan bila jarak kamera melebihi `shadow_cull_distance_m`.

### 5.3 Pemisahan Antarmuka GUI: `Tessel` vs `Tessel Studio` (`MF5d`)

- **Toolbar `New` (Pemilihan Lingkungan Kerja):**
  - **`New → Tessel` (`.tessel`):** Membuka editor aset mandiri dengan mode switcher **`Pixel` | `Voxel` | `Poly ▾` | `Character`** dan alat authoring lengkap (*brush*, *sculpt*, *rig/IK*, *coloring*, *texturing*, *glass*, *NPR*).
  - **`New → Tessel Studio` (`.tesselstudio`):** Membuka workspace perakitan proyek yang sepenuhnya terpisah—menghilangkan mode switcher `Pixel`/`Voxel`/`Poly` karena seluruh medium tampil bersamaan dan tiap `group-scene` / `child-group` mengatur `type_file`-nya sendiri.
- **Toolbar & Helper Khusus `Tessel Studio`:**
  - **Import Asset Helper:** Impor `.tessel`, `.glb`, dan `.obj` ke main `group-scene` atau `child-group` terpilih (menolak nested `.tesselstudio`).
  - **Group & Render Policy Helper:** Pengaturan `type_file`, `zone_id` (*Block Rendering*), `occluder_role` (`Occluder` vs `TransparentDivider`), `view_range_override`, dan `collision_profile` per grup.
  - **Assembly Transform & Snap Helper:** Penempatan modul di atas *structural clay pass* (tanpa beban tekstur/coloring/glass/bloom).
  - **Viewport & Walkthrough Helpers:** Tombol **`View Renderer` (`Rendered`)** (*read-only* total: `Camera Walk` *noclip* + `Spawn Character Helper` fisik) serta **Bottom-Right Camera Helper Dock** (`[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]` + *Bounded Pan*).

---

## 6. Migrasi Format Lama (Converter), Import Aset & Ekspor ke 3rd Party (Godot 4)

1. **Converter `.tessel` Lama (v1/v2) → Format `.tessel` Baru:**
   - File `.tessel` v1/v2 (ZIP Deflate + JSON) ditolak oleh *loader* utama dan diarahkan ke **Converter** (auto-detect saat *Open* maupun CLI/GUI *Batch Converter*).
   - Converter wajib membuat cadangan otomatis (`.bak`), mengonversi serialisasi ke `MessagePack` *named* + `Zstd`, mendeteksi medium dominan untuk mengisi `type_file` (atau memecah *scene* campuran lama menjadi beberapa `.tessel` terpisah), serta membersihkan indeks *palette*.
2. **Import `.tessel`, `.glb`, & `.obj` (Aturan Penempatan Grup & Konversi):**
   - **Anti-`.tesselstudio`:** `.tesselstudio` hanya menerima import **`.tessel`**, **`.glb`**, dan **`.obj`**; percobaan mengimpor bundel `.tesselstudio` ke dalam `.tesselstudio` ditolak secara eksplisit (`IoError::UnsupportedNestedStudioImport`).
   - **Penempatan Kontekstual di `.tesselstudio` (Main Group vs `child-group`):**
     - **Tanpa *parent* terpilih (default / *root*):** Otomatis membuat **main `group-scene` baru** di `group-scenes/<nama_aset>/`.
     - **Saat `group-scene` induk sedang dipilih/fokus:** Otomatis masuk sebagai **`child-group`** di `group-scenes/<parent>/<nama_aset>/` dengan `type_file` tersendiri yang terisolasi dari *parent*-nya (disertai opsi *override* eksplisit di dialog GUI & parameter MCP).
   - **Import ke `.tessel` Mandiri:** Karena `.tessel` dikunci hanya memiliki **1 `group-scene`** tanpa `child-group`, hasil konversi `.glb`/`.obj` langsung ditambahkan sebagai item (`<scene_item_name>`) di dalam satu-satunya `group-scene/` milik file `.tessel` tersebut.
   - **1 File = 1 Unit Grup & Preservasi Material Ekspor:**
     - Seluruh sub-bagian *mesh* di dalam satu berkas `.glb`/`.obj` tetap disatukan menjadi item-item di dalam **satu** grup hasil impor (tidak dipecah menjadi banyak `group-scene` terpisah) agar kontrak `type_file` (ditetapkan ke `low-poly`..`mid-high-poly`, menolak *high-poly*) dan blok *undo* `tessel_change` tetap utuh.
     - Skeleton dan klip animasi bawaan `.glb` dikonversi menjadi 1 file `rig` utuh dan folder `animations/` di dalam grup yang sama.
     - Data warna PBR, *texture*, dan *glass* asli dari `.glb` tetap disimpan pada *payload* item (`MessagePack` + `Zstd`) agar utuh saat ekspor ke Godot 4 / Blender, namun tetap di-bypass pada tampilan *structural clay* selama berada di `.tesselstudio`.
3. **Ekspor Modular ke 3rd Party (Godot 4 / Blender):**
   - Setelah *live view* dan uji `Spawn Character Helper` di `.tesselstudio` dinyatakan lolos tanpa cacat geometri, setiap `group-scene` atau `child-group` dapat diekspor secara modular ke **`.glb`** (mengembalikan *texture*, *coloring/PBR*, *glass*, *normal*, rig/animasi penuh milik aset aslinya, ditambah *manifest* transform, `visibility_range`, dan `collision_profile` ke Godot 4) atau **`.obj`**.

---

## 7. Matriks Roadmap, Model Routing & Rincian Eksekusi (`MF1a`–`MF6`)

### 7.1 Tabel Matriks Fase & Routing Model (`plan-model-routing-v1`)

| Sub-Fase | Ruang Lingkup & Deliverables Utama | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **MF1a** | **CoW State & Cached Bounds (`tessel-core`):** `Arc` Copy-on-Write pada `VoxelChunk`/`LowPolyMesh`/`MeshTexture`, preservasi `MeshVersion` & `VoxelChunkVersions` saat `Clone`, `cached_local_bounds`, & monotonic `u64` generation counters (`A1`, `A2`, `A4`) | 1 (`core`) | `false` | `medium` | `low` | **`hydrogen`** | **`medium`** | **`DONE`** |
| **MF1b** | **Binary Greedy Meshing (`tessel-core`):** `18×18×18` padded stack staging array (1× salin chunk + 6 tetangga) & `u16` bitmask greedy merge tanpa alokasi heap per slice (`B6`) | 1 (`core`) | `false` | `medium` | `low` | **`hydrogen`** | **`medium`** | **`DONE`** |
| **MF1c** | **Modular Contracts, Two-Level BVH & Two-Tier History (`tessel-core`):** `GroupTypeFile` (6 nilai), `GroupPath`, `StudioRenderConfig`, `RenderRefEntry`, `ViewRenderer` read-only lock, Two-Level BVH persisten (`Arc<MeshBvh>`), `tessel_change` (`SceneBurst`) ↔ `scene_change` (`LocalTurnRecord`) + byte cap & Delta-Journal batch rollback (`O3`, `A5`, `A7`, `B1`) | 1 (`core`) | `true` | `high` | `high` | **`neon`** | **`xhigh`** | **`DONE`** |
| **MF2a** | **Modular Bundle I/O `MessagePack + Zstd` (`tessel-io`):** Direktori `.tessel` (1 `group-scene` tanpa `child-group`) & `.tesselstudio` (`group-scenes/` + `child-group`, `studio/config`, `studio/ref`), `rmp_serde::to_vec_named` + `Zstd`, parallel decode, write-only-dirty + atomic swap, & penolakan v1/v2 di loader utama (`A8`, `O7`) | 1 (`io`) | `true` | `high` | `high` | **`neon`** | **`high`** | **`DONE`** |
| **MF2b** | **Legacy `.tessel` v1/v2 Converter (`tessel-io`):** Deteksi header ZIP+JSON v1/v2, pembuatan backup `.bak` otomatis, konversi ke `.tessel` v3 atau pemecahan campuran ke `.tesselstudio` `group-scenes/`, & pembersihan palette | 1 (`io`) | `false` | `medium` | `low` | **`hydrogen`** | **`medium`** | **`DONE`** |
| **MF3** | **Contextual Module Import & Deduplicated `.glb` Export (`tessel-io`, `tessel-core`):** Import `.tessel`/`.glb`/`.obj` ke main `group-scene` atau `child-group` terpilih (menolak nested `.tesselstudio`), remap `NodeId` & palette; export modular `.glb`/`.obj` dengan vertex index deduplication, PNG cache, `KHR_mesh_quantization`, & manifest Godot 4 (`B7`) | 2 (`io`, `core`) | `true` | `high` | `high` | **`neon`** | **`high`** | **`DONE`** |
| **MF4a** | **Render Fast-Path, Back-Face Culling & Selected Wireframe (`tessel-render`):** Ganti per-frame `hash_render_settings` dengan `u64` generation check, pisah pipeline `opaque_culled` (`Face::Back`) vs `opaque_double_sided`, & batasi wireframe ke grup terpilih pada scene padat (`A3`, `B3`, `O5`) | 1 (`render`) | `false` | `medium` | `low` | **`hydrogen`** | **`medium`** | **`DONE`** |
| **MF4b** | **Structural Clay Shader, Packed Vertex & GPU Instancing (`tessel-render` + WGSL):** Pipeline terpisah `structural_clay.wgsl` (bypass tekstur/glass/bloom), packed `StudioVertex3D` (44B) + `StructuralVertex` (24B), per-group local vertex arena + GPU `ModelMatrix` storage buffer, & hardware GPU instancing (`A6`, `O1`, `O2`, `B4`, `B5`) | 1 (`render`) | `false` | `high` | `high` | **`neon`** | **`xhigh`** | **`DONE`** |
| **MF4c** | **Unified Culling Pipeline & Near+Mid Shadow Frustum (`tessel-render`, `tessel-core`):** Evaluasi `Zone/Portal`, `3-Ring View-Range + V-Fog`, `Wall Occluder vs TransparentDivider`, Near+Mid shadow map frustum (`0–45m`), & `<= 32 ref/frame` rebuild budget (`O6`, `O7`) | 2 (`render`, `core`) | `false` | `high` | `high` | **`neon`** | **`high`** | **`DONE`** |
| **MF5a** | **Bounded Pan & Bottom-Right Camera Helper Dock (`tessel-render`, `tessel-app`):** `OrbitCamera::pan_bounded` terkalibrasi FOV/tinggi layar dalam `PanBounds` scene + kunci sumbu (`Free`, `Horizontal XZ`, `Vertical Y`) & dock kanan bawah **`[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]`** | 2 (`render`, `app`) | `false` | `medium` | `low` | **`neon`** | **`medium`** | **`DONE`** |
| **MF5b** | **Outliner Tree Cache & Virtual Scrolling (`tessel-app`):** Cache `OutlinerRow` per `(scene_uid, revision, collapsed_hash)` & virtual scrolling `egui::ScrollArea::show_rows` pada Scene Outliner & Rig Target Objects (`B2`) | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | **`low`** | **`DONE`** |
| **MF5c** | **Studio UX, Virtual Studio 3-Stage & `View Renderer` Walkthrough (`tessel-app`, `tessel-core`):** Open/Save bundel direktori, dialog Converter, Main Studio ↔ Virtual Studio 3-tahap, mode `View Renderer` (`Rendered`, Poly+Voxel+Pixel aktif, read-only lock total), `Camera Walk` noclip, & `Spawn Character Helper` fisik (wall collision, stair step-up, jump) | 2 (`app`, `core`) | `false` | `high` | `high` | **`neon`** | **`xhigh`** | **`DONE`** |
| **MF5d** | **GUI Workspace Split `Tessel` vs `Tessel Studio` & `Poly ▾` 2-Menu + Upgrade (`tessel-app`, `tessel-core`):** Toolbar `New` memunculkan pilihan `Tessel` (`.tessel`) vs `Tessel Studio` (`.tesselstudio`); di `Tessel`, dropdown `Poly ▾` berisi 2 entry-point (`Low-Poly` & `Mid-Poly`) + tombol 1-klik `Upgrade to Low-Mid-Poly` / `Upgrade to Mid-High-Poly`; di `Tessel Studio`, hilangkan switcher Pixel/Voxel/Poly (semua medium tampil terpadu, `group`/`child-group` menyesuaikan `type_file`) & tampilkan toolbar/helper khusus (Import Asset, Group/Zone/Occluder config, Assembly Transform/Snap, & `View Renderer`) | 2 (`app`, `core`) | `true` | `medium` | `low` | **`neon`** | **`medium`** | **`DONE`** |
| **MF6** | **Global `tessel_change`, Paginated `scene_inspect` & MCP Guards (`tessel-ai`, `tessel-core`):** Tool `tessel_change` dengan `max_targets`/`execution_deadline_ms`/`next_cursor`/`dry_run`, `project_import_module`, `project_convert_legacy`, `viewport_set_view_renderer`, paginated `scene_inspect` dari `studio/ref` (`B8`), penegakan `type_file` & `View Renderer` read-only lock di semua MCP tools | 2 (`ai`, `core`) | `true` | `high` | `high` | **`neon`** | **`high`** | **`DONE`** |

### 7.2 Penugasan Model & Urutan Eksekusi Terpadu (`Wave 1` → `Wave 4`)

Untuk menjaga kepatuhan penuh terhadap `docs/conventions.md` (SRP & headless purity `tessel-core`) serta menghindari konflik merge lintas crate, eksekusi diurutkan dalam **4 gelombang**:

1. **Wave 1 — Fondasi `tessel-core` (Zero-Copy, Meshing Cepat & Kontrak Modular):**
   - **`hydrogen`**: Jalankan **`MF1a`** (*Arc CoW* + *cached `local_bounds`* + *generation counters*) dan **`MF1b`** (*18×18×18 padded Binary Greedy Meshing*) secara paralel atau berurutan.
   - **`neon`**: Jalankan **`MF1c`** (*GroupTypeFile*, `GroupPath`, Two-Level BVH, `ViewRenderer` lock, dan two-tier `tessel_change` ↔ `scene_change`).
2. **Wave 2 — Storage `tessel-io` & Import/Export Modular:**
   - **`neon`**: Jalankan **`MF2a`** (bundel `MessagePack + Zstd` `.tessel` & `.tesselstudio` + *atomic swap* `studio/ref`), lalu **`MF3`** (*contextual import* `.tessel`/`.glb`/`.obj` + *deduplicated* `.glb` export).
   - **`hydrogen`**: Jalankan **`MF2b`** (*Converter* `.tessel` v1/v2 dengan `.bak` backup) setelah kontrak bundel `MF2a` tersedia.
3. **Wave 3 — Pipeline GPU `tessel-render`:**
   - **`hydrogen`**: Jalankan **`MF4a`** ($O(1)$ settings check, `opaque_culled` vs `opaque_double_sided`, dan *Selected-Only Wireframe*).
   - **`neon`**: Jalankan **`MF4b`** (`structural_clay.wgsl`, packed vertex `44B`/`24B`, per-group arena + GPU `ModelMatrix`, dan hardware instancing), dilanjutkan **`MF4c`** (*Unified Culling* + Near+Mid shadow frustum).
4. **Wave 4 — Antarmuka `tessel-app` & Integrasi MCP `tessel-ai`:**
   - **`hydrogen`**: Jalankan **`MF5b`** (*Cached Outliner Tree Rows* + `ScrollArea::show_rows`).
   - **`neon`**: Jalankan **`MF5d`** (pemisahan toolbar `New → Tessel` vs `Tessel Studio`, menu `Poly ▾` 2-entry + 1-klik Upgrade, & toolbar/helper khusus `Tessel Studio`), **`MF5a`** (*Bounded Pan* + *Bottom-Right Camera Helper Dock*), **`MF5c`** (*Converter UI*, *Virtual Studio*, & `View Renderer` walkthrough), serta **`MF6`** (`tessel_change`, paginated `scene_inspect`, & MCP guards).

---

## 8. Verification Gates (Selaras `docs/testing-strategy.md` & `docs/conventions.md`)

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` *(termasuk roundtrip Undo/Redo `tessel_change` ↔ `scene_change`, parse-back `.glb`, dan reject nested `.tesselstudio`)*
4. `cargo tree -p tessel-core` *(verifikasi headless invariant: hanya `glam`, `serde`, `thiserror` — nol `wgpu`/`egui`/`tokio`)*
5. `cargo bench -p tessel-core` *(verifikasi target `MF1b` greedy mesh 1 chunk `< 0.5 ms` sesuai `docs/testing-strategy.md` §3)*
6. `knl-view sources sync`
