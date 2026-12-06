# Roadmap Plan — Cinematic HDR Rendering Pipeline (Bloom, Glass Refraction, Fog & ACES)

**Status:** `DONE` (2026-11-27) — Seluruh sub-plan (`H1`, `H2`, `H3`, `H4a`, `H4b`) telah selesai diimplementasikan, diaudit, diverifikasi (termasuk GPU smoke & headless parity tests), dan di-commit.

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Alasan Routing (`neon`):** Menyentuh `5` crate (`tessel-core`, `tessel-io`, `tessel-render`, `tessel-app`, `tessel-ai`), mengubah kontrak `Command` bus, skema serde `.tessel` (`PaletteEntry`, `MeshMaterial`, `PostProcessSettings`), pemetaan ekstensi glTF 2.0 (`KHR_materials_emissive_strength`, `KHR_materials_transmission`, `KHR_materials_ior`), skema MCP tool, serta arsitektur shader HDR/MSAA/Dual-Kawase Bloom/Glass Refraction di `tessel-render`.

---

## 1. Konteks & Baseline Codebase Saat Ini (Hasil Validasi)

Berdasarkan pemeriksaan langsung terhadap workspace pasca-`v5.9`, berikut status komponen yang **Sudah Ada**, **Parsial / Stub**, dan **Belum Ada**:

1. **Viewport Target, MSAA & Readback (`Sudah Ada` — LDR Only):**
   - `crates/tessel-render/src/viewport.rs:26` mendefinisikan `VIEWPORT_FORMAT = Rgba8UnormSrgb` sebagai target langsung seluruh pass 3D.
   - `crates/tessel-render/src/viewport.rs:37-40, 670-696` mendukung `4× MSAA` opsional melalui `scene.npr_look.msaa_samples`, tetapi memakai `wgpu::StoreOp::Discard` pada `msaa_color_view`, dan `depth_texture` (`crates/tessel-render/src/viewport.rs:895-917`) hanya memiliki `TextureUsages::RENDER_ATTACHMENT` tanpa `TEXTURE_BINDING`.
   - `crates/tessel-render/src/viewport.rs:713-786` (`capture_rgba_bytes`) membaca 4 byte/piksel dari `color_texture` (`Rgba8UnormSrgb`), sedangkan `crates/tessel-render/src/viewport.rs:629-647` merender `AppMode::Pixel` langsung ke `color_view`.
2. **Material Palet & Low-Poly (`Parsial / Stub`):**
   - `crates/tessel-core/src/palette/entry.rs:7-13` (`PaletteEntry`) sudah memiliki field `roughness: f32`, `metallic: f32`, dan `emissive: f32`, tetapi `MeshPass::upload_palette` (`crates/tessel-render/src/mesh_pass.rs:730-741`) baru meng-upload warna RGBA ke `palette_texture` tanpa parameter PBR/emissive/transmisi, dan `TesselPaletteMaterial` (`crates/tessel-io/src/gltf/writer.rs:164-171`) masih memakai nilai statis `metallicFactor: 0.0, roughnessFactor: 0.85`.
   - `crates/tessel-core/src/mesh/lowpoly.rs:51-74` (`MeshMaterial`) sudah memiliki `metallic`, `roughness`, `emissive: [f32; 3]`, dan `alpha_mode: AlphaMode`, namun `crates/tessel-core/src/command/bus/mesh_cmd.rs:593-597` masih men-clamp `emissive` ke `0.0..=1.0` dan belum ada `emissive_intensity`, `transmission`, maupun `ior`.
3. **Look-Dev & Post-Process Stub (`Parsial / Stub`):**
   - `crates/tessel-core/src/scene/state.rs:46-50, 142, 154` sudah mendefinisikan `lookdev_preset: LookDevPreset` (`Daylight`/`Night`/`Indoor`/`Sunset`) dan `npr_look.bloom_strength: f32` yang diekspos lewat `scene_set_lookdev`, tetapi `bloom_strength` dan `lookdev_preset` belum dikonsumsi oleh `tessel-render`.
