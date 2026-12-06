# Post-v5.9 Real-Time Screen-Space Ambient Occlusion (SSAO) Plan

**Status:** `PENDING` (`C1c: PENDING`)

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

### Fase C1c — SSAO Pipeline, Settings & MCP Parity (`PENDING`)
1. **`tessel-core`**: Tambah setting SSAO (`ssao_enabled`, `ssao_radius`, `ssao_intensity`, `ssao_bias`) pada `EnvironmentSettings` / `PostProcessSettings` dengan `#[serde(default)]` dan validasi finite/clamp di `Command`.
2. **`tessel-render`**:
   - Tambah depth/view-normal prepass atau target normal screen-space, pass kernel SSAO dengan noise rotation texture, serta pass bilateral blur.
   - Pastikan SSAO otomatis nonaktif saat `draft_mode == true` agar mode solid/modeling tetap ringan di iGPU.
3. **`tessel-ai` & `tessel-app`**: Ekspos parameter SSAO di `scene_set_post_process` dan panel Post-Process GUI, plus GPU smoke test.

---

## 3. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
