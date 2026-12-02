# Post-v5.9 Camera Walk Tool (WASD & Arrow Keys) Plan

**Status:** `DONE` (`CW1–CW2: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: low
risk: low
required_model: neon
```

> **Catatan Routing:** Secara keseluruhan plan memiliki `required_model: neon` karena menyentuh 2 crate (`tessel-render` dan `tessel-app`). Namun setiap sub-fase terisolasi pada 1 crate dengan `contract_change: false`, `complexity: low`, dan `risk: low`, sehingga masing-masing sub-fase dapat dieksekusi oleh **`hydrogen`** secara berurutan (`CW1` → `CW2`).

---

## 1. Konteks & Tujuan

Saat ini navigasi kamera 3D di **Tessel** (`OrbitCamera` di `crates/tessel-render/src/camera.rs` dan HUD viewport di `crates/tessel-app/src/ui/viewport.rs`) baru mendukung:
- **Handfree (`LMB Drag` orbit)**, **Pan View (`LMB Drag` / `MMB Drag` pan)**, **Zoom (`Scroll`)**, dan **Focus (`F`)**.
- Belum tersedia tool **Camera Walk** untuk menelusuri scene 3D secara langsung menggunakan keyboard (**`W` / `A` / `S` / `D`** maupun tombol panah **`ArrowUp` / `ArrowDown` / `ArrowLeft` / `ArrowRight`**).

Menambahkan **Camera Walk** sebagai mode navigasi eksplisit di HUD viewport kanan-atas (sejajar dengan `Select`, `Handfree`, dan `Pan View`) memastikan:
1. Input **`W/A/S/D`** dan **`ArrowUp/ArrowDown/ArrowLeft/ArrowRight`** hanya mengambil alih kontrol gerak kamera saat mode **Walk** aktif (dan `!ctx.wants_keyboard_input()`), sehingga tidak bentrok dengan shortcut authoring seperti `S` (*Scale* di Low-Poly) atau `ArrowLeft`/`ArrowRight` (*Step Frame* di Character/Pixel).
2. State kamera tetap murni di `OrbitCamera` (`tessel-render`) tanpa mengubah `Command` bus, format `.tessel`, skema MCP, atau Undo/Redo stack.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **CW1** | Tambah `OrbitCamera::walk(forward, right)` (gerak horizontal XZ berbasis `yaw`) & unit test di `crates/tessel-render/src/camera.rs` | 1 (`tessel-render`) | `false` | `low` | `low` | **`hydrogen`** (`DONE`) |
| **CW2** | Tambah mode **Walk (`walk_view`)** di HUD viewport (`viewport.rs`), loop input keyboard `WASD` + `Arrow` + `Shift` sprint (`app.rs`), `status_bar.rs`, `command_palette.rs`, & `shortcuts_dialog.rs` | 1 (`tessel-app`) | `false` | `low` | `low` | **`hydrogen`** (`DONE`) |

---

## 3. Rincian Eksekusi per Fase

### Fase CW1 — `OrbitCamera::walk` (`tessel-render`) (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: low`
- **Deliverables**:
  1. **`crates/tessel-render/src/camera.rs`**:
     - Tambah method `pub fn walk(&mut self, forward_delta: f32, right_delta: f32)`:
       - Validasi `is_finite()` pada kedua delta (abaikan jika NaN/Inf).
       - Hitung vektor arah horizontal (bidang XZ, `Y = 0`) dari `self.yaw`:
         - `forward = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos()).normalize_or_zero()`
         - `right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin()).normalize_or_zero()`
       - Skalakan langkah secara proporsional terhadap `self.safe_distance()` (dengan batas minimum agar tetap terasa responsif saat dekat objek) dan geser `self.target += (forward * forward_delta + right * right_delta) * scale`.
     - Tambah unit test di `camera.rs` untuk memverifikasi arah gerak maju/mundur/strafe pada berbagai nilai `yaw` serta menjaga koordinat `Y` tetap konstan.

### Fase CW2 — HUD Mode Walk, Input WASD/Arrow & Dokumentasi UI (`tessel-app`) (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: low`
- **Deliverables**:
  1. **`crates/tessel-app/src/app.rs`**:
     - Tambah state `walk_view: bool` pada `StudioState` (saling eksklusif dengan mode `Pan View` dan `Select`, serta di-reset ke `false` saat masuk mode 2D `AppMode::Pixel` atau menekan `Esc`).
     - Saat `walk_view == true`, mode 3D aktif, dan `!ctx.wants_keyboard_input()`:
       - Baca input kontinu (`ctx.input(|i| i.key_down(...))`) menggunakan `dt` frame (`stable_dt.min(0.1)`):
         - `W` / `ArrowUp`: `forward += 1.0`
         - `S` / `ArrowDown`: `forward -= 1.0`
         - `D` / `ArrowRight`: `right += 1.0`
         - `A` / `ArrowLeft`: `right -= 1.0`
       - Modifier `Shift`: kalikan kecepatan jalan (mis. `2.5x`) untuk navigasi cepat di scene besar.
       - Panggil `camera.walk(forward * speed * dt, right * speed * dt)` dan minta `ctx.request_repaint()` selama tombol masih ditekan agar pergerakan mulus.
  2. **`crates/tessel-app/src/ui/viewport.rs` & `icons.rs`**:
     - Tambah tombol pill **Walk** pada kontrol navigasi viewport 3D kanan-atas (mengaktifkan `walk_view`, mengizinkan `LMB Drag` / `RMB Drag` untuk *look/orbit* sambil berjalan, dan menonaktifkan manipulasi gizmo objek saat `walk_view` aktif).
  3. **`crates/tessel-app/src/ui/status_bar.rs`, `command_palette.rs`, & `shortcuts_dialog.rs`**:
     - Tampilkan badge status `WALK` dan hint `WASD / Arrows Walk · Shift Sprint · Drag Look · Esc Exit` di `status_bar.rs`.
     - Tambah aksi **Toggle Camera Walk** di `command_palette.rs`.
     - Dokumentasikan kontrol **Camera Walk (`WASD / Arrow Keys`)** di `shortcuts_dialog.rs` dan sinkronkan `.knowledges/features/studio-ui/keymap-and-camera.md` setelah implementasi selesai.
