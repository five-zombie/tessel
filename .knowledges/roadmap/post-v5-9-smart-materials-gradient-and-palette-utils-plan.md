# Post-v5.9 Smart Material Noise, Triplanar, Patterns, Gradient & Palette Utils Plan

**Status:** `PARTIAL` (`C3a: PENDING; C3b: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Sumber**: Pecahan Fase `C3` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `6.txt`, `7.txt`, `8.txt`).

---

## 1. Tujuan

Memperkaya *look-dev* dan variasi material di Tessel dengan tekstur prosedural (noise, triplanar, pattern generator, preset PBR), gradien/blending vertex color, variasi tint per node, serta utilitas perapihan palet.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **C3a** | Smart Material procedural noise + auto-normal & triplanar mapping, Pattern Fill (`brick`/`shingles`/`cobblestone`/`stripes`), & Preset Material PBR | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |
| **C3b** | `mesh_paint_gradient`, Vertex Color Blending antar material, Per-Node Color Tint & Roughness Offset, serta `palette_remap` / `palette_prune` | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`medium`** | `DONE` |

---

## 3. Rincian Eksekusi

### Fase C3a — Procedural Smart Material, Patterns & PBR Presets (`PENDING`)
1. Tambah parameter noise (`stone_grain`, `plaster`, `wood`, `organic_muscle`) dan generator auto-normal/bump + triplanar projection pada `mesh_fill_smart_material`.
2. Tambah generator pola prosedural (*brick*, *shingles*, *cobblestone*, *stripes*) ke tekstur mesh.
3. Sediakan preset material PBR bawaan (`stone_weathered`, `terracotta`, `dark_iron`, `organic_matte`, `water`).

### Fase C3b — Gradient, Vertex Color Blend, Node Tint & Palette Utils (`DONE`)
1. Tambah `mesh_paint_gradient` (gradien vertikal untuk dasar dinding/rumah) dan dukungan Vertex Color Blending untuk transisi mulus antar material.
2. Tambah per-node `color_tint` & `roughness_offset` tanpa menduplikasi slot palet.
3. Tambah tool `palette_remap` (ganti `palette_index` lintas scene) dan `palette_prune` (bersihkan slot tak terpakai).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
