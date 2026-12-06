# Posisi Cahaya (Sun) & Kamera Tidak Bisa Digeser Menjauh Saat Objek Besar

Severity: P2
Class: BUG

Tanggal: 2026-11-28.
Laporan dari user: ketika objek di scene berukuran besar (*gede*), posisi gizmo cahaya (**Sun**) maupun **Kamera** tidak bisa digeser menjauh dari objek.

Lokasi kode terkait:
- `sun_gizmo_radius`, `apply_sun_drag_delta`, `apply_camera_gizmo_drag_delta`, dan `handle_scene_gadget_input` di [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L2433-L2598)
- `MIN_DISTANCE`, `MAX_DISTANCE`, `OrbitCamera::new`, `OrbitCamera::zoom`, dan `OrbitCamera::zoom_step` di [camera.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L7-L109)
- `default_showcase_camera` di [app.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L825-L831)

---

## 1. Ringkasan Masalah

Saat user bekerja dengan objek atau diorama berukuran besar, ikon gizmo **Sun** dan **Camera (`showcase_camera`)** terjebak di radius orbit yang sempit (bahkan masuk ke dalam geometri objek) dan tidak memiliki kontrol atau rentang jarak yang cukup untuk digeser menjauh.

---

## 2. Bukti Kode & Akar Masalah

### A. Gizmo Cahaya (`SceneGadgetDrag::Sun`)
- `sun_gizmo_radius(camera)` di [viewport.rs:2476-2478](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L2476-L2478) mengunci radius tampilan gizmo Sun terhadap `camera_3d.target` dengan batas keras:
  ```rust
  (camera.distance * 0.36).clamp(2.2, 5.5)
  ```
- Meskipun user melakukan zoom-out pada `camera_3d` menjauh dari objek besar, posisi dunia gizmo Sun (`light_world_position`) **tetap mentok pada radius maksimal `5.5` unit** dari `camera_3d.target`.
- Selain itu, `SceneGadgetDrag::Sun` ([viewport.rs:2550-2583](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L2550-L2583)) hanya mengubah sudut arah `(light_azimuth, light_elevation)` via `Command::SetLightDirection` dan tidak memiliki parameter atau interaksi drag untuk mengatur jarak/radius gizmo Sun. Akibatnya, pada objek dengan radius > `5.5` unit, ikon Sun tenggelam di dalam objek.

### B. Gizmo Kamera Presentasi (`showcase_camera` / `SceneGadgetDrag::Camera`)
- `default_showcase_camera()` di [app.rs:825-831](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L825-L831) menginisialisasi `showcase_camera.distance = 4.2`.
- `apply_camera_gizmo_drag_delta` di [viewport.rs:2451-2474](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L2451-L2474) hanya mendukung:
  - Drag biasa: mengubah `(yaw, pitch)` pada bola orbit dengan `showcase_camera.distance` yang tetap (`4.2`).
  - `Shift + drag`: menggeser `showcase_camera.target` (*pan*), bukan mengubah `distance`.
- Tidak ada mekanisme drag/modifier pada gizmo Camera untuk memperbesar `showcase_camera.distance` menjauh dari target saat objek membesar.

### C. Batas Jarak Viewport Camera (`OrbitCamera`)
- `OrbitCamera` di [camera.rs:7-8](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L7-L8) dan [camera.rs:61](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L61) memiliki batas statis:
  - `MAX_DISTANCE = 120.0` (membatasi `zoom` dan `zoom_step`).
  - `far = 200.0` pada `OrbitCamera::new()`.
- Untuk objek atau scene berskala sangat besar, kamera viewport `camera_3d` juga tidak dapat di-zoom out melewati `120.0` unit dan rentang *far clip* berhenti di `200.0`.

### D. Sumbu / Pivot Orbit Kamera (`OrbitCamera.target`) & UX Pan 3D
- Secara struktur data, sumbu/pivot orbit kamera (`OrbitCamera.target: Vec3`, [camera.rs:41-55](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L41-L55)) **memang dapat dipindah** dan tidak dikunci permanen di `(0, 0, 0)` (nilai awal default: `Vec3::new(0.0, 0.8, 0.0)`):
  - Pada `camera_3d`, `OrbitCamera::pan` ([camera.rs:94-100](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L94-L100)) menggeser `self.target` sepanjang bidang pandang (`right`, `up`) dengan skala `self.distance * 0.0018`.
  - Pada `showcase_camera`, `apply_camera_gizmo_drag_delta` ([viewport.rs:2451-2461](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L2451-L2461)) menggeser `showcase_camera.target` saat `Shift + drag` (`pan_mode`) pada gizmo kamera.
