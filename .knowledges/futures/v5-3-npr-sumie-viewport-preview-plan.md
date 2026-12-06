# v5.3 Plan — NPR / Sumi-e Viewport Preview Renderer (`tessel-render`)

**Status:** `COMPLETED` (2026-11-25) — Implemented `ViewportShadingMode` (`Pbr`, `NprSumie`, `SilhouetteCheck`, `LuminanceValueCheck`), `outline_hull.wgsl` inverted-hull outline pass, `AlphaMode::Mask`/`Blend` pipelines, 3-band ink ramp + dark Fresnel + triplanar paper grain + depth ink-fade in `mesh_3d.wgsl`, Orthographic/Telephoto camera modes, and `viewport_set_shading_mode` MCP tool.

## 1. Latar Belakang & Batasan yang Diselesaikan
Menutup seluruh kebutuhan renderer preview NPR / *cel-shading* / *sumi-e* pada [`docs/known-limitations.md`](../docs/known-limitations.md) (Bagian 1, 2 #4, & 4 #3, #4, #6, #8, #9, #10, #12, #14, #18, #19) di atas fondasi data `v5.2` dan real shadow map `v5.0`.

## 2. Proses & Rencana Implementasi
1. **Viewport Preview Mode & Value Check (`PBR` vs `NPR / Sumi-e`)**:
   - Tambah toggle mode preview di viewport & `viewport_screenshot` (`Pbr`, `NprSumie`, `SilhouetteCheck`, `LuminanceValueCheck`) serta mode **Neutral / Bypass Tone Mapping** agar warna kertas *washi*, tinta pekat, dan aksen *vermilion* tidak kusam.
2. **Ink-Wash / Toon Shading & Specular (`assets/shaders/mesh_npr.wgsl`)**:
   - Stepped / dry-brush ink ramp + multi-level hatching ramp berdasarkan `ndl`, konfigurasi **Dark Fresnel / Ink Rim** (mengganti rim terang hardcoded), **Stylized Specular / MatCap**, dukungan **Face SDF Shadow Map**, serta opsi **Linear + Mipmap** filtering per tekstur.
3. **Outline Pass, Transparency & Anti-Aliasing**:
   - *Inverted-hull* outline pass menggunakan baked smooth outline normal + `COLOR_0.r` weight + *distance-compensated width* + *minimum 1px clamp* dengan *alpha fade*.
   - Separate transparent pass untuk `AlphaMode::Mask` dan `AlphaMode::Blend`.
   - Aktifkan **4x MSAA** pada viewport render target.
4. **Atmosphere, Paper Grain & Camera Presets**:
   - *Object-space / triplanar washi paper grain* (anti *shower-door effect*), *atmospheric depth ink-fade & outline-fade* (perspektif udara *Ma*), profil material Foreground vs Background, preset kamera **Orthographic / Telephoto**, dan metadata *billboard brush cards*.

## 3. Kriteria Selesai
- Preview `PBR` dan `NPR / Sumi-e` bekerja konsisten di live viewport, `viewport_screenshot`, dan `viewport_render_turntable_gif`.
- Bebas outline pecah, bebas *texture swimming*, dan MSAA 4x aktif.
- Quality Gate penuh lulus.
