# v3.8 Plan — Smooth MCP & Viewport Control for Sun Light & Scene Camera

**Status:** `DONE`

## 1. Masalah yang Diselesaikan
1. **Kamera proyektor (`showcase_camera`) belum bisa digeser oleh AI via MCP**: 7 tool `camera_*` sebelumnya hanya menggerakkan `camera_3d`.
2. **Perpindahan kamera & cahaya dari MCP masih kaku (hard jump)**: saat AI memanggil `camera_*` / `scene_set_lighting` atau saat user klik preset / klik ganda ikon kamera, transisi langsung melompat tanpa damping halus.
3. **Telemetri cahaya belum tampil di `scene_summary_json`**: AI perlu mengetahui `light_azimuth_deg` & `light_elevation_deg` terkini saat membaca ringkasan scene.

## 2. Perubahan Utama
1. **MCP Camera Parity (`crates/tessel-ai/src/tools.rs`, `crates/tessel-ai/src/mcp/mod.rs`, `crates/tessel-app/src/app.rs`)**:
   - Tambahkan parameter opsional `camera: "viewport" | "scene"` (default `"viewport"`) pada seluruh tool `camera_*`.
   - Tambahkan tool **`camera_set_pose`** (`target`, `yaw_deg`/`yaw`, `pitch_deg`/`pitch`, `distance`, `camera`) untuk pemosisian deterministik 1-panggilan.
2. **Smooth Damping di Viewport (`crates/tessel-app/src/app.rs`, `crates/tessel-app/src/ui/viewport.rs`, `crates/tessel-render/src/viewport.rs`)**:
   - Tambahkan `shortest_angle_delta`, `smooth_step_camera`, dan `smooth_step_light` dengan exponential smoothing + auto `ctx.request_repaint()` saat bertransisi.
   - Transisi halus aktif pada perintah MCP, klik tombol preset/snap HUD, dan klik ganda ikon kamera; drag mouse manual langsung membatalkan target animasi agar tetap 1:1 tanpa lag.
   - Tambahkan `ViewportRenderer::render_with_light` agar render GPU (bayangan + shading) dan ikon matahari 3D bergerak serempak secara mulus.
3. **Telemetri Cahaya (`crates/tessel-ai/src/translator.rs`)**:
   - Sertakan `light_azimuth_deg` dan `light_elevation_deg` di `scene_summary_json`.
