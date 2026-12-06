# Roast: Pemisahan Workspace GUI `Tessel` vs `Tessel Studio`, Toolbar `New`, & Menu `Poly` 2-Entry + Upgrade (2026-12-04)

- **Severity:** `P1` (`URGENT`)
- **Class:** `UX` / `ARCH`
- **Status:** `CLOSED / FIXED` (implemented in Phase `MF5d`)

Tanggal: 2026-12-04.
Lokasi kode terkait:
- `show_top_bar` di [top_bar.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs#L42-L95)
- `show_toolbar` di [toolbar.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/toolbar.rs)
- `TabSession` & `NewProjectKind` di [tabs.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/tabs.rs#L84-L150)

---

## 1. Ringkasan Masalah

Saat ini antarmuka GUI hanya mengenal satu bentuk workspace editor aset (`AppMode::{Pixel, Voxel, LowPoly, Character}`) dengan satu tombol `New project` (`top_bar.rs:47`) dan satu tombol langsung `Low-Poly` (`top_bar.rs:82-92`):

1. **Toolbar `New` Belum Memisahkan `Tessel` vs `Tessel Studio`:** Pengguna tidak bisa memilih saat membuat proyek baru apakah ingin membuka **Tessel** (editor aset tunggal `.tessel`) atau **Tessel Studio** (ruang perakitan modular `.tesselstudio`).
2. **Mode Switcher `Pixel | Voxel | Poly | Character` Tidak Relevan di `Tessel Studio`:** Di dalam `.tesselstudio`, semua medium (`pixel`, `voxel`, `low-poly`..`mid-high-poly`) hidup bersamaan dalam satu 3D Assembly View dan tiap `group-scene` / `child-group` menyesuaikan `type_file`-nya masing-masing. Menampilkan switcher `Pixel`/`Voxel`/`Poly` milik editor aset justru membingungkan, sementara `Tessel Studio` membutuhkan **toolbar & helper tool tersendiri** (Import Asset `.tessel`/`.glb`/`.obj`, Group/Child-Group `type_file` & Zone/Occluder config, Assembly Transform/Snap, *structural clay* pass, *Bottom-Right Camera Helper Dock*, dan mode `View Renderer`).
3. **Toolbar `Poly` di `Tessel` Hanya Punya 1 Tombol Langsung (`Low-Poly`):** Tidak ada pilihan memulai dari **`Mid-Poly`**, dan jika seluruh 4 tier (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) ditaruh sekaligus di dropdown utama akan membuat toolbar penuh dan membingungkan titik awal pembuatan aset.

---

## 2. Keputusan Desain & UX Target (`URGENT / P0`)

### A. Toolbar `New` → Pilihan Eksplisit `Tessel` vs `Tessel Studio`
- Menekan tombol **`New`** di `top_bar.rs` menampilkan pilihan dua lingkungan kerja terpisah (atau otomatis mengarahkan saat membuka file `.tessel` vs `.tesselstudio`):
  1. **`New → Tessel` (Asset Editor — `.tessel`):** Workspace authoring satu aset mandiri (`1 group-scene` tanpa `child-group`) dengan mode switcher **`Pixel` | `Voxel` | `Poly ▾` | `Character`**.
  2. **`New → Tessel Studio` (Modular Assembly & Walkthrough — `.tesselstudio`):** Workspace perakitan proyek multi-grup (`group-scenes/` + `child-group`) tanpa pembatas switcher Pixel/Voxel/Poly—seluruh medium dirender terpadu dalam 3D Assembly View dan masing-masing `group` / `child-group` menyesuaikan `type_file`-nya sendiri.

### B. Menu `Poly ▾` di `Tessel`: 2 Entry-Point + Jalur Upgrade 1-Klik
- Dropdown **`Poly ▾`** pada toolbar **Tessel** cukup menampilkan **2 menu titik mulai (*entry point*)**:
  1. **`Low-Poly`** *(fondasi hard-edge & siluet hemat poligon)* → di panel properti aset tersedia tombol **`Upgrade to Low-Mid-Poly`** saat membutuhkan *bevel/chamfer* terbatas tanpa melewati batas kepadatan.
  2. **`Mid-Poly`** *(fondasi lekuk halus, bevel penuh & kontrol normal)* → di panel properti aset tersedia tombol **`Upgrade to Mid-High-Poly`** saat membutuhkan detail *hero asset* terstruktur.
- Keempat nilai `type_file` (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) tetap ditegakkan secara ketat oleh guardrail AI/MCP dan dibawa otomatis saat aset `.tessel` diimpor ke `.tesselstudio`.

### C. Toolbar & Helper Khusus `Tessel Studio` (Terpisah dari `Tessel`)
Saat tab aktif berjenis **`Tessel Studio`**, `top_bar.rs` dan `toolbar.rs` mengganti alat authoring aset dengan seperangkat alat perakitan & inspeksi khusus:
- **Import Asset Helper:** Impor `.tessel`, `.glb`, dan `.obj` ke main `group-scene` atau `child-group` terpilih (menolak nested `.tesselstudio`).
- **Group & `type_file` / Render Policy Helper:** Pengaturan `type_file` per `group`/`child-group`, `zone_id` (Block Rendering), `occluder_role` (`Occluder` tembok vs `TransparentDivider` kaca), `view_range_override`, dan `collision_profile`.
- **Assembly Transform & Snap Helper:** Geser/putar/skala modul di atas *structural clay pass* (tanpa beban tekstur, coloring berat, glass refraction, & bloom).
- **Mode `View Renderer` (`Rendered`) + Walkthrough Helpers:** Mengaktifkan seluruh medium (`Poly` + `Voxel` + `Pixel`) bersamaan, mengunci seluruh pemindahan/edit objek (*strict read-only*), dan menyediakan **`Camera Walk`** (*noclip* tembus dinding) + **`Spawn Character Helper`** (kapsul fisik anti-tembus dinding, mengikuti tangga/ramp, & lompat), dilengkapi **Bottom-Right Camera Helper Dock** (`[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]`).

Ditautkan sebagai **`URGENT / P0`** ke [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md) (`Phase MF5d`).
