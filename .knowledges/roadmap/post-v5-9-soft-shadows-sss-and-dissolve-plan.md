# Post-v5.9 Soft Shadows (PCF/PCSS), Wrap/SSS & Fresnel Dissolve Plan

**Status:** `DONE` (`C2a: DONE; C2b: DONE`, commit `0e9cb7e`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian shadow & shading material Fase `C2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `4.txt`).

---

## 1. Tujuan

Memperhalus bayangan sudut rendah (*sunset*), menghilangkan kesan tanah liat pada material organik (*wrap/SSS*), dan memberi efek uap/asap/air yang memudar alami di tepi (*Fresnel dissolve*).

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **C2a** | Soft Shadows (PCF/PCSS) & kontrol `shadow_bias` dinamis di shader, MCP, & GUI | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`medium`** | `DONE` |
| **C2b** | Wrap Lighting / Cheap SSS & Alpha-Blend Fresnel Soft-Edge + Procedural Noise Dissolve | 4 (`core`, `render`, `io`, `ai`) + WGSL | `true` | **`neon`** | **`high`** | `DONE` (`0e9cb7e`) |

---

## 3. Rincian Eksekusi

### Fase C2a — Soft Shadows & Shadow Bias (`DONE`)
1. Tambah `shadow_softness` (`pcf` / `pcss` radius) dan `shadow_bias` / `shadow_normal_bias` di `EnvironmentSettings` (`tessel-core`).
2. Perluas sampling shadow map di `tessel-render` (Poisson disk / variable penumbra PCF) untuk menghilangkan *peter-panning* dan tepi bergerigi.
3. Ekspos parameter pada `scene_set_environment`.

### Fase C2b — Wrap Lighting / SSS & Fresnel Dissolve (`DONE` — commit `0e9cb7e`)
1. Tambah properti material/node: `wrap_sss_strength` (`0.0..=1.0`), `sss_tint` (`[1.0, 0.35, 0.2]`), `fresnel_fade_power` (`0.0..=8.0`), `dissolve_noise_scale` (`0.5..=64.0`, default `6.0`), `dissolve_threshold` (`0.0..=1.0`) pada `PaletteEntry`, `MeshMaterial`, dan `NodeMaterialOverride` dengan `#[serde(default)]`, validasi finite/clamp di command bus, serta chunk splitting untuk translucent mesh.
2. Evaluasi wrap diffuse warm-shift dan Fresnel alpha falloff + FBM noise dissolve (`assets/shaders/common/wrap_sss_and_dissolve.wgsl`) di `mesh_3d.wgsl` & `glass_3d.wgsl` (LUT 256×4 `Rgba16Float`, `MaterialUniform` 128B, otomatis `alpha_blend` saat `fresnel_fade_power > 0.0`), serta uji GPU smoke `smoke_c2b_wrap_sss_warm_shift_and_fresnel_noise_dissolve`.
3. Safe glTF 2.0 export/import fallback (`alphaMode: "BLEND"` / `"MASK"`, `extras` metadata, `c2b_glb_export_writes_safe_alpha_fallback_and_roundtrips_wrap_sss_and_dissolve_extras`).
4. Ekspos via tool MCP baru `palette_set_material` & `scene_set_node_shading`, serta paritas penuh pada `palette_set_color` & `mesh_set_material` (`tessel-ai`, total 216 MCP / 211 Direct AI).

---

## 4. Verification Gates (`0e9cb7e`)

1. `cargo fmt --check`: **PASS**
2. `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
3. `cargo test --workspace`: **PASS** (**547 passed / 0 failed / 0 ignored** — `tessel-core`: 166, `tessel-app`: 132, `tessel-ai`: 119, `tessel-io`: 72, `tessel-render`: 58 including 24 `gpu_smoke`)
4. `cargo tree -p tessel-core --depth 1`: **PASS** (`glam`, `serde`, `thiserror` only)
5. `knl-view sources sync`: **PASS** (`74676 files, 3345 symbols, 8536 edges`)
