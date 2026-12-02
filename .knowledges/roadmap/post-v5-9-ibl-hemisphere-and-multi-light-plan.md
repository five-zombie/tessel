# Post-v5.9 HDRI IBL, Hemisphere Light & Multi-Light Plan

**Status:** `DONE` (`C1a: DONE; C1b: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian pencahayaan Fase `C1` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `5.txt`).
> **Boundary Sky Background**: Render latar belakang langit (`SkyPreset` Pagi–Malam–Custom & sun disc) dimiliki oleh [`post-v5-9-viewport-background-options-plan.md`](./post-v5-9-viewport-background-options-plan.md). Plan ini fokus pada **IBL refleksi ambient**, **Hemisphere Light**, dan **Multi-Light (Point/Spot/Rim)**.

---

## 1. Tujuan

Menghilangkan kesan miniatur/plastik dari satu directional light tunggal dengan menambahkan ambient sky-ground bounce (IBL + Hemisphere Light) serta dukungan Point/Spot/Rim lights.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **C1a** | Sky/HDRI IBL pada `scene_set_lookdev` & Hemisphere Light (`sky_color`, `ground_color`, `intensity`) | 4 (`core`, `render`, `ai`, `app`) + WGSL | `true` | **`neon`** | **`high`** | `DONE` |
| **C1b** | Multi-Light Nodes (`Point`, `Spot`, `Rim`) pada scene state, shader PBR/HDR, MCP tools (`scene_add_light`, `scene_update_light`, `scene_list_lights`), & GUI Inspector | 4 (`core`, `render`, `ai`, `app`) + WGSL | `true` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi

### Fase C1a — IBL & Hemisphere Light (`DONE`)
1. Tambah konfigurasi IBL / environment map reflection (serta integrasi dengan `sky_horizon_color`/`sky_zenith_color`) dan parameter Hemisphere Light pada `EnvironmentSettings` di `tessel-core` (`#[serde(default)]`).
2. Evaluasi IBL diffuse/specular term & hemisphere sky-ground bounce di shader PBR `tessel-render`.
3. Ekspos parameter pada `scene_set_lookdev` / `scene_set_environment` (`tessel-ai`) dan panel Environment (`tessel-app`).

### Fase C1b — Point, Spot & Rim Lights (`DONE`)
1. Tambah model light node (`Point`, `Spot` dengan `range`, `inner_cone_deg`, `outer_cone_deg`, `color`, `intensity`) di `tessel-core` via `Command`.
2. Tambah uniform buffer multi-light & attenuasi fisik pada shader `tessel-render` (bounded max active lights).
3. Tambah MCP tools (`scene_add_light`, `scene_update_light`, `scene_list_lights`) dan kontrol GUI outliner/inspector.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
