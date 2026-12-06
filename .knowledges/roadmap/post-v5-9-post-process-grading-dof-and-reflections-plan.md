# Post-v5.9 Post-Process Color Grading, Vignette, DoF & Reflections Plan

**Status:** `DONE` (`C2c–C2d: DONE`, commit `354388d`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Sumber**: Pecahan bagian post-process & refleksi Fase `C2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`4.txt`, `5.txt`, `9.txt`).

---

## 1. Tujuan

Menyatukan tone warna scene lewat *color grading*, *vignette*, dan *Depth of Field* ringan di post-process, serta menambahkan refleksi cubemap/planar dan *anisotropic filtering* untuk air, logam, dan tekstur jalan/jeruji.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **C2c** | Color Grading (`contrast`, `saturation`, `split_toning`), Vignette & Depth of Field pada `scene_set_post_process` | 4 (`core`, `render`, `ai`, `app`) + WGSL | `true` | **`neon`** | **`high`** | `DONE` (`354388d`) |
| **C2d** | Sky/Cubemap & Planar Reflection + Mipmapping & Anisotropic Filtering di viewport | 4 (`core`, `render`, `ai`, `app`) + WGSL | `true` | **`neon`** | **`high`** | `DONE` (`354388d`) |

---

## 3. Rincian Eksekusi

### Fase C2c — Color Grading, Vignette & DoF (`DONE` — commit `354388d`)
1. Perluas `PostProcessSettings` di `tessel-core` (`crates/tessel-core/src/scene/state.rs`) dengan `contrast`, `saturation`, `shadow_tint`, `highlight_tint`, `vignette_strength`, `dof_enabled`, `dof_focus_distance`, dan `dof_aperture` (seluruhnya memakai `#[serde(default)]`, default netral, validasi finite & safe clamping, serta undo/redo tests di `crates/tessel-core/src/command/bus/tests.rs`).
2. Implementasikan di `tessel-render` (`assets/shaders/post_composite.wgsl`, `crates/tessel-render/src/post_process_pass.rs`, `crates/tessel-render/src/ssao_pass.rs`, `crates/tessel-render/src/viewport.rs`): perluasan `PostProcessUniform` ke 112B, shared 1x `Depth32Float` prepass (`execute_depth_prepass_only` saat DoF aktif tanpa SSAO), 12-tap Golden-Angle Poisson bokeh disc DoF di linear HDR dengan depth-aware background-bleed guard (perspective + orthographic), filmic power contrast di sekitar mid-gray `0.18`, saturation, perceptual `sqrt(luma)` split-toning, radial vignette, bypass otomatis pada Draft/Clay/NPR, dan GPU smoke test `smoke_c2c_color_grading_split_toning_vignette_and_dof`.
3. Sinkronkan `scene_set_post_process` di `tessel-ai` (`crates/tessel-ai/src/tools/scene.rs`, `crates/tessel-ai/src/translator/scene.rs`, `crates/tessel-ai/src/tools/mod.rs`) termasuk schema, validasi argumen, summary JSON, undo/redo, & legacy serde tests, serta tambahkan kontrol GUI Inspector + test coverage di `tessel-app` (`crates/tessel-app/src/ui/inspector.rs`).

### Fase C2d — Reflections, Mipmapping & Anisotropic Filtering (`DONE` — commit `354388d`)
1. Perluas `EnvironmentSettings` di `tessel-core` (`crates/tessel-core/src/scene/state.rs`) dengan `reflection_probe_enabled`, `reflection_probe_intensity`, `planar_reflection_enabled`, `planar_reflection_height`, `planar_reflection_intensity`, dan `planar_reflection_roughness_cutoff` (dengan `#[serde(default)]`, validasi finite, clamping, dan undo/redo tests).
2. Implementasikan di `tessel-render` (`crates/tessel-render/src/mipmap.rs`, `crates/tessel-render/src/reflection_pass.rs`, `assets/shaders/reflection_cube.wgsl`, `assets/shaders/common/ibl_and_hemisphere.wgsl`, `assets/shaders/common/mesh_bindings_and_shadow.wgsl`, `assets/shaders/common/shadow_map_uniform.wgsl`, `assets/shaders/mesh_3d.wgsl`, `assets/shaders/glass_3d.wgsl`, `crates/tessel-render/src/mesh_pass.rs`, `crates/tessel-render/src/vertex.rs`, `crates/tessel-render/src/shaders.rs`, `crates/tessel-render/src/viewport.rs`): generasi mipmap chain penuh di CPU (`MipmapFilter::{SrgbColor, LinearData, NormalMap}`, NPOT-safe) + `anisotropy_clamp: 16` trilinear sampler + uniformity-safe `textureSampleGrad` pada albedo/normal/AO/hatching mesh (mempertahankan Nearest tajam pada 256×1 palette LUT, 256×4 material LUT, dan sprite 3D PixelCanvas), 64×64×6 5-mip prefiltered HDR Sky/Environment Cubemap Reflection Probe (environment/sun-hash cached), half-resolution real-time horizontal Planar Reflection pass (`pipeline_planar_reflection` 1x MSAA, underwater plane clip, reflected winding flip, dummy 1×1 read-hazard-free binding, seamless `alpha=0` fallback ke cubemap sky), `ShadowMapUniform` 368B, validasi headless Naga `reflection_cube.wgsl`, serta GPU smoke test `smoke_c2d_mipmaps_anisotropy_cubemap_and_planar_reflections`.
3. Sinkronkan `scene_set_environment` di `tessel-ai` (schema reflection probe & planar reflection, validasi, & tests) serta tambahkan kontrol GUI Inspector Cubemap Reflection Probe & Planar Reflections di bawah Environment (`crates/tessel-app/src/ui/inspector.rs`).

---

## 4. Verification Gates (`354388d`)

1. `cargo fmt --check`: **PASS**
2. `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
3. `cargo test --workspace`: **PASS** (**557 passed / 0 failed / 0 ignored** — `tessel-core`: 168, `tessel-app`: 132, `tessel-ai`: 119, `tessel-io`: 72, `tessel-render`: 66 including 26 `gpu_smoke`)
4. `cargo tree -p tessel-core --depth 1`: **PASS** (`glam`, `serde`, `thiserror` only)
5. `knl-view sources sync`: **PASS** (`74691 files, 3394 symbols, 8656 edges`)
