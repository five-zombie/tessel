# Roadmap Plan — Post-v5.9 Audit Closure, SRP Modularization & Studio Polish

**Status:** `DONE` (2026-11-27) — **Phase J (`J1`–`J4`), Phase K (`K1`–`K3`), Phase L (`L1`–`L2`), dan Phase M (`M1`–`M2`) DONE** (`164` MCP tools). Rencana terpadu pasca-`v5.9` yang menghimpun seluruh temuan tersisa dari [`roasted/`](../roasted/) (`full-workspace-audit_v3.md`, `penilaian-studio_v1.md`) dan limitasi/fitur opsional di [`docs/known-limitations.md`](../docs/known-limitations.md) (§4 #10/#14/#16/#19 & §5), dengan evaluasi deterministik [`docs/plan-model-routing-rule.md`](../docs/plan-model-routing-rule.md).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

---

## 1. Konteks Baseline & Ruang Lingkup

- **Baseline saat ini (`v5.9`):** Seluruh milestone `v1.0`–`v5.9`, Post-v5.3 Phase A–C, dan Post-v5.4 Phase F–I (`F1`–`F4`, `G1`–`G3`, `H1`–`H4`, `I1`–`I3`) berstatus **DONE** (`160` MCP tools).
- **Sumber sisa yang masuk ke roadmap ini:**
  1. [`roasted/full-workspace-audit_v3.md`](../roasted/full-workspace-audit_v3.md): item `A3` (encapsulation `SceneState`), `O1` (`tracing-appender` + redaksi header/log storm), `R1` (file >2.000 baris tersisa: `gltf.rs` 3.283, `mesh/ops.rs` 2.993, `tools.rs` 2.392), `§3` (verifikasi paritas skema MCP vs handler & determinisme ekspor `gltf.rs`), dan `§4` (`cargo-deny` + fuzzing parser untrusted).
  2. [`docs/known-limitations.md`](../docs/known-limitations.md): item opsional/lanjutan §4 (#10 *MatCap* kustom, #14 *Face SDF Shadow Map*, #16 *multi-level hatching ramp* & *auto texel-density normalizer*, #19 **4× MSAA** viewport) serta §5 (manual UV seam editor & organic sculpting brush).
- **Tetap Di Luar Cakupan (*By Design* / Pending Premium):**
  - Runtime particle/trail VFX dan runtime physics/ragdoll ([`known-limitations.md`](../docs/known-limitations.md) §3).
  - Produk premium terpisah: [`multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md) & [`remote-web-adapter-premium-plan.md`](../futures/remote-web-adapter-premium-plan.md) (`PENDING`).

---

## 2. Fase Eksekusi (Evaluasi `plan-model-routing-v1`)

Aturan deterministik: `IF crates_touched >= 2 OR contract_change == true OR complexity == "high" OR risk == "high" THEN neon ELSE hydrogen`.

### Phase J — Observability, Encapsulation & Audit Verification — `DONE` (2026-11-27)

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **J1. Observability `tracing-appender` & Redaksi Log** | Implementasi rotasi log file (`error-and-logging.md`), redaksi header/token lintas-crate, & batas laju anti *log storm* | 2 (`tessel-app`, `tessel-ai`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-27)** |
| **J2. Encapsulation `SceneState` (UI State vs Domain)** | Audit pemanggil mutator publik `scene/state.rs:153-166`, pisahkan UI ephemeral state dari field domain yang wajib lewat `Command` bus | 2 (`tessel-core`, `tessel-app`) | `false` | `medium` | `low` | **`neon`** — **`DONE` (2026-11-27)** |
| **J3. Verifikasi Paritas MCP (`164` Tools) & Determinisme glTF** | Test otomatis paritas nama/schema `tools/` vs `translator/` + uji byte-determinism ekspor `gltf/` | 2 (`tessel-ai`, `tessel-io`) | `false` | `low` | `low` | **`neon`** — **`DONE` (2026-11-27)** |
| **J4. `cargo-deny` & Fuzzing Parser Untrusted** | Konfigurasi `deny.toml` (lisensi/advisory) + target fuzzing untuk parser `.tessel`, `.glb`/`.obj`/`.vox`, & HTTP MCP | 2 (`tessel-io`, `tessel-ai`) | `false` | `medium` | `low` | **`neon`** — **`DONE` (2026-11-27)** |

### Phase K — Modularisasi SRP File Besar (`R1`) — `DONE` (2026-11-27)

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **K1. Pecah `crates/tessel-io/src/gltf.rs` (3.283 baris)** | Dipisah ke `gltf/{mod,helpers,collect,writer,tests}.rs` + deduplikasi `collect_visibility_animated_nodes` & `is_custom_export_mesh` | 1 (`tessel-io`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-27)** |
| **K2. Pecah `crates/tessel-core/src/mesh/ops.rs` (2.993 baris)** | Dipisah ke `mesh/ops/{mod,primitives,edit,topology,tests}.rs` dengan re-export penuh tanpa perubahan API | 1 (`tessel-core`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-27)** |
| **K3. Pecah `crates/tessel-ai/src/tools.rs` (2.392 baris)** | Dipisah ke `tools/{mod,scene,voxel,pixel,mesh,character,project}.rs` + uji paritas tool unik | 1 (`tessel-ai`) | `false` | `low` | `low` | **`hydrogen`** — **`DONE` (2026-11-27)** |

### Phase L — Viewport 4× MSAA & NPR / *Sumi-e* Lanjutan — `DONE` (2026-11-27)

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **L1. Viewport `4× MSAA` Render Target & Resolve** | Tingkatkan `sample_count: 1` pada `mesh_pass.rs`/`viewport.rs` menjadi `4× MSAA` opsional dengan resolve pass & paritas screenshot/turntable | 1 (`tessel-render`) | `false` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |
| **L2. Slot *MatCap*, *Face SDF Shadow Map* & *Hatching Ramp*** | Tambah slot tekstur *MatCap*, *Face SDF Shadow Map* (dengan override arah cahaya), & *multi-level hatching ramp* pada material NPR | 4 (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-ai`) | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |

### Phase M — Authoring UV & Sculpting Lanjutan — `DONE` (2026-11-27)

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **M1. Auto Texel-Density Normalizer & Manual UV Seam Editor** | Penyeimbang skala UV antar-island berbasis texel density + tool tandai/potong UV seam manual di viewport & MCP | 3 (`tessel-core`, `tessel-app`, `tessel-ai`) | `true` | `high` | `low` | **`neon`** — **`DONE` (2026-11-27)** |
| **M2. Organic Sculpting Brush (Smooth, Inflate, Grab, Crease)** | Brush sculpt vertex real-time berbasis BVH + radius/falloff dengan dukungan `Command` undo/redo & simetri X-mirror | 3 (`tessel-core`, `tessel-app`, `tessel-ai`) | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |

---

## 3. Ringkasan Routing & Quality Gate

1. **Eksekusi `hydrogen` (3 sub-plan):** `K1`, `K2`, `K3` (refactor internal 1 crate, `contract_change: false`, `risk: low`).
2. **Eksekusi `neon` (8 sub-plan):** `J1`–`J4`, `L1`–`L2`, `M1`–`M2` (lintas crate `>= 2`, mengubah kontrak, atau `complexity`/`risk: high`).
3. **Quality Gate per sub-plan:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace` wajib lulus tanpa `unwrap()`/`expect()` di production path.
