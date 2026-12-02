# v5.0 Plan — Real Directional Shadow Map & Normal-Offset Bias

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang & Batasan yang Diselesaikan
Menutup batasan bayangan pada [`docs/known-limitations.md`](../docs/known-limitations.md) (Bagian 1, 2 #1, & 4 #3):
- `ground_shadow.wgsl` dan `shadow_pass.rs` saat ini hanya memproyeksikan elips Gaussian berbasis AABB ke 1 bidang lantai datar.
- Belum ada bayangan siluet geometri/pose aktual, bayangan jatuh di atas terrain miring/berundak, maupun *self-shadowing* antar-objek/anggota tubuh.

## 2. Proses & Rencana Implementasi
1. **Depth-Only Directional Shadow Pass (`tessel-render/src/shadow_pass.rs`)**:
   - Buat render target depth orthographic (`2048x2048` `Depth32Float`) yang mengikuti bounding box scene + arah matahari (`light_azimuth`, `light_elevation`).
   - Render semua mesh 3D (termasuk *skinned mesh* dan voxel mesh) ke depth map sebelum main pass.
2. **PCF Sampling & Normal-Offset Bias (`assets/shaders/mesh_3d.wgsl`)**:
   - Sample shadow map dengan *normal-offset bias* (mencegah *shadow acne* & *shadow terminator artifact*) dan 3×3 PCF lembut.
   - Tambahkan kontrol per-mesh opsional (`cast_shadow`, `receive_shadow` / `disable_self_shadow`) agar wajah karakter NPR/stylized bebas artefak bayangan keras.
3. **Headless & Turntable Parity (`tessel-ai/src/headless.rs`)**:
   - Pastikan `viewport_screenshot` dan `viewport_render_turntable_gif` memakai shadow pass yang sama dengan live viewport.

## 3. Kriteria Selesai
- Bayangan siluet karakter/prop jatuh akurat mengikuti pose animasi di atas terrain miring & antar-objek bertumpuk.
- Tidak ada *shadow acne* pada permukaan datar/miring dan tetap 60 FPS pada scene standar.
- Quality Gate penuh lulus tanpa warning.
