# Post-v5.9 Poly Tier Entity Separation, Issue #7, Security & Deduplication Plan

**Status:** `DONE` (`TE1–TE5: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: medium
risk: medium
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`TE1`**: Cukup **`hydrogen`** (`crates_touched: 3` [`tessel-io`, `tessel-ai`, `tessel-app`], `contract_change: false`, `complexity: low`, `risk: medium` — upgrade `serde_json >= 1.0.157`, validasi ukuran GLB sebelum alokasi, tutup celah confirmation gate Direct AI, whitelist `character_sample_pose` di View Renderer, dan perbaikan error handling settings/token).
> - **`TE2`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-ai`, `tessel-app`], `contract_change: true`, `complexity: medium`, `risk: medium` — pemisahan identitas entitas 4 tier Poly pada `type_file`/report/`scene_inspect` dan penghapusan cap `10_000` `low-poly` yang bocor ke `low-mid`/`mid`/`mid-high`).
> - **`TE3`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: medium` — dukungan `segments` + `smooth_shading`/`auto_smooth_angle_deg` tier-aware pada primitif, penurunan `MIN_PRIMITIVE_SIZE` ke skala sub-milimeter, dan perbaikan topologi `beveled_cube`).
> - **`TE4`**: Cukup **`hydrogen`** (`crates_touched: 5`, `contract_change: false`, `complexity: medium`, `risk: low` — konsolidasi konstanta & fungsi duplikat lintas crate ke `tessel-core` tanpa mengubah kontrak publik).
> - **`TE5`**: Cukup **`hydrogen`** (`crates_touched: 5`, `contract_change: false`, `complexity: low`, `risk: low` — sinkronisasi komentar jumlah grouped tool `17`, pembersihan `dead_code`, & full workspace quality gates).

---

## 1. Sumber Audit (Roasted)

Plan ini mengangkat seluruh temuan dari 3 artefak audit di `.knowledges/roasted/`:
1. [poly-tiers-entity-separation_v1.md](../roasted/poly-tiers-entity-separation_v1.md) (`PE-01`..`PE-05`)
2. [github-issues-audit_v1.md](../roasted/github-issues-audit_v1.md) (`GH-04`..`GH-07`, Issues `#4`–`#7`)
3. [raw-workspace-audit_v2.md](../roasted/raw-workspace-audit_v2.md) (`RA-01`..`RA-12`)

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **TE1** | **Security, RUSTSEC & Guard Hardening**: `GH-04`..`GH-06`, `RA-01`, `RA-02`, `RA-09`, `RA-10` | 3 (`io`, `ai`, `app`) | `false` | `low` | `medium` | **`hydrogen`** | Low | `DONE` |
| **TE2** | **Poly 4-Tier Entity, Report & Triangle-Cap Separation**: `PE-01`, `PE-02`, `PE-04`, `PE-05`, `RA-04` | 3 (`core`, `ai`, `app`) | `true` | `medium` | `medium` | **`neon`** | Medium | `DONE` |
| **TE3** | **Tier-Aware Primitives, Sub-5mm Precision & `beveled_cube` Fix**: `GH-07`, `PE-03` | 2 (`core`, `ai`) | `true` | `medium` | `medium` | **`neon`** | Medium | `DONE` |
| **TE4** | **Cross-Crate Constant & Helper Deduplication**: `RA-03`, `RA-05`..`RA-08` | 5 (`core`, `render`, `io`, `ai`, `app`) | `false` | `medium` | `low` | **`hydrogen`** | Medium | `DONE` |
| **TE5** | **Docs Hygiene, Dead Code & Workspace Quality Gates**: `RA-11`, `RA-12` | 5 (`core`, `render`, `io`, `ai`, `app`) | `false` | `low` | `low` | **`hydrogen`** | Low | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase TE1 — Security, RUSTSEC & Guard Hardening (`hydrogen`) — `DONE`
- **Targets:** `GH-04`, `GH-05`, `GH-06`, `RA-01`, `RA-02`, `RA-09`, `RA-10`.
1. **`Cargo.toml` / `Cargo.lock`**:
   - Update `serde_json` ke `>= 1.0.157` untuk menutup `RUSTSEC-2026-0649`, `RUSTSEC-2026-0650`, dan `RUSTSEC-2026-0659`.
2. **`crates/tessel-io/src/mesh_io.rs`**:
   - Validasi batas buffer GLB (`base_offset + count * stride <= buf.len()`) sebelum memanggil `Vec::with_capacity(count)` pada pembacaan accessor.
3. **`crates/tessel-ai/src/direct/mod.rs` & `translator/guards.rs`**:
   - Tambahkan `voxel_export`, `project_import_module`, `project_convert_legacy`, dan `character_retarget_mixamo` (kondisional saat `filename` diisi) ke confirmation gate Direct AI.
   - Tambahkan `character_sample_pose` ke `is_allowed_in_view_renderer`.
4. **`crates/tessel-app/src/app.rs` & `settings.rs`**:
   - Log warning / tampilkan status saat `studio.settings.save(...)` gagal alih-alih `let _ = ...`; buat penulisan token MCP non-Unix atomik.

