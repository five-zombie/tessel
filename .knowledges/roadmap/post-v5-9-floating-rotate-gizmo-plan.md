# Roadmap Plan — Floating Circular Rotate Gizmo & Bottom-Right Axis/Ruler HUD

**Status:** `DONE` (2026-11-27) — Seluruh `R1`–`R4` telah diimplementasikan (`tessel-render` + `tessel-app/src/ui/rotate_gizmo.rs`), lolos quality gate (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`), serta lulus audit `audit.md` dan audit independen tanpa temuan tersisa.

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: medium
risk: low
required_model: neon
```

> **Alasan Routing (`neon`):** Menyentuh `2` crate (`tessel-render` untuk membersihkan 3-ring wireframe `push_rotate_gizmo` / `pick_rotate_gizmo` dan `tessel-app` untuk *screen-space floating disc*, HUD kanan bawah, serta kalkulasi rotasi quaternion *trackball* + *axis-lock*), sehingga memenuhi syarat `crates_touched >= 2` pada `plan-model-routing-v1`.

---

## 1. Masalah & Tujuan

- **Masalah:** Gizmo rotasi saat ini (`TransformGizmoMode::Rotate`) menggambar 3 ring wireframe 3D penuh (`push_rotate_gizmo` di `crates/tessel-render/src/overlay_pass.rs`) dengan radius world-space tetap (`GIZMO_ROTATE_RADIUS`). Dari berbagai sudut kamera dan level zoom, ketiga ring terlihat menumpuk dan berantakan.
- **Tujuan:** Mengganti 3-ring wireframe 3D dengan **1 Floating Circular Trackball Disc** berbasis *screen-space* `egui` overlay yang bersih, dilengkapi **4 child floating pills** (`Free`, `X`, `Y`, `Z`) dan **angle ruler** di kanan bawah viewport.

---

## 2. Spesifikasi Desain & Interaksi

### A. Floating Circular Rotate Disc (Viewport Overlay)
- **Posisi & Ukuran:** Berpusat pada proyeksi layar (`camera_3d`) titik asal objek terpilih (*screen-space radius* konsisten, tidak ikut mengecil/membesar oleh zoom).
- **Visual State:**
  - *Idle / Hover:* Ring lingkaran tipis netral agar tidak menutupi mesh objek.
  - *Pressed / Dragging:* Bagian dalam lingkaran diisi **fill putih semi-transparan** (misal `rgba(255, 255, 255, 0.16)`) dengan garis bantu arah drag/sudut yang jelas.
- **Perilaku Rotasi:**
  - **`Free` (Default):** Drag horizontal memutar objek terhadap sumbu `up` kamera (`camera_3d`), drag vertikal memutar terhadap sumbu `right` kamera (*view-aligned trackball*).
  - **`X` / `Y` / `Z`:** Mengunci rotasi tepat pada 1 sumbu tersebut saja (aktif lewat klik pill di kanan bawah atau menahan tombol `X`/`Y`/`Z` saat drag).
  - **Angle Snap:** Menahan `Shift` saat drag melakukan *snap* kelipatan `15°`.
  - **Commit & Undo:** Preview real-time via `scene.preview_node_transform(...)`, lalu commit deterministik melalui `Command::SetNodeTransform` saat drag selesai (`Esc` membatalkan drag dan mengembalikan transform awal).

### B. 4 Child Floating Pills & Angle Ruler (Kanan Bawah Viewport)
- Ditempatkan di sudut kanan bawah viewport (`rect.right_bottom()`), terpisah dari HUD utama di kanan atas (`rect.right_top()`). Hanya muncul saat `TransformGizmoMode::Rotate` aktif (dan objek terpilih / tidak `free_view`).
- **Baris 1 — 4 Child Floating Pills:**
  - **`Free`** | **`X`** | **`Y`** | **`Z`** (menampilkan state aktif secara visual dengan aksen warna sumbu untuk `X`/`Y`/`Z` dan aksen netral/primary untuk `Free`).
- **Baris 2 — Angle Ruler (di bawah 4 pill):**
  - Mistar skala (*tick marks*) horizontal dengan penanda pusat `0°` dan jarum/indikator pergeseran yang bergerak mengikuti delta rotasi selama drag.
  - Menampilkan readout numerik sudut real-time (misal `Δ +45.0°` atau `0.0°` saat idle).

---

## 3. Titik Integrasi & Rencana Eksekusi

| Sub-Task | Crate & File | Perubahan |
| :--- | :--- | :--- |
| **R1. Hapus 3-Ring Wireframe Rotate Gizmo** | `tessel-render` (`overlay_pass.rs`, `camera.rs`, `lib.rs`) | Nonaktifkan/hapus `push_rotate_gizmo` pada `TransformGizmoMode::Rotate` agar viewport tidak menampilkan 3 ring wireframe 3D yang bertumpuk; bersihkan `pick_rotate_gizmo` jika tidak lagi dirujuk. |
| **R2. State & Logika Floating Circular Rotate** | `tessel-app` (`ui/viewport.rs`) | Tambah state mode sumbu (`RotateAxisMode`: `Free`, `X`, `Y`, `Z`), deteksi hit-test *screen-space circle* di proyeksi layar objek, kalkulasi quaternion *view-aligned trackball* vs *axis-locked* + `Shift` snap `15°`, serta commit via `Command::SetNodeTransform`. |
| **R3. Render Disc Semi-Transparan & Bottom-Right HUD** | `tessel-app` (`ui/viewport.rs`) | Render lingkaran *floating* (fill putih semi-transparan saat pressed/dragged), **4 child floating pills** (`Free`, `X`, `Y`, `Z`) di `rect.right_bottom()`, dan **angle ruler** beserta readout derajat tepat di bawahnya. |
| **R4. Unit Test & Quality Gate** | `tessel-app` | Tambah unit test untuk kalkulasi rotasi `Free` (*view-aligned*), `X`/`Y`/`Z` *axis lock*, dan *snap* `15°`. Verifikasi `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace`. |