- **UX Pan 3D tersembunyi di `Shift + drag`**:
  - Di `handle_3d_viewport_input` ([viewport.rs:1739-1769](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L1739-L1769)), `camera.pan(delta.x, delta.y)` hanya berjalan jika **`Shift`** ditekan bersamaan dengan `Middle`/`Right`/`Alt+Left` drag. Tanpa `Shift`, `Middle drag` dan `Right drag` sama-sama menjalankan `camera.orbit(...)` (berbeda dengan mode 2D di `handle_pixel_viewport_input` [viewport.rs:1781-1788](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L1781-L1788) yang langsung pan dengan `Middle`/`Right drag`).
  - Akibatnya, saat objek berada jauh dari center, user yang tidak mengetahui kombinasi `Shift + drag` hanya bisa melakukan *zoom out* dan tidak dapat menggeser viewport ke kiri/kanan/atas/bawah untuk melihat objek di luar pusat.
- Kendalanya pada objek besar bukan karena `target` tidak bisa berpindah, melainkan karena jarak (`distance`) dari `target` ke kamera/gizmo belum dapat dijauhkan secara bebas (gizmo `Sun` tetap mengorbit `camera_3d.target` dengan radius maksimal `5.5`), serta *discoverability* shortcut navigasi 3D yang belum terlihat di UI.

---

## 3. Dampak

- Pada aset/scene berukuran besar, ikon gizmo Sun tertahan di dalam bounding box objek (maksimal radius `5.5` dari target kamera) sehingga sulit dipilih maupun dilihat.
- `showcase_camera` tetap tertahan pada `distance` awal (`4.2`) dan tidak bisa dijauhkan secara langsung lewat interaksi gizmo Camera.
- `camera_3d` mentok di `MAX_DISTANCE = 120.0` / `far = 200.0` saat menghadapi scene ekstra besar.

---

## 4. Status Penyelesaian

1. **Sun Gizmo Radius Adaptif (`Q2` — `DONE` 2026-11-28)**: `sun_gizmo_radius` di [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs) kini dihitung adaptif dari `scene_world_bounds` dan `camera.distance` tanpa batas keras `5.5`.
2. **Kontrol Jarak `showcase_camera` via Gizmo (`Q3` — `DONE` 2026-11-28)**: `SceneGadgetDrag::Camera` mendukung dolly `Ctrl/Cmd + Drag` & `Scroll` pada ikon kamera, serta rollback `Esc` ke `start_camera`.
3. **Ergonomi Pan 3D & Focus `F` (`R1` — `DONE` 2026-11-28)**: `MMB Drag` langsung melakukan pan di 3D, tombol HUD **Pan View** (`StudioState::pan_view`), shortcut `F` (*Focus Selected/Scene*) & `Shift+F` (*Reset Camera*).
4. **Menu & Modal Daftar Semua Shortcut Key (`R2` — `DONE` 2026-11-28)**: Tombol `ToolIcon::Keyboard` di [top_bar.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs) & shortcut `?` membuka modal terstruktur di [shortcuts_dialog.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/shortcuts_dialog.rs).
5. **Batas `OrbitCamera` Adaptif & Paritas Depth/Grid/Shadow/Fog (`Q1` — `DONE` 2026-11-28)**: `MAX_CAMERA_DISTANCE = 1000.0` dan `effective_clip_planes()` (`far` hingga `5000.0` dengan `eff_near` adaptif) diterapkan di [camera.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs), disertai texel-scaled shadow bias & NPR/PBR fog ([mesh_pass.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/mesh_pass.rs)), grid Nyquist & low-pitch fade ([grid.wgsl](file:///home/natadana/rahman-project/tessel/assets/shaders/grid.wgsl)), `outline_hull.wgsl`, `glass_3d.wgsl`, `ground_shadow.wgsl`, voxel DDA slab-entry ([ops.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/voxel/ops.rs)), serta paritas di `tessel-app` & `tessel-ai`.

**Status keseluruhan:** `CLOSED / FIXED` (2026-11-28).
