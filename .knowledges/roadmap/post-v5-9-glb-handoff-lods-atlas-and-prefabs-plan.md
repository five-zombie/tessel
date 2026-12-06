# Post-v5.9 Game-Engine .glb Handoff, Auto-LOD, Texture Atlas & Prefab Library Plan

**Status:** `PARTIAL` (`D3a: DONE; D3b: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Sumber**: Pecahan Fase `D3` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`4.txt`, `5.txt`, `6.txt`, `9.txt`).

---

## 1. Tujuan

Membuat aset blockout maupun produksi dari Tessel siap langsung masuk ke Blender, Godot, Unreal, dan Three.js dengan ukuran ringan, instancing/nama material terjaga, dukungan Auto-LOD & Texture Atlas, serta sistem Prefab lokal.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **D3a** | Normalisasi `mesh_import` (`target_height`, `center_pivot`, `auto_up_axis`) & Sistem Prefab / Library Lokal | 3 (`core`, `io`, `ai`) | `true` | **`neon`** | **`medium`** | `DONE` |
| **D3b** | `generate_lods` (Auto-LOD), Texture Atlas Merging, Preservasi Instancing + Nama Material Palet di `.glb`, & Budget Report di `mesh_preflight` | 3 (`core`, `io`, `ai`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase D3a — Import Normalization & Local Prefab Library (`DONE`)
1. Tambah opsi `target_height`, `center_pivot`, dan `auto_up_axis` pada `mesh_import` (`.obj`/`.glb`).
2. Tambah sistem Prefab / Library Lokal untuk menyimpan & memuat ulang grup aset (*reusable* lintas proyek).

### Fase D3b — .glb Export Optimization & Budget Report (`PENDING`)
1. Tambah `generate_lods` (mis. `[1.0, 0.5, 0.25]`) dan *Texture Atlas Merging* saat `project_export` `.glb`.
2. Pastikan setiap slot palet ter-export dengan nama material konsisten dan mempertahankan *shared mesh* / instancing (`scene_instance_node`).
3. Tambah *Scene Budget & Performance Report* (total segitiga, unique draw calls, estimasi memori tekstur, top heavy nodes) pada `mesh_preflight`.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
