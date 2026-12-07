# Post-v5.9 Dynamic Settings, Hardcode Removal & GUI↔MCP 1:1 Parity Plan

**Status:** `DONE` (`S1–S5: DONE`, S5 final parity commit `b4d3ff5`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
reasoning_effort: high
```

> **Routing per Fase**: Fase `S1`, `S3`, `S4`, `S5` wajib `neon` (lintas `>= 2` crate / mengubah `Command`, `.tessel`, WGSL, atau skema MCP). Fase `S2` cukup `hydrogen` (lokal di `tessel-app`, `contract_change: false`, memakai `Command` & `SceneState` yang sudah ada).

---

## 1. Sumber Temuan & Tujuan

Plan ini menyatukan dan menuntaskan seluruh temuan dari tiga dokumen audit terbaru:
- `roasted/full-workspace-audit_v4.md` (3 temuan minor non-blocking)
- `roasted/hardcode-and-gui-mcp-parity-audit_v1.md` (konstanta hardcoded di render/shader/core/export/GUI)
- `roasted/gui-mcp-tools-parity-audit_v1.md` (12 celah GUI→MCP & 75 fitur authoring/export MCP→GUI)

**Target akhir**: Menjadikan parameter studio yang masih hardcoded bersifat dinamis (tersimpan di `SceneState`, undoable lewat Single Command Bus, backward-compatible `#[serde(default)]`) serta menutup celah paritas 1:1 antara panel **GUI** dan tool **MCP**.

---

## 2. Matriks Roadmap, Model & Effort

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **S1** | Audit v4 Closure, Quick-Win GUI→MCP Parity & Resizable Sidebar | 4 (`core`, `render`, `ai`, `app`) | `true` | **`neon`** | **`medium`** |
| **S2** | Panel GUI untuk Fitur `SceneState`/MCP yang Sudah Ada | 1 (`app`) | `false` | **`hydrogen`** | **`medium`** |
| **S3** | Dynamic Environment, Lighting, Grid, Ground Shadow & Sumi-e Shader | 4 (`core`, `render`, `ai`, `app`) + WGSL | `true` | **`neon`** | **`high`** |
| **S4** | Low-Poly/Mesh/Bake/Paint/Pixel Onion-Skin & Export Options Parity | 4 (`core`, `io`, `ai`, `app`) | `true` | **`neon`** | **`high`** |
| **S5** | Character Rig, IK, Cloth, Secondary Motion & Advanced Animation GUI | 3 (`core`, `ai`, `app`) | `true` | **`neon`** | **`xhigh`** |

---

## 3. Rincian Eksekusi per Fase

### Fase S1 — Audit Closure, Quick-Win GUI→MCP Parity & Layout Hygiene (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: medium`
- **Deliverables**:
  1. **Audit v4 Closure**:
     - Samakan batas atas `fog_start` ke `5000.0` di `tessel-core/src/scene/state.rs`, `tessel-app/src/ui/inspector.rs`, dan `tessel-render/src/mesh_pass.rs`.
     - Validasi ketat boolean `telephoto`/`orthographic` di `camera_set_pose` (`tessel-app/src/app.rs`) agar mengembalikan `InvalidArguments` saat non-boolean.
     - Tambah finite guard pada `light_azimuth`/`light_elevation` di `OrbitCamera::to_uniform` (`tessel-render/src/camera.rs`).
  2. **Quick-Win GUI → MCP Parity**:
     - Tambah MCP tool `scene_set_sumie_settings` (+ ekspos `sumie` di `scene_summary_json`).
     - Tambah parameter opsional `fov_deg` (`15.0..=110.0`) di `camera_set_pose`, `viewport_screenshot`, dan `viewport_render_turntable_gif`.
     - Tambah `camera_focus` (auto-fit ke node terpilih / bounds scene), `character_rename_bone`, `character_reparent_bone`, dan `project_new`.
  3. **GUI Layout Hygiene**:
     - Jadikan sidebar kanan `resizable(true)` (`.default_width(256.0).width_range(220.0..=420.0)`) dengan jumlah kolom Palette adaptif terhadap `ui.available_width()`.
     - Satukan `OrbitCamera::default_showcase()` & `OrbitCamera::DEFAULT_FOV_Y_RADIANS` di `tessel-render`.

### Fase S2 — Panel GUI untuk Fitur `SceneState`/MCP yang Sudah Ada (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: medium`
- **Deliverables** (100% di `tessel-app`, memakai `Command` yang sudah tersedia):
  1. **Lighting & Atmosphere**: Tambahkan selector `LookDevPreset` (`Daylight`/`Night`/`Indoor`/`Sunset`) dan `NprLookParams` (`MSAA 1×/4×`, `Hatching Strength`).
  2. **Camera Panel**: Tambahkan sub-section `Camera Bookmarks` (Save current camera, Jump to bookmark, Delete).
  3. **Transform & Material**: Tambahkan sub-section collapsible `Metadata & Collision` untuk `NodeExtras` dan `CollisionHull`, serta tombol `Duplicate` di Scene Outliner.
  4. **Pixel & Export Dialog**: Tambahkan kontrol `Pixel FPS` di Pixel Timeline, `Export Sprite Sheet` & `Viewport Screenshot (PNG)` di Export Dialog, serta `Import .vox` di menu File/Top Bar.

### Fase S3 — Dynamic Environment, Lighting, Grid, Ground Shadow & Sumi-e Shader (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: high`
- **Deliverables**:
  1. Tambah `EnvironmentSettings` & `LightingSettings` di `tessel-core` (`#[serde(default)]`, `Command::SetEnvironmentSettings`, `Command::SetLightingSettings`) untuk:
     - Viewport Background / Clear Color (termasuk preset *Dark Studio*, *Neutral Gray*, *Washi Paper*) + Sky Reflection colors untuk `glass_3d.wgsl`.
     - `Shadow Strength` (`0.0..=1.0`), `Key Light Color`, `Ambient/Fill/Rim Intensity`.
     - `Grid` (`show_grid`, `grid_spacing`, `grid_opacity`, `grid_color`) & `Ground Shadow` (`show_ground_shadow`, `shadow_opacity`, `pedestal_color`).
  2. Perluas `SumieSettings` dengan `band_thresholds`, `paper_grain_scale`, `ink_rim_power`, `outline_distance_scale`, serta opsi `bloom_radius` & `allow_post_process_in_npr` di `PostProcessSettings`.
  3. Update `ShadowMapUniform` / `GridUniform` / WGSL shaders (`mesh_3d.wgsl`, `outline_hull.wgsl`, `grid.wgsl`, `ground_shadow.wgsl`, `glass_3d.wgsl`, `post_process_pass.rs`), panel GUI terkait, dan MCP tools (`scene_set_environment`, `scene_set_lighting`, `viewport_set_grid`).

### Fase S4 — Low-Poly / Mesh / Bake / Paint / Pixel Onion-Skin & Export Options Parity (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: high`
- **Deliverables**:
  1. **Low-Poly & Mesh GUI**: Panel Procedural Mesh (`Lathe`, `Loft`, `Extruded Polygon`, `Curve Tube`, `Ribbon`), Deformers (`Taper`, `Bend`, `Join`, `Set Origin`, `Cleanup`, `Preflight`), dan 3D Texture Paint Layers + full `Bake Maps` (AO/Curvature/Thickness/Normal, resolusi hingga `2048`/`4096`).
  2. **Pixel & Sculpt**: Panel `Onion Skin` (`Prev/Next Color`, `Opacity`, `Frame Range`) + MCP `pixel_set_onion_skin`; opsi `Falloff Curve` di Sculpt Brush; `Voxel Ellipsoid Fill` di Voxel toolbar.
  3. **Export Pipeline (`tessel-io` + GUI + MCP)**: Tambah `Custom Scale`, `Up Axis (Y-Up / Z-Up)`, `Pivot Override`, `Selected Only`, `Sprite Sheet Padding & Grid`, dan `GIF Quality/Loop Count`.

### Fase S5 — Character Rig, IK, Cloth, Secondary Motion & Advanced Animation GUI (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: xhigh`
- **Deliverables**:
  1. **Rigging & Solvers GUI**: Panel 2-Bone & Chain IK (`Max Iterations`, `Tolerance`, `Pole Vector`), `Bone Scale`, `Bone Properties` (spring/limits), `Constraints`, `Sockets`, `Pose Presets`, dan `Foot Roll`.
  2. **Cloth & Secondary Motion GUI**: Panel `Cloth Bone Grid` & `Cloth Wind Bake` (stiffness, wave freq, flutter, interpolation) serta `Bake Spring Bones`.
  3. **Animation Timeline GUI**: `Remove Clip`, `Clip Layers` (additive/override + Bake), `Clamp Clip to Floor`, `Parent-Switch Keyframe`, `Visibility Keyframe`, `Animation Events`, dan `Node Transform Keyframe` (non-rig).

---

## 4. Verification Gates (Wajib Lulus di Setiap Akhir Fase)

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (termasuk unit test baru & GPU smoke tests untuk setiap perubahan shader/uniform)
4. `cargo tree -p tessel-core` (verifikasi headless invariant)
5. `knl-view sources sync` setelah semua edit selesai
