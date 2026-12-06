# Post-v5.9 Real-Time Screen-Space Ambient Occlusion (SSAO) Plan

**Status:** `DONE` (`C1c: DONE`, commit `ee9c76c`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian SSAO Fase `C1` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`).

---

## 1. Tujuan

Menghadirkan bayangan kontak (*contact shadows*) real-time pada sudut bangunan, dasar tembok, dan lipatan geometri agar objek 3D terasa menapak berbobot di viewport maupun screenshot.

---

## 2. Rincian Eksekusi

### Fase C1c — SSAO Pipeline, Settings & MCP Parity (`DONE` — commit `ee9c76c`)
1. **`tessel-core`**: Tambah setting SSAO (`ssao_enabled`, `ssao_radius`, `ssao_intensity`, `ssao_bias`) pada `PostProcessSettings` dengan `#[serde(default)]` dan validasi finite/clamp di `Command::SetPostProcess`.
2. **`tessel-render` + WGSL**:
   - `SsaoPass` (`ssao_pass.rs`), `assets/shaders/ssao_gbuffer.wgsl` (1x single-sample depth + view-space normal prepass menggunakan 24B `StructuralVertex`), `assets/shaders/ssao.wgsl` (32-sample Halton hemisphere kernel + 4×4 Bayer rotation noise texture, perspective + orthographic), `assets/shaders/ssao_blur.wgsl` (separable 5-tap H/V edge-preserving bilateral blur).
   - AO modulation dengan HDR emissive preservation pada `post_composite.wgsl`, pemintasan otomatis saat `draft_mode == true`, `structural_clay_only == true`, dan mode NPR/analisis terpusat, serta `smoke_c1c_realtime_ssao_contact_shadows_draft_bypass_and_msaa_parity` GPU smoke test.
3. **`tessel-ai` & `tessel-app`**: Ekspos parameter SSAO di `scene_set_post_process` (schema, translator, validation, undo, serde tests) serta checkbox `Screen-Space AO (SSAO)` dan slider `Radius (m)` / `Intensity` / `Bias` di `show_post_process_section` (`ui/inspector.rs`) beserta GUI click/reset/undo test coverage.

---

## 3. Verification Gates (`ee9c76c`)

1. `cargo fmt --check`: **PASS**
2. `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
3. `cargo test --workspace`: **PASS** (**543 passed / 0 failed / 0 ignored** — `tessel-core`: 165, `tessel-app`: 132, `tessel-ai`: 118, `tessel-io`: 71, `tessel-render`: 57 including 23 `gpu_smoke`)
4. `cargo tree -p tessel-core --depth 1`: **PASS** (`glam`, `serde`, `thiserror` only)
5. `knl-view sources sync`: **PASS** (`74675 files, 3323 symbols, 8470 edges`)
