# Viewport Drag Gizmo Camera & Sun Tidak Mengikuti Arah Kursor (POV Screen View)

Severity: P2
Class: BUG

Tanggal: 2026-11-27.
Laporan dari user: menggeser gizmo **Camera (`showcase_camera`)** dan **Sun (`light_azimuth`/`light_elevation`)** di viewport 3D tidak mengikuti arah kursor berdasarkan *point of view* (arah *screen view* `camera_3d` aktif).
Lokasi kode:
- `apply_sun_drag_delta` dan `handle_scene_gadget_input` di [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L1329-L1458)
- `OrbitCamera::orbit` dan `OrbitCamera::pan` di [camera.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L89-L100)

---

## 1. Ringkasan

Saat user men-drag gizmo **Sun** maupun **Camera / Projector** di viewport 3D, delta kursor dalam piksel layar (`response.drag_delta()`) diterapkan langsung ke sudut bola dunia (*world spherical angles*) atau ke metode navigasi kamera milik `showcase_camera` sendiri — **tanpa memperhitungkan orientasi/basis vektor (`right`, `up`) dari viewport camera aktif (`camera_3d`)**. Akibatnya arah gerak ikon gizmo di layar bisa berlawanan arah kursor, bergerak ke sumbu kedalaman (*depth*), atau naik saat kursor ditarik ke bawah.

---

## 2. Bukti Kode

### A. Sun Gizmo (`SceneGadgetDrag::Sun`)

- `apply_sun_drag_delta` ([viewport.rs:1329-1333](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L1329-L1333)) tidak menerima parameter `camera_3d`:
  - `next_az = (azimuth - delta_px.x * 0.012).rem_euclid(TAU)`
  - `next_el = (elevation - delta_px.y * 0.010).clamp(MIN_SUN_ELEVATION, MAX_SUN_ELEVATION)`
- Dipanggil langsung di `handle_scene_gadget_input` ([viewport.rs:1413-1420](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L1413-L1420)).
- Karena posisi Sun adalah titik pada bola di sekitar `camera_3d.target` (`light_world_position`), mengurangi `azimuth` saat `+delta_px.x` selalu memutar Sun searah jarum jam terhadap sumbu `+Y` dunia:
  - Saat Sun berada di belakang target (sisi jauh dari `camera_3d`), geser kursor ke kanan membuat Sun bergerak ke **kiri** di layar.
  - Saat Sun berada di sisi kiri/kanan target atau dilihat dari preset `Top`, geser kursor horizontal/vertikal tidak sejajar dengan kiri-kanan/atas-bawah layar.

### B. Scene Camera / Projector Gizmo (`SceneGadgetDrag::Camera`)

- Di `handle_scene_gadget_input` ([viewport.rs:1441-1451](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L1441-L1451)):
  - **Drag biasa (tanpa Shift)** memanggil `showcase_camera.orbit(delta.x, delta.y)` ([camera.rs:89-92](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L89-L92)), yaitu `yaw -= delta_x * 0.008` dan `pitch += delta_y * 0.008`.
    - Rumus `orbit()` memakai konvensi navigasi *dari dalam POV kamera itu sendiri*: menarik kursor ke bawah (`+delta_y`) menaikkan `pitch`, sehingga ikon `showcase_camera` di viewport `camera_3d` justru bergerak **ke atas**.
    - Perubahan `yaw` juga tidak relatif terhadap POV `camera_3d`, sehingga arah horizontal bisa terbalik tergantung posisi `showcase_camera` relatif terhadap `camera_3d`.
  - **Drag + Shift** memanggil `showcase_camera.pan(delta.x, delta.y)` ([camera.rs:94-100](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L94-L100)):
    - Basis `right` dan `up` dihitung dari orientasi **`showcase_camera` sendiri** (bukan `camera_3d`), dengan tanda `-right * delta_x + up * delta_y` (konvensi geser kanvas, bukan tarik objek gizmo).

---

## 3. Dampak

- UX manipulasi pencahayaan (Sun) dan kamera presentasi (`showcase_camera`) di viewport 3D terasa tidak intuitif dan terbalik pada sudut pandang tertentu (terutama saat mengorbit ke sisi belakang, samping, atau `Top` view).

---

## 4. Perbaikan (Status: FIXED — 2026-11-27)

1. Ubah drag `SceneGadgetDrag::Sun` agar memproyeksikan `delta_px` ke basis screen-space `camera_3d` (`cam_right` untuk `+dx`, `-cam_up` untuk `+dy`), menggeser posisi 3D Sun pada bola orbit sekitar `camera_3d.target`, lalu mengonversi vektor arah baru kembali ke `(light_azimuth, light_elevation)` dengan clamp elevasi yang sama.
2. Ubah drag `SceneGadgetDrag::Camera` agar:
   - Drag biasa menggeser posisi 3D `showcase_camera` sepanjang basis screen-space `camera_3d` pada bola orbit sekitar `showcase_camera.target`, lalu memperbarui `(yaw, pitch)` `showcase_camera`.
   - Drag + Shift menggeser `showcase_camera.target` sepanjang basis screen-space `camera_3d` (`cam_right * dx - cam_up * dy`) sesuai arah kursor.
3. Tambahkan unit test screen-space projection direction untuk kedua gizmo dari beberapa sudut `camera_3d` (depan, belakang, samping, atas).