4. **Voxel Greedy Meshing & Transparansi (`Belum Ada`):**
   - `crates/tessel-core/src/voxel/mesher.rs:8-19, 35-223` (`greedy_mesh_volume`) belum menerima `&Palette`, hanya memproduksi satu `VoxelMeshOutput` opaque, dan menganggap semua voxel yang terisi sebagai occluder opaque.
5. **Glass Refraction, Blending Sorting & PBR Fog (`Belum Ada`):**
   - `crates/tessel-render/src/mesh_pass.rs:576-614` (`blend_pipeline`) baru menyediakan alpha blending dasar untuk `LowPolyMesh` tanpa `opaque_copy_tex`, refraksi, Fresnel, maupun pengurutan *back-to-front* (iterasi masih memakai urutan `BTreeMap<NodeId, _>`).
   - `assets/shaders/mesh_3d.wgsl:228-230` baru memiliki *distance ink-fade* khusus mode `NprSumie` (`fog_dist`), belum ada Distance & Height Fog untuk mode PBR.
6. **glTF 2.0 Extensions & Shared Offscreen Pipeline (`Parsial`):**
   - `crates/tessel-io/src/gltf/writer.rs:1072-1082, 1316-1331, 1696-1698` mengekspor `emissiveFactor` dan `alphaMode` hanya untuk `LowPolyMesh`; belum memetakan `KHR_materials_emissive_strength`, `KHR_materials_transmission`, maupun `KHR_materials_ior`.
   - `crates/tessel-ai/src/headless.rs` dan `crates/tessel-app/src/app.rs` sudah berbagi satu `ViewportRenderer` untuk GUI viewport, headless PNG screenshot, dan 360° Turntable GIF. Empat aset proyek di `examples/` (`lowpoly-ronin-iaijutsu`, `lowpoly-sky-shrine`, `pixel-ronin-fox`, `voxel-ramen-tortoise`) menjadi tolok ukur kompatibilitas mundur.

---

## 2. Arsitektur Render Pass HDR (Diselaraskan dengan `ViewportRenderer` Tessel)

Seluruh render 3D tetap bermuara ke `ViewportRenderer::color_texture` (`Rgba8UnormSrgb`)—**bukan** langsung ke swapchain window—sehingga integrasi `egui_renderer.register_native_texture`, `capture_rgba_bytes` (4 byte/piksel), headless PNG, dan turntable GIF tetap utuh tanpa perubahan API publik readback.

