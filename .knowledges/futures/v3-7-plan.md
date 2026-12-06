# v3.7 Plan — Interactive Sun Light Gizmo, Draggable Camera Proxy & Directional Ground Shadow

**Status:** `DONE`

## 1. Masalah yang Diselesaikan
1. **Posisi pencahayaan tidak bisa digeser langsung di viewport**: sebelumnya cahaya hanya bisa diubah lewat slider/perintah tanpa handle visual (ikon matahari) yang bisa di-drag di 3D viewport.
2. **Posisi kamera/proyektor tidak terlihat dan tidak bisa digeser**: tidak ada proxy/ikon kamera 3D lengkap dengan frustum arah bidik di viewport.
3. **Titik jatuh bayangan tanah tidak akurat & tersembunyi di mode edit**: `shadow_pass` hanya dirender saat `render_preview == true`, dan offset cast shadow di `ground_shadow.wgsl` terlalu pendek serta tidak memanjang mengikuti sudut elevasi & arah cahaya.

## 2. Perubahan Utama
1. **Directional Ground Shadow (`crates/tessel-render/src/viewport.rs`, `assets/shaders/ground_shadow.wgsl`)**:
   - Render `shadow_pass` baik di mode edit (setelah `grid_pass`) maupun di mode Render Preview.
   - Perbarui proyeksi bayangan di `ground_shadow.wgsl` agar bergeser tepat berlawanan dengan `camera.light_dir.xz / max(light.y, 0.18)` dan meregang anisotropik sepanjang sumbu proyeksi cahaya sesuai tinggi objek & perspektif kamera.
2. **Ikon Viewport (`crates/tessel-app/src/ui/icons.rs`)**:
   - Tambahkan `ToolIcon::Sun` (`r::SUN`) dan `ToolIcon::SceneCamera` (`r::VIDEO_CAMERA`).
3. **Draggable Sun & Camera/Projector Gizmos (`crates/tessel-app/src/ui/viewport.rs`, `crates/tessel-app/src/app.rs`)**:
   - **Sun Gizmo**: ikon matahari emas + garis sinar ke target subjek; dapat di-drag langsung di viewport (live update + commit via `Command::SetLightDirection` saat lepas agar mendukung Undo/Redo).
   - **Camera/Projector Proxy**: ikon kamera cyan + piramida frustum & garis bidik ke target (`showcase_camera`); dapat di-drag untuk orbit/pan (`Shift+drag`), klik ganda atau klik tombol kamera di HUD untuk langsung snap sudut pandang ke kamera proyektor.
   - Unit test untuk `light_world_position`, `apply_sun_drag_delta`, dan `project_world_point`.
