# Roast: Unbounded Free Pan Kamera 3D & Kebutuhan Helper Tool Kanan Bawah (2026-12-04)

- **Severity:** `P2`
- **Class:** `UX` / `BUG`

Tanggal: 2026-12-04.
Laporan dari user:
1. GUI *pan* kamera 3D saat ini tidak memiliki batasan (*free pan* tanpa batas spasial)—geser sedikit langsung lari jauh ke atas, ke bawah, ke kiri, maupun ke kanan, terutama pada *scene* besar.
2. Dibutuhkan *floating helper tool* di pojok kanan bawah viewport dengan 4 kontrol eksplisit: **`[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]`**.

Lokasi kode terkait:
- `OrbitCamera::pan` dan `MAX_CAMERA_DISTANCE` di [camera.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L20-L134)
- `handle_3d_viewport_input`, `show_viewport_hud`, dan `draw_camera_compass` di [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L675-L685)
- `ToolIcon` di [icons.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/icons.rs#L11-L165)

---

## 1. Ringkasan Masalah

Navigasi *pan* 3D di Tessel Studio saat ini hanya menyediakan satu mode *free pan* diagonal (`right` + `up`) tanpa batas area (*unbounded*) dan dengan sensitivitas linear terhadap `camera.distance` (`MAX_CAMERA_DISTANCE = 1000.0`). Pada *scene* bertingkat atau skala besar (seperti interior mal multi-lantai), geseran mouse kecil langsung menggeser `camera.target` puluhan meter keluar dari bangunan sekaligus mengubah ketinggian `Y` secara tidak sengaja.

---

## 2. Bukti Kode & Akar Masalah

### A. `camera.target` Tidak Memiliki Batas Spasial (*Unbounded Pan*)
- Pada `OrbitCamera::pan` ([camera.rs:125-134](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L125-L134)):
  ```rust
  let forward = (self.target - self.position()).normalize_or_zero();
  let right = forward.cross(Vec3::Y).normalize_or_zero();
  let up = right.cross(forward).normalize_or_zero();
  let scale = self.safe_distance() * 0.0018;
  self.target += (-right * delta_x + up * delta_y) * scale;
  ```
- Tidak ada `clamp` pada `self.target` terhadap *bounding box* scene (`scene_world_bounds`) maupun batas dunia maksimum.
- Karena `MAX_CAMERA_DISTANCE = 1000.0`, saat kamera berada di jarak jauh (`500–1000 m`), faktor `scale = self.safe_distance() * 0.0018` menghasilkan perpindahan **`0.9–1.8 meter` per piksel drag**, tanpa kalibrasi terhadap `fov_y_radians` maupun tinggi viewport piksel, serta tanpa batas lonjakan `drag_delta` per frame.

### B. Pergeseran Diagonal Tidak Terkunci Sumbu (Horizontal vs Vertikal)
- `OrbitCamera::pan` selalu menggabungkan komponen `-right * delta_x` dan `+up * delta_y` sekaligus.
- Pada sudut pandang miring (*iso* / perspektif 3/4), vektor `up` memiliki komponen sumbu `Y` dunia sekaligus sumbu mendatar `XZ`. Akibatnya, menarik mouse ke kiri/kanan/atas/bawah untuk menyusuri satu lantai ikut mengubah elevasi `Y` (naik-turun lantai), dan sebaliknya saat ingin naik-turun lantai kamera ikut bergeser miring menjauhi fokus ruangan.

### C. Belum Ada Helper Navigasi Presisi di Pojok Kanan Bawah Viewport
- Kontrol kamera saat ini tersebar di HUD atas (`Hand` orbit, `Pan`, `Walk`) sementara area kanan bawah viewport hanya berisi `draw_camera_compass` ([viewport.rs:681-683](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L681-L683)) dan *Rotate Ruler HUD* saat gizmo rotasi aktif.
- Belum tersedia tombol *helper* kanan bawah yang memisahkan secara eksplisit antara:
  1. **Hand** (*Bounded Free Pan*),
  2. **Horizontal Arrow** (*Horizontal XZ Pan* — ketinggian `Y` terkunci),
  3. **Vertical Arrow** (*Vertical Y Pan* — posisi `XZ` terkunci untuk pindah lantai), dan
  4. **Rotate Icon** (*Camera Orbit*).

---

## 3. Solusi Target (Terkait `.tesselstudio` Assembly & `View Renderer`)

1. **Bounded Pan (`PanBounds` + FOV-Calibrated Sensitivity):**
   - Tambah `OrbitCamera::pan_bounded(delta_x, delta_y, viewport_height_px, bounds_min, bounds_max)` di `tessel-render/src/camera.rs` yang menghitung skala 1:1 berdasarkan `2.0 * safe_distance * tan(fov_y * 0.5) / viewport_height_px`, membatasi lonjakan `drag_delta` per frame, dan meng-`clamp` `self.target` di dalam AABB scene aktif + margin aman (dengan fallback batas default `[-150.0, +150.0]` m pada scene kosong).
2. **Pemisahan Sumbu Pan (`PanAxisLock`):**
   - **`Free` (`Hand`):** Geser bidang layar (`right` + `up`) di dalam batas `PanBounds`.
   - **`Horizontal` (`Horizontal-Arrow`):** Geser khusus bidang mendatar `XZ` (`Y` konstan) berdasarkan proyeksi `right` dan forward horizontal kamera (`yaw`), sehingga menyusuri denah lantai tidak pernah mengubah ketinggian.
   - **`Vertical` (`Vertical-Arrow`):** Geser khusus sumbu vertikal `Y` dunia (`X` dan `Z` konstan) untuk naik-turun antar-lantai bangunan secara presisi.
3. **Floating Camera Helper Dock di Pojok Kanan Bawah Viewport:**
   - Render dock ikon ringkas di pojok kanan bawah viewport (bersebelahan rapi dengan *Camera Compass* dan tidak tumpang tindih dengan *Rotate Ruler HUD*) berisi 4 tombol:
     - `Hand` (`HAND`) → Bounded Free Pan
     - `Horizontal Arrow` (`ARROWS_LEFT_RIGHT`) → Horizontal `XZ` Pan
     - `Vertical Arrow` (`ARROWS_DOWN_UP`) → Vertical `Y` Pan
     - `Rotate` (`ARROW_CLOCKWISE`) → Camera Orbit
   - Tetap aktif baik pada mode **Assembly** maupun mode **`View Renderer` (`Rendered`)** di `.tesselstudio`.

**Status:** `CLOSED / FIXED (MF5a)` (ditautkan ke [`roadmap/post-v5-9-tesselstudio-modular-format-plan.md`](../roadmap/post-v5-9-tesselstudio-modular-format-plan.md)).

---

## 4. Resolusi Implementasi (`MF5a`)

- **`tessel-render` (`crates/tessel-render/src/camera.rs`, `crates/tessel-render/src/lib.rs`):** Menambahkan `PanAxisLock` (`Free`, `Horizontal`, `Vertical`), `PanBounds` (margin adaptif dari AABB scene aktif dengan fallback `[-150, +150]` m pada scene kosong), dan `OrbitCamera::pan_bounded` (kalibrasi 1:1 terhadap FOV dan tinggi viewport, clamping lonjakan delta per frame, serta clamping `target` di dalam `PanBounds`).
- **`tessel-app` (`crates/tessel-app/src/ui/icons.rs`, `viewport.rs`, `app.rs`):** Menambahkan `ToolIcon::PanHorizontal` (`ARROWS_LEFT_RIGHT`), `ToolIcon::PanVertical` (`ARROWS_DOWN_UP`), `CameraHelperMode`, `apply_camera_helper_mode`, dan dock kanan bawah `show_camera_helper_dock` (`[Hand, Horizontal-Arrow, Vertical-Arrow, Rotate]`) yang otomatis bergeser di atas Rotate HUD saat aktif dan tersedia di seluruh mode 3D (termasuk preview/walkthrough), dengan `pan_axis_lock` terhubung ke input pan viewport 3D.
- **Verifikasi:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`513/513` passed), serta `cargo tree -p tessel-core` headless invariant.
