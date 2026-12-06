# Hardcode & GUI↔MCP Parity Audit v1 (2026-11-28)

Audit menyeluruh terhadap konstanta/parameter yang masih *hardcoded* di `tessel-render`, `assets/shaders/`, `tessel-core`, `tessel-io`, dan `tessel-app`, serta celah paritas antara panel **GUI** dan tool **MCP** (`tessel-ai`).

---

## 1. Celah Paritas GUI ↔ MCP (Quick Wins — Sudah Ada di `SceneState`)

### A. Sudah ada di GUI / `SceneState`, belum ada di MCP
1. **`SumieSettings`** (`outline_width`, `paper_grain`, `ink_rim_strength`, `specular_strength`, `ink_color`)
   - Lokasi: `crates/tessel-core/src/scene/state.rs:179-227, 325`, GUI di `crates/tessel-app/src/ui/inspector.rs:282-295, 2683`.
   - Gap: Belum ada MCP tool `scene_set_sumie_settings` dan belum diekspos di `scene_summary_json`.
2. **Arbitrary Camera `fov_deg` (15°–110°)**
   - Lokasi: GUI slider di `crates/tessel-app/src/ui/inspector.rs:2802-2819, 2887-2902`; MCP `camera_set_pose` di `crates/tessel-app/src/app.rs:501-518` & `crates/tessel-ai/src/tools/project.rs:75-91`.
   - Gap: MCP hanya menerima boolean `telephoto` (22° vs 45°), belum menerima angka `fov_deg`.

### B. Sudah ada di `SceneState` / MCP, belum ada Panel Khusus di GUI
1. **`LookDevPreset`** (`daylight`/`night`/`indoor`/`sunset`) — `state.rs:16-22, 309`, MCP `scene_set_lookdev`; **0 referensi di GUI**. Target: panel **Lighting & Atmosphere**.
2. **`CameraBookmark`s** (`scene.camera_bookmarks`) — `state.rs:26-32, 311`, MCP `scene_set_lookdev`; **0 referensi di GUI**. Target: panel **Camera** (Save / Jump / Delete).
3. **`NprLookParams`** (`msaa_samples` 1×/4×, `hatching_strength`) — `state.rs:46-50, 321`, MCP `scene_set_lookdev`; **0 referensi di GUI**. Target: panel **Lighting & Atmosphere / Viewport Quality**.
4. **`NodeExtras` & `CollisionHull`** — `state.rs:315-317`, MCP `scene_set_node_metadata`; **0 referensi di GUI**. Target: sub-group **Metadata & Collision** di **Transform & Material**.
5. **`ReferenceImagePlane`s & `MeshInstances`** — `state.rs:313-319`; belum punya panel GUI maupun tool MCP editor.

---

## 2. Rendering & Shader Hardcodes (`tessel-render` & `assets/shaders/`)

| Kategori | Lokasi & Nilai Hardcoded | Panel GUI & MCP Tool |
|---|---|---|
| **Viewport Background / Clear Color & Sky Reflection** | `viewport.rs:20-25` (`#0B0E14` linear sRGB), `glass_3d.wgsl:185-189` (sky reflection biru tetap) | Panel **Environment / Viewport** (`Background Color`, preset *Washi Paper* / *Studio Gray*, `Sky Horizon/Zenith`) + `scene_set_environment` |
| **Shadow & 3-Point Studio Lighting** | `mesh_pass.rs:13,1232-1243` (`shadow_strength = 0.55`, `SHADOW_MAP_SIZE = 2048`, 4 tint preset tetap), `mesh_3d.wgsl:112,251-262` (`1/2048`, `fill = 0.28`, `hemi = 0.28..0.46`, `rim = 0.12`) | Panel **Lighting & Atmosphere** (`Shadow Strength`, `Shadow Resolution/Bias`, `Key Light Color`, `Ambient/Fill/Rim Intensity`) + `scene_set_lighting` |
| **Sumi-e / NPR Lanjutan** | `mesh_3d.wgsl:125,209-245` (band thresholds `0.22`/`0.58`, band values `0.32`/`0.68`/`1.0`, `paper_grain` scale `24.0`, fresnel power `2.8`, spec threshold `0.45`, MatCap gain `1.4`), `outline_hull.wgsl:43` (`dist * 0.08`) | Panel **Sumi-e Style** (`Band Thresholds`, `Grain Scale`, `Rim Power`, `Outline Distance Scale`) + `scene_set_sumie_settings` |
| **Grid & Ground Shadow** | `grid.wgsl:67-90` (spacing/color/fade tetap), `shadow_pass.rs:40` (`opacity = 0.88`), `ground_shadow.wgsl:80-112` (pedestal warna gelap tetap, selalu tampil) | Panel **Viewport / Grid** (`Show Grid`, `Grid Spacing/Color/Opacity`, `Show Ground Shadow`, `Pedestal Color`) + `viewport_set_grid` |
| **Post-Process & Fog** | `post_process_pass.rs:361,414` (`bypass` paksa di NPR, `filter_radius = 1.0`), `bloom_downsample.wgsl:36` (`knee = threshold * 0.5`), `state.rs:155` (`fog_start` max `500.0` vs `5000.0` di `mesh_pass.rs:1260`) | Panel **Lighting & Atmosphere** (`Bloom Radius`, `Allow Bloom in NPR`, samakan `fog_start` hingga `5000.0`) + `scene_set_post_process` |

