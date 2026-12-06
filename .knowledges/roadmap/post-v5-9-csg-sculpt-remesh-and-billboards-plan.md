# Post-v5.9 CSG Boolean, Sculpt Brushes, Organic Remesh & Billboards Plan

**Status:** `PENDING` (`D2a–D2b: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan bagian geometri & sculpting Fase `D2` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `6.txt`, `7.txt`, `8.txt`).

---

## 1. Tujuan

Memungkinkan pemotongan/penggabungan solid (*CSG Boolean*), pemahatan detail anatomi/arsitektur (*sculpt brushes*, *bridge/stitch*, *live mirror*), konversi mulus Voxel → Mid-Poly (*organic remesh*), serta pembuatan *billboard cards* ringan untuk dedaunan dan efek uap.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **D2a** | CSG Boolean (`Union` / `Difference` / `Intersection`), Bridge / Stitch antar mesh, & Live Symmetry `mirror_x` di tool edit mesh | 2 (`core`, `ai`) | `true` | **`neon`** | **`xhigh`** | `PENDING` |
| **D2b** | Sculpt Brushes (`flatten`, `pinch`, `draw_sharp`) + Soft-Paint (`mesh_paint_spot`), Voxel Organic Smooth Remesh (`voxel_convert_to_lowpoly`), & `mesh_create_billboard` | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase D2a — CSG Boolean, Bridge/Stitch & Live Symmetry (`PENDING`)
1. Implementasikan operasi CSG Boolean (`Union`, `Difference`, `Intersection`) yang manifold-safe di `tessel-core` + expose via MCP.
2. Tambah tool Bridge / Stitch antar *edge loop* / *voxel-remesh union* lokal untuk menyambung kepala/leher/bahu dengan mulus.
3. Tambah parameter `mirror_x: true` pada tool edit (`mesh_extrude_face`, `mesh_inset_face`, `mesh_move_vertices`).

### Fase D2b — Sculpt Brushes, Organic Remesh & Billboards (`PENDING`)
1. Lengkapi `mesh_sculpt_stroke` dengan brush `flatten`, `pinch`, dan `draw_sharp`, serta *soft falloff* pada `mesh_paint_spot`.
2. Tambah opsi *smooth remesh* (Dual Contouring / Laplacian smooth opsional) pada `voxel_convert_to_lowpoly`.
3. Tambah `mesh_create_billboard` (crossed-plane / camera-facing cards bertekstur alpha).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
