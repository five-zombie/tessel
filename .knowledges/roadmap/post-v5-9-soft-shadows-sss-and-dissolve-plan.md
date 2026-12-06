# Post-v5.9 Soft Shadows (PCF/PCSS), Wrap/SSS & Fresnel Dissolve Plan

**Status:** `PARTIAL` (`C2a: DONE; C2b: PENDING`)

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
| **C2b** | Wrap Lighting / Cheap SSS & Alpha-Blend Fresnel Soft-Edge + Procedural Noise Dissolve | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase C2a — Soft Shadows & Shadow Bias (`DONE`)
1. Tambah `shadow_softness` (`pcf` / `pcss` radius) dan `shadow_bias` / `shadow_normal_bias` di `EnvironmentSettings` (`tessel-core`).
2. Perluas sampling shadow map di `tessel-render` (Poisson disk / variable penumbra PCF) untuk menghilangkan *peter-panning* dan tepi bergerigi.
3. Ekspos parameter pada `scene_set_environment`.

### Fase C2b — Wrap Lighting / SSS & Fresnel Dissolve (`PENDING`)
1. Tambah properti material/node: `wrap_sss_strength` + `sss_tint`, serta `fresnel_fade_power` + `dissolve_noise_scale`/`dissolve_threshold`.
2. Evaluasi wrap diffuse warm-shift dan Fresnel alpha falloff + noise dissolve di shader PBR/transparent `tessel-render` (termasuk fallback aman untuk glTF export).
3. Ekspos via `palette_set_material` / `scene_set_node_shading` (`tessel-ai`).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