---

## 3. Core Domain, Tools & Export Pipeline Hardcodes (`tessel-core` & `tessel-io`)

| Kategori | Lokasi & Nilai Hardcoded | Panel GUI & MCP Tool |
|---|---|---|
| **Scene & History** | `state.rs:398` (`unit_scale = 0.1`), `history.rs:6` (`DEFAULT_MAX_HISTORY = 256`), `palette/store.rs:21-39` (8 warna default tetap), `state.rs:586` (parent chain cap `16`) | **Scene / Preferences** (`Unit Scale`, `Undo Limit`, `Palette Presets`) + `scene_set_settings` |
| **Pixel Onion-Skin** | `pixel/canvas.rs:67,243-246` (`fps = 8`, hanya 1 frame sebelumnya dengan tint biru hardcoded) | Panel **Pixel Timeline / Onion Skin** (`Prev/Next Color`, `Opacity`, `Frame Range`) + `pixel_set_onion_skin` |
| **Sculpt / Paint / Bake Caps** | `mesh/sculpt.rs:114-202` (falloff kuadratik tetap, `Inflate 0.25`, `Crease 0.2`), `mesh/texture.rs:6-19` & `mesh/bake.rs:98-100` (max resolusi `1024px`) | Panel **Sculpt / Paint / Bake** (`Falloff Curve`, resolusi hingga `2048`/`4096`) + parameter opsional pada MCP tool terkait |
| **Cloth & IK Solver** | `character/cloth.rs:318-336` (wave/flutter/gravity/12 iterasi CCD/Linear tetap), `character/ik.rs:104-211` (`pole = Vec3::Z`, max chain `32`, max iter `64`) | Panel **Rig / Cloth / IK** (`Stiffness`, `Wave Freq`, `IK Iterations/Tolerance`, `Interpolation`) + parameter di `bake_cloth_animation` / `solve_chain_ik` |
| **Export Pipeline (`tessel-io`)** | `tessel-io/src/lib.rs:101-107` (hanya 3 skala `1`/`100`/`1000`, tanpa `Z-up`/`Pivot`), `gltf/writer.rs:219` (sampler nearest, tanpa `selected_only`), `sprite.rs:66-190` (strip horizontal tanpa padding/grid, GIF `speed = 10` & `Repeat::Infinite` tetap) | **Export Dialog** (`Custom Scale`, `Up Axis Y/Z`, `Pivot`, `Selected Only`, `Sprite Padding/Grid`, `GIF Quality/Loop`) + parameter di `export_*` MCP tools |

---

## 4. GUI / Layout Hardcodes (`tessel-app`)

1. **Sidebar kanan non-resizable (`256.0px`)**: `inspector.rs:208-210` (`.exact_width(256.0).resizable(false)`) → ubah ke `.default_width(256.0).width_range(220.0..=420.0).resizable(true)` dengan kolom palette dinamis.
2. **Duplikasi `default_showcase_camera` & `45.0°` FOV**: `app.rs:505,877-883` dan `inspector.rs:176-181` → satukan ke `OrbitCamera::default_showcase()` dan `OrbitCamera::DEFAULT_FOV_Y_RADIANS` di `tessel-render`.
3. **Gizmo hit radius & drag sensitivity**: `viewport.rs:1003,2563,2692,2718,2765` → pindahkan ke `AppSettings` atau skalakan adaptif dengan `pixels_per_point`.