| Pass | Nama Pass | Target Render | Kondisi & Operasi Utama |
| :---: | :--- | :--- | :--- |
| **1** | **Shadow Depth Pass** | `shadow_depth_texture` (`2048×2048`, `Depth32Float`) | Tetap menggunakan directional shadow map + 3×3 PCF; node/submesh transparan kaca (`transmission > 0.0`) tidak menulis shadow opaque penuh agar cahaya menembus kaca secara natural. |
| **2** | **Main 3D Opaque Pass** | `hdr_color_tex` / `msaa_hdr_color_tex` (`Rgba16Float`) | Render `GridPass`, `ShadowPass`, Voxel opaque submesh, dan Low-Poly opaque/mask meshes dengan nilai linear HDR (`emissive > 1.0` tidak di-clamp). Jika MSAA aktif, `StoreOp::Store` wajib dipakai pada `msaa_hdr_color_tex` dan di-resolve ke `hdr_color_tex`. |
| **2.5** | **Glass & Translucent Pass** | `hdr_color_tex` / `msaa_hdr_color_tex` (`Rgba16Float`) | Salin `hdr_color_tex` (hasil resolve Pass 2) ke `opaque_copy_tex` (`Rgba16Float`). Lalu gambar submesh Voxel transparan dan Low-Poly kaca/blend dengan `LoadOp::Load` memakai `depth_view` yang sama (`depth_test: true`, `depth_write: false`) serta **back-to-front sorting** terhadap posisi kamera. |
| **3** | **Dual-Kawase Bloom Pass** | `bloom_mips[0..5]` (`Rgba16Float`) | 1 prefilter + 5-level downsample (`bloom_downsample.wgsl`) dan 5-level additive tent upsample (`bloom_upsample.wgsl`) memakai linear filtering sampler. Hanya dieksekusi jika `bloom_strength > 0.0` dan mode shading mendukung HDR post-process. |
| **4** | **Final HDR Composite Pass** | `ViewportRenderer::color_texture` (`Rgba8UnormSrgb`) | Fullscreen triangle (`post_composite.wgsl`): gabungkan `hdr_color_tex` + `bloom_mips[0] * bloom_intensity`, terapkan `exposure` dan ACES Filmic Tone Mapping (atau bypass untuk mode NPR), lalu tulis ke `color_view` LDR sRGB. |
| **5** | **Crisp UI & Overlay Pass** | `ViewportRenderer::color_view` (`Rgba8UnormSrgb`) | `OverlayPass` (gizmo transform, seleksi, bone stick, placement ghost) dipindahkan **setelah** Pass 4 (tanpa MSAA atau dengan resolusi konsisten di atas LDR `color_view`) agar gizmo/wireframe tetap tajam 100% dan bebas bloom/ACES, sebelum `egui` merender panel studio. |

### Strategi Depth & Atmospheric Fog untuk 4× MSAA (Keputusan Deterministik — KISS)

`wgpu` tidak mendukung auto-resolve untuk tekstur `Depth32Float` multisample (`4× MSAA`), sehingga membaca `depth_texture` secara langsung di Pass 4 akan mematahkan mode `4× MSAA` atau memaksa penambahan custom MSAA depth-resolve pass yang kompleks.

- **Keputusan Desain (1 Jalur Deterministik):** Terapkan **Forward Distance & Height Fog** langsung di tahap fragment `mesh_3d.wgsl` dan `glass_3d.wgsl` menggunakan koordinat `world_pos` fragmen dan `camera_pos` yang sudah tersedia sebelum Pass 3/4.
- **Alasan Teknis:** Tidak memerlukan `TextureUsages::TEXTURE_BINDING` maupun shader resolve pada `Depth32Float` `4× MSAA`, bekerja identik pada `1×` maupun `4× MSAA`, dan memastikan objek di balik maupun di depan permukaan kaca transparan menerima atenuasi kabut HDR yang konsisten sebelum Bloom & ACES.

### Aturan Bypass Mode Khusus