### Fase TE2 — Poly 4-Tier Entity, Report & Triangle-Cap Separation (`neon`) — `DONE`
- **Targets:** `PE-01`, `PE-02`, `PE-04`, `PE-05`, `RA-04`.
1. **`crates/tessel-core/src/scene/studio.rs`, `nano.rs`, `state.rs`**:
   - Pisahkan representasi identitas keempat tier (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) sehingga tidak dicampuradukkan menjadi satu label `"Low-Poly"` / `"LowPolyMesh"` ambigu di report & state.
   - Sediakan profil kontrak per-tier pada `GroupTypeFile` (kapasitas segitiga `10k` / `30k` / `100k` / `250k`, default segmen, default auto-smooth, dan fallback yang tidak menurunkan tier menengah/tinggi ke `low-poly`).
2. **`crates/tessel-ai/src/translator/mod.rs`, `mesh.rs` & `crates/tessel-app/src/ui/inspector.rs`, `inspector_s4.rs`**:
   - Pastikan `scene_inspect`, `mesh_inspect`, dan `mesh_preflight` selalu melaporkan tier/`type_file` eksplisit yang akurat.
   - Hapus hardcode `10_000` pada `mesh_preflight` MCP, `inspector_s4.rs` (`preflight_max_tris`), dan fallback `50_000` di `inspector.rs` agar otomatis membaca cap tier aktif (`10k`/`30k`/`100k`/`250k`, max `ABSOLUTE_POLYGUARD_MAX_TRIANGLES = 250_000`).

### Fase TE3 — Tier-Aware Primitives, Sub-5mm Precision & `beveled_cube` Fix (`neon`) — `DONE`
- **Targets:** `GH-07`, `PE-03`.
1. **`crates/tessel-core/src/mesh/ops/primitives.rs` & `crates/tessel-ai/src/translator/mesh.rs`**:
   - Teruskan parameter `segments` (dan opsi `smooth_shading` / `auto_smooth_angle_deg`) dari `mesh_create(action="primitive")` ke generator `Cylinder`, `Cone`, `Sphere`, `Torus`, dan `Capsule` dengan default resolusi yang menyesuaikan `GroupTypeFile` aktif (tetap berbagi fungsi generator internal agar bebas duplikasi).
   - Turunkan `MIN_PRIMITIVE_SIZE` dari `0.005 m` ke `<= 0.0005 m` agar detail mekanis skala milimeter tidak terdistorsi.
2. **`crates/tessel-core/src/mesh/ops/surface_deform.rs` (atau modul `beveled_cube`)**:
   - Perbaiki kalkulasi normal/vertex pada `surface_deform(kind="beveled_cube")` untuk dimensi tipis/memanjang sehingga `validate_topology` lulus dengan `is_clean: true`, `degenerate_normals: 0`, dan `sliver_triangles: 0`.
   - Tambahkan warning di `mesh_preflight` saat primitif kasar (`segments <= 8`) dipakai di tier `mid-poly` / `mid-high-poly`.

### Fase TE4 — Cross-Crate Constant & Helper Deduplication (`hydrogen`) — `DONE`
- **Targets:** `RA-03`, `RA-05`, `RA-06`, `RA-07`, `RA-08`.
1. **`crates/tessel-core/` & `tessel-io/` / `tessel-ai/` / `tessel-app/`**:
   - Satukan batas koordinat voxel GUI vs MCP (`RA-03`), konstanta batas rig/animasi (`MAX_RIG_BONES`, `MAX_RIG_CLIPS`, `MAX_KEYFRAMES_PER_CHANNEL`, `MAX_EVENTS_PER_CLIP`), dan `CHUNK_SIZE = 16` (`RA-07`) ke single source of truth di `tessel-core`.
2. **Konsolidasi helper duplikat**:
   - Arahkan 5 implementasi procedural noise ke `tessel_core::math::procedural` (`RA-05`).
   - Konsolidasikan helper BVH/AABB/raycast (`aabbs_overlap`, `transform_aabb_finite`, `ray_aabb_hit`, `MAX_LEAF_TRIS`) (`RA-06`).
   - Konsolidasikan `count_boundary_edges`, `face_centroid_and_normal`, `safe_quat_normalize`, `sRGB <-> Linear`, `default_true`/`default_one`, dan konstanta ganda di `scene.rs` (`RA-08`).

### Fase TE5 — Docs Hygiene, Dead Code & Workspace Quality Gates (`hydrogen`) — `DONE`
- **Targets:** `RA-11`, `RA-12`.
1. Perbarui komentar jumlah grouped domain tools `16` → `17` di `grouped.rs` & `dispatch.rs` (`RA-11`) serta evaluasi/bersihkan `#[allow(dead_code)]` di `volume.rs` & `optimize.rs` (`RA-12`).
2. **Quality Gates (Verified):**
   - `cargo fmt --check` — `PASS`
   - `cargo clippy --workspace --all-targets -- -D warnings` — `PASS`
   - `cargo test --workspace -- --test-threads=1` — `PASS` (`787 passed`, termasuk `36/36 gpu_smoke`)
   - `cargo tree -p tessel-core --depth 1` — `PASS` (`glam`, `serde`, `thiserror`)
   - `knl-view sources sync` — `PASS`