1. **`AppMode::Pixel`:** Tetap melewati seluruh pipeline 3D/HDR dan merender langsung ke `color_view` (`Rgba8UnormSrgb`) melalui `PixelPass` tanpa Bloom, Exposure, Fog, maupun ACES.
2. **Mode NPR & Analisis (`NprSumie`, `SilhouetteCheck`, `LuminanceValueCheck`):** Sesuai prinsip preservasi warna tinta & kertas *washi* di [`.knowledges/docs/known-limitations.md`](../docs/known-limitations.md#L63), mode ini secara **default mem-bypass ACES Filmic, Exposure, Bloom, dan PBR Fog** (langsung mengonversi output linear/NPR ke `color_view` tanpa distorsi kurva filmic), dan tetap menghormati *ink-fade* bawaan `NprSumie`.

---

## 3. Efek & Dampak Spesifik ke Voxel, Low-Poly, dan Mode Lain

### 3.1 Efek ke Voxel (`VoxelVolume` + `PaletteEntry`)

1. **Aktivasi Material Palet ke GPU (Palette Material LUT `256×1`):**
   - `PaletteEntry` (`crates/tessel-core/src/palette/entry.rs`) diperluas dengan `#[serde(default)] pub transmission: f32` (`0.0..=1.0`, default `0.0`) dan `#[serde(default = "default_ior")] pub ior: f32` (`1.0..=2.5`, default `1.5`).
   - `MeshPass::upload_palette` tidak lagi hanya mengisi `palette_texture` (RGBA8), tetapi juga mengisi **Palette Material LUT `256×1`** (`Rgba16Float` / dual-texel LUT) yang membawa `(roughness, metallic, emissive_hdr, transmission, ior)` per `PaletteIndex`.
   - **Efek visual langsung pada aset Voxel:** Voxel bertanda `emissive > 1.0` (neon, mata karakter, lava, lentera) menyala terang di HDR dan menghasilkan pendar **Bloom** nyata ala MagicaVoxel; voxel logam/keramik menunjukkan respons specular PBR dari `roughness` dan `metallic`; voxel dengan `transmission > 0.0` (kaca, air, kristal, es) merender refraksi latar + Fresnel.
2. **Split Greedy Meshing (`crates/tessel-core/src/voxel/mesher.rs`):**
   - `greedy_mesh_volume` diperbarui untuk menerima `&Palette` (atau menyediakan helper terparameterisasi) dan menghasilkan dua buffer hasil: `opaque: VoxelMeshOutput` (`transmission == 0.0`) dan `translucent: VoxelMeshOutput` (`transmission > 0.0`).
3. **Aturan Face Culling Kritis untuk Voxel Kaca:**
   - Voxel kaca/transparan (`transmission > 0.0`) **dilarang meng-cull face voxel opaque** di sebelahnya, sehingga dinding atau interior di balik/dalam kaca tetap terlihat utuh.
   - Antara dua voxel transparan bertetangga dengan `PaletteIndex` yang **identik**, internal face tetap di-cull oleh greedy mesher agar balok kaca terlihat solid tanpa garis sekat buram di dalam volume.
   - Antara dua voxel transparan bertetangga dengan `PaletteIndex` berbeda, face pembatas tetap dipertahankan.
4. **Skinning & Rig Parity (Selaras dengan Plan G1):**
   - Baik submesh `opaque` maupun `translucent` dari sebuah `VoxelVolume` tetap mematuhi `rig.should_skin_node(node_id)` saat transformasi vertex ke GPU dan saat ekspor `.glb`.
5. **Ekspor `.glb` Voxel (`crates/tessel-io/src/gltf/writer.rs`):**
   - Voxel tidak lagi dipaksa menjadi satu `TesselPaletteMaterial` datar; palet yang memiliki properti material berbeda (`emissive > 0`, `transmission > 0`, atau `metallic`/`roughness` kustom) dipetakan ke grup material glTF masing-masing dengan `emissiveFactor`, `KHR_materials_emissive_strength`, `KHR_materials_transmission`, `KHR_materials_ior`, dan `alphaMode` sesuai standar glTF 2.0.

### 3.2 Efek ke Low-Poly (`LowPolyMesh` + `MeshMaterial`)

1. **Perluasan `MeshMaterial` (`crates/tessel-core/src/mesh/lowpoly.rs`):**
   - Menambahkan 3 field backward-compatible (`#[serde(default)]`):
     - `emissive_intensity: f32` (rentang `0.0..=20.0`, default `1.0` agar warna `emissive: [f32; 3]` eksisting pada proyek lama tetap memiliki kekuatan identik tanpa breaking change).
     - `transmission: f32` (rentang `0.0..=1.0`, default `0.0`).
     - `ior: f32` (rentang `1.0..=2.5`, default `1.5`).
   - `mesh_3d.wgsl` mengalikan `material.emissive.rgb * emissive_intensity` sebelum masuk target HDR `Rgba16Float`, membuka rentang HDR tanpa merusak validasi warna RGB `0.0..=1.0` pada `MeshMaterial::emissive`.
2. **Aturan Precedence Material (`MeshMaterial` vs `PaletteEntry`):**
   - Untuk `LowPolyMesh` untextured yang memakai `PaletteIndex` per face: `PaletteEntry` menyediakan *base color* (dan fallback nilai material palet bila `MeshMaterial` masih bernilai default), sementara properti eksplisit pada `MeshMaterial` (level mesh) memegang **prioritas utama** untuk `metallic`, `roughness`, `emissive * emissive_intensity`, `transmission`, dan `ior`.
3. **Upgrade Pass Translucent & Back-to-Front Sorting (`crates/tessel-render/src/mesh_pass.rs`):**
   - `LowPolyMesh` dengan `transmission > 0.0` dialihkan ke Pass 2.5 (`glass_3d.wgsl`: *screen-space refraction* dari `opaque_copy_tex` berbasis normal & `ior`, Schlick Fresnel, tint `base_color`, serta specular & fog HDR).
   - `LowPolyMesh` dengan `AlphaMode::Blend` dan `transmission == 0.0` tetap memakai `blend_pipeline` di atas target HDR dengan **back-to-front sorting** berdasarkan jarak centroid world-space terhadap `camera_pos` (menggantikan urutan iterasi `BTreeMap<NodeId, _>` yang sebelumnya menyebabkan artefak tumpuk transparan).
4. **Ekspor `.glb` Low-Poly (`crates/tessel-io/src/gltf/writer.rs`):**
   - `MaterialKey` (`writer.rs:1072-1082`) **wajib** memasukkan `emissive_intensity.to_bits()`, `transmission.to_bits()`, dan `ior.to_bits()` agar deduplikasi material tidak keliru menggabung dua mesh Low-Poly dengan kekuatan emisi atau transmisi berbeda.
   - `extensionsUsed` diisi secara kondisional (`KHR_materials_unlit`, `KHR_materials_emissive_strength`, `KHR_materials_transmission`, `KHR_materials_ior`) hanya apabila setidaknya satu material yang diekspor benar-benar menggunakannya.

### 3.3 Efek ke Mode Lain (`Pixel`, `NprSumie`, Headless Export)

| Aspek Fitur | Voxel (`VoxelVolume`) | Low-Poly (`LowPolyMesh`) | Pixel 2D (`AppMode::Pixel`) & NPR (`NprSumie`) |
| :--- | :--- | :--- | :--- |
| **HDR & Emissive Bloom** | Aktif via Palette Material LUT (`PaletteEntry::emissive > 1.0`). | Aktif via `MeshMaterial::emissive * emissive_intensity`. | **Bypass:** Pixel tetap LDR langsung; NPR bypass bloom/ACES secara default agar tinta & kertas *washi* murni. |
| **Kaca & Refraksi (`Pass 2.5`)** | Aktif via `PaletteEntry::transmission > 0` + split greedy mesher (non-culling terhadap opaque). | Aktif via `MeshMaterial::transmission > 0` + `ior` + *back-to-front sorting*. | Tidak berlaku pada Pixel 2D; NPR tetap memakai `AlphaMode::Blend` standar untuk sapuan tinta. |
| **Atmospheric Fog (Distance + Height)** | Forward PBR fog di `mesh_3d.wgsl` & `glass_3d.wgsl` (`4× MSAA`-safe). | Forward PBR fog di `mesh_3d.wgsl` & `glass_3d.wgsl` (`4× MSAA`-safe). | Pixel bypass; `NprSumie` mempertahankan *ink-fade* warna kertas (*Ma*). |
| **ACES Filmic & Exposure** | Aktif di `post_composite.wgsl` (Pass 4) sebelum `OverlayPass`. | Aktif di `post_composite.wgsl` (Pass 4) sebelum `OverlayPass`. | Bypass di Pixel & mode NPR/analisis (`SilhouetteCheck`, `LuminanceValueCheck`). |
| **Headless PNG / GIF & MCP** | 100% identik dengan GUI viewport via `ViewportRenderer`. | 100% identik dengan GUI viewport via `ViewportRenderer`. | 100% identik dengan GUI viewport via `ViewportRenderer`. |

---

## 4. Fase Eksekusi Bertahap (Sub-Plan H1–H4b) & Evaluasi `plan-model-routing-v1`

| Sub-Plan | Ringkasan Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **H1** | Core Contracts (`PaletteEntry`, `MeshMaterial`, `PostProcessSettings`), Palette LUT, HDR `Rgba16Float` Offscreen, Forward Fog, ACES & Overlay Post-ACES | 3 (`tessel-core`, `tessel-io`, `tessel-render`) | `true` | `high` | `high` | **`neon`** |
| **H2** | Dual-Kawase Bloom Pipeline (`bloom_mips[0..5]`, prefilter, downsample/upsample WGSL, linear sampler, composite wiring) | 1 (`tessel-render`) | `false` | `high` | `low` | **`neon`** |
| **H3** | Glass / Translucent Pass (`opaque_copy_tex`, `glass_3d.wgsl` refraction + Fresnel, back-to-front sorting) & Split Voxel Greedy Meshing | 2 (`tessel-core`, `tessel-render`) | `false` | `high` | `high` | **`neon`** |
| **H4a** | MCP Contracts (`palette_set_color`, `mesh_set_material`, `palette_summary_json`, `scene_set_post_process`) & Headless PNG/GIF Verification | 1 (`tessel-ai`) | `true` | `low` | `low` | **`neon`** |
| **H4b** | GUI Studio Controls (`Post-Processing & Atmosphere` panel, Low-Poly & Palette material sliders di `inspector.rs`) | 1 (`tessel-app`) | `false` | `low` | `low` | **`hydrogen`** |

**Urutan eksekusi deterministik:** `H1 (neon)` → `H2 (neon)` → `H3 (neon)` → `H4a (neon)` → `H4b (hydrogen)`.

---

### H1. Core Contracts, Palette LUT, HDR Offscreen, Forward Fog & ACES

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

- **`tessel-core` (Kontrak Material, Post-Process & Command Bus):**
  - Perluas `PaletteEntry` (`crates/tessel-core/src/palette/entry.rs`) dengan `#[serde(default)] transmission: f32` dan `#[serde(default = "default_ior")] ior: f32`.
  - Perluas `MeshMaterial` (`crates/tessel-core/src/mesh/lowpoly.rs`) dengan `#[serde(default = "default_one")] emissive_intensity: f32`, `#[serde(default)] transmission: f32`, dan `#[serde(default = "default_ior")] ior: f32`.
  - Tambah `PostProcessSettings` pada `SceneState` (`#[serde(default)]`, selaras dengan `npr_look.bloom_strength` dan `lookdev_preset` agar tidak ada field duplikat yang saling bertentangan): `bloom_enabled: bool`, `bloom_threshold: f32`, `bloom_intensity: f32`, `exposure: f32`, `aces_enabled: bool`, `fog_enabled: bool`, `fog_color: [f32; 3]`, `fog_density: f32`, `fog_start: f32`, `fog_height_falloff: f32`.
  - Tambah `Command::SetPostProcess(PostProcessSettings)` (beserta validasi finite/range dan undo/redo di `HistoryStack`), serta perbarui `Command::SetPaletteColor` dan `Command::SetMeshMaterial` untuk parameter material baru.
- **`tessel-render` (HDR Target, Palette LUT & Composite):**
  - Tambah `hdr_color_tex` dan opsional `msaa_hdr_color_tex` berformat `Rgba16Float` pada `ViewportRenderer`; pertahankan `color_texture` (`Rgba8UnormSrgb`) sebagai target akhir untuk `egui` dan `capture_rgba_bytes`.
  - Pastikan `msaa_hdr_color_view` memakai `StoreOp::Store` saat resolusi, dan jalankan `OverlayPass` pada Pass 5 (di atas `color_view` LDR pasca-ACES).
  - Upgrade `MeshPass::upload_palette` untuk mengisi Palette Material LUT `256×1` di samping `palette_texture`, serta perbarui `mesh_3d.wgsl` agar menghitung emisi HDR dan Forward Distance + Height Fog.
  - Tambah `PostProcessPass` + `assets/shaders/post_composite.wgsl` (Exposure + ACES Filmic + bypass otomatis untuk `NprSumie` / `SilhouetteCheck` / `LuminanceValueCheck`).
- **`tessel-io` (glTF 2.0 Extensions):**
  - Perbarui `MaterialKey` dan generator material di `crates/tessel-io/src/gltf/writer.rs` untuk memetakan `KHR_materials_emissive_strength`, `KHR_materials_transmission`, dan `KHR_materials_ior` (baik untuk `LowPolyMesh` maupun grup material `PaletteEntry`), dengan `extensionsUsed` kondisional.

### H2. Dual-Kawase Bloom Pipeline

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 1
contract_change: false
complexity: high
risk: low
required_model: neon
```

- **`tessel-render` (`PostProcessPass` & Shaders):**
  - Alokasikan rantai mip `bloom_mips[0..5]` (`Rgba16Float`, dimensi `max(1, width >> (i + 1)) × max(1, height >> (i + 1))`) beserta sampler linear filtering khusus post-process.
  - Implementasikan `assets/shaders/bloom_downsample.wgsl` (soft-knee threshold prefilter di mip 0 + 13-tap/Kawase downsample di mip 1..4) dan `assets/shaders/bloom_upsample.wgsl` (9-tap tent filter dengan `LoadOp::Load` additive blending).
  - Hubungkan hasil `bloom_mips[0]` ke `post_composite.wgsl` menggunakan bobot `bloom_intensity` (menghormati `PostProcessSettings` & bypass pada `AppMode::Pixel` / mode NPR).

### H3. Glass / Translucent Pass (Refraction + Fresnel + Sorting) & Split Voxel Meshing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: high
risk: high
required_model: neon
```

- **`tessel-core` (`crates/tessel-core/src/voxel/mesher.rs`):**
  - Pecah output `greedy_mesh_volume(&VoxelVolume, &Palette, unit_scale)` menjadi `opaque` (`transmission == 0.0`) dan `translucent` (`transmission > 0.0`).
  - Terapkan aturan culling non-opaque: voxel transparan tidak pernah meng-cull face voxel opaque bertetangga; internal face antar voxel transparan di-cull hanya jika `PaletteIndex` identik.
- **`tessel-render` (`ViewportRenderer`, `MeshPass` & `glass_3d.wgsl`):**
  - Alokasikan `opaque_copy_tex` (`Rgba16Float`) dan salin hasil resolve Pass 2 ke dalamnya sebelum Pass 2.5.
  - Tambah `assets/shaders/glass_3d.wgsl` dengan *screen-space refraction* (`opaque_copy_tex` + offset normal/IOR), Schlick Fresnel reflection, transmisi warna *base*, specular matahari HDR, serta Forward Distance + Height Fog.
  - Terapkan `LoadOp::Load` pada HDR color & MSAA depth (`depth_test: true`, `depth_write: false`) di Pass 2.5, serta urutkan seluruh draw call Voxel translucent dan Low-Poly glass/blend secara **back-to-front** terhadap kamera.
  - Pertahankan dukungan skinning rig (`rig.should_skin_node`) untuk kedua submesh voxel.

### H4a. MCP Contracts & Headless Verification

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 1
contract_change: true
complexity: low
risk: low
required_model: neon
```

> **Catatan Routing:** Meskipun hanya menyentuh `1` crate (`tessel-ai`) dengan kompleksitas rendah, `contract_change: true` (perubahan skema parameter MCP tool) mewajibkan `required_model: neon` sesuai aturan deterministik `plan-model-routing-v1`.

- **`tessel-ai` (MCP Tools, Translator & Headless Parity Tests):**
  - Tambah parameter opsional aditif pada `palette_set_color` (`transmission`, `ior`) dan `mesh_set_material` (`emissive_intensity`, `transmission`, `ior`) dengan validasi finite & range ketat.
  - Perbarui `palette_summary_json` untuk menampilkan `transmission` dan `ior`.
  - Tambah MCP tool baru `scene_set_post_process` (dan bacaan statusnya di ringkasan scene) yang meneruskan ke `Command::SetPostProcess`.
  - Tambah unit/integration tests di `crates/tessel-ai` untuk verifikasi skema MCP, validasi batas parameter, serta paritas render headless PNG/GIF HDR dengan mode `Pixel` dan `NprSumie`.

### H4b. GUI Studio Controls (`tessel-app`)

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 1
contract_change: false
complexity: low
risk: low
required_model: hydrogen
```

- **`tessel-app` (`crates/tessel-app/src/ui/inspector.rs`):**
  - Tambah bagian collapsible **"Post-Processing & Atmosphere"** di Inspector (toggle & slider `Bloom`, `Exposure`, `ACES Tone Mapping`, `Atmospheric Fog` Color/Density/Start/Height Falloff) yang memicu `Command::SetPostProcess`.
  - Tambah kontrol `Emissive Intensity` (`0.0..=20.0`), `Transmission` (`0.0..=1.0`), dan `IOR` (`1.0..=2.5`) pada Inspector Material Low-Poly (`Command::SetMeshMaterial`).
  - Ekspos properti material palet (`Roughness`, `Metallic`, `Emissive`, `Transmission`, `IOR`) pada Palette Material Inspector untuk alur kerja Voxel (`Command::SetPaletteColor`).

---

## 5. Quality Gates, Keamanan & Kriteria Lolos Audit

1. **Keamanan Memori & GPU Resource:**
   - Zero `unwrap()` / `expect()` di seluruh production code (`crates/*/src/**`); gunakan `Result<T, E>` berbasis `thiserror`.
   - Minimized window safety: seluruh tekstur baru (`hdr_color_tex`, `msaa_hdr_color_tex`, `opaque_copy_tex`, `bloom_mips[0..5]`) wajib dibuat dengan dimensi `width.max(1)` dan `height.max(1)` pada `ViewportRenderer::new` maupun `ViewportRenderer::resize`.
   - Validasi input ketat pada seluruh parameter numerik baru (`is_finite()`, rentang aman `ior >= 1.0`, `emissive_intensity >= 0.0`, `transmission` dalam `0.0..=1.0`).
2. **Kompatibilitas Mundur & Isolasi Mode:**
   - Seluruh 4 proyek contoh di `examples/` (`lowpoly-ronin-iaijutsu`, `lowpoly-sky-shrine`, `pixel-ronin-fox`, `voxel-ramen-tortoise`) harus terbuka bersih tanpa error deserialisasi dan mempertahankan tampilan visual konsisten ketika efek opsional bloom/fog dinonaktifkan.
   - `AppMode::Pixel` dan `NprSumie` bebas regresi (warna piksel & tinta/kertas *washi* tidak terdistorsi oleh ACES/bloom/fog).
   - `tessel-core` tetap 100% headless tanpa dependensi ke `wgpu`, `winit`, `egui`, `tokio`, atau `reqwest`.
3. **Verifikasi Build & Audit per Sub-Plan:**
   - Setiap sub-plan (`H1`–`H4b`) wajib lolos:
     - `cargo fmt --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo test --workspace`
     - `knl-view sources sync`
   - Setiap sub-plan wajib melalui **2× Audit** (`audit.md` + Raw Audit) sebelum dinyatakan `DONE`.
