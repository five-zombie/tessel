# Roadmap Plan — Post-v5.3 Stabilization, Parity & v5.4–v5.9 Execution

**Status:** `DONE` (2026-11-27) — Phase A–C, `E1`/`E2`/`E5`, & `v5.4` **DONE** (2026-11-26); sisa `E3`/`E4`/`E6`–`E8` & `v5.5`–`v5.9` **DONE** (2026-11-27) melalui [`post-v5-4-hardening-and-stabilization-plan.md`](./post-v5-4-hardening-and-stabilization-plan.md) (`H3`, `I2`, `I3`). Rencana roadmap terpadu pasca-`v5.3` hasil sintesis [`docs/known-limitations.md`](../docs/known-limitations.md), [`roasted/`](../roasted/), [`features/`](../features/), dan [`futures/`](../futures/) (non-premium).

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

## 1. Ringkasan Cakupan & Pengecualian

- **Baseline saat ini (`v5.3`):** Fondasi `v1.0`–`v5.3` selesai (`138` MCP tools, `tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`, `tessel-app`). Crash `morphed_order` ([`gltf-morphed-order-assert_v1.md`](../roasted/gltf-morphed-order-assert_v1.md)) sudah ditutup (2026-11-25, 184 tests pass).
- **Cakupan Roadmap ini:**
  1. **Audit Hardening & Security/UX Fixes** ([`full-workspace-audit_v1.md`](../roasted/full-workspace-audit_v1.md), [`full-workspace-audit_v2.md`](../roasted/full-workspace-audit_v2.md))
  2. **MCP Ergonomics & Quirk Normalization** ([`qwen-mcp-friction_v1.md`](../roasted/qwen-mcp-friction_v1.md))
  3. **GUI-Only Parity & Embedded Direct AI Verification** ([`docs/known-limitations.md`](../docs/known-limitations.md) §5)
  4. **Non-Premium Futures `v5.4`–`v5.9`** ([`futures/v5-4-*`..`v5-9-*`](../futures/README.md))
  5. **Remaining Audit, Roasted & Limitation Hardening (`E1`–`E8`)** ([`full-workspace-audit_v1/v2`](../roasted/full-workspace-audit_v1.md), [`penilaian-studio_v1`](../roasted/penilaian-studio_v1.md), [`mcp-lowpoly-practice-findings_v1`](../roasted/mcp-lowpoly-practice-findings_v1.md), [`known-limitations.md`](../docs/known-limitations.md))
- **Di Luar Cakupan (Excluded):** [`multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md) dan [`remote-web-adapter-premium-plan.md`](../futures/remote-web-adapter-premium-plan.md) (produk premium terpisah).

---

## 2. Fase Eksekusi Bertahap (Dengan Evaluasi `plan-model-routing-v1`)

### Phase A — Audit Hardening, Security & Spec Parity (Pasca-Audit v1/v2)

| Sub-Plan / Tugas | Sumber | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **A1. Masking Token MCP & Redaksi Provider Error** (`mcp_dialog.rs`, `direct/mod.rs`) | Audit v1 & v2 | 2 (`tessel-app`, `tessel-ai`) | `false` | `low` | `high` | **`neon`** | **`DONE` (2026-11-26)** |
| **A2. Surfacing Error UI (Save/Open/Import/Undo/Redo) & `AppSettings::save -> Result` (`SettingsError`)** | Audit v1 | 1 (`tessel-app`) | `false` | `low` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **A3. Spec Parity `.tessel` (`file-format-spec.md` vs `project.rs`) + Uji Byte-Stability ZIP** | Audit v1 & v2 | 1 (`tessel-io`) | `true` | `medium` | `high` | **`neon`** | **`DONE` (2026-11-26)** |
| **A4. Perluasan Benchmark `perf_budget` & Hapus `.expect()` di Bench** | Audit v2 | 1 (`tessel-core`) | `false` | `low` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **A5. Hardware GPU Smoke Test Sampler `NonFiltering` & Timeout `capture_rgba_bytes`** | Audit v1 & v2 | 1 (`tessel-render`) | `false` | `medium` | `high` | **`neon`** | **`DONE` (2026-11-26)** |

### Phase B — MCP Ergonomics & Quirk Normalization

| Sub-Plan / Tugas | Sumber | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **B1. Dokumentasi Konvensi & Deskripsi Tool** (anchoring primitif, tanda rotasi bone, matriks export PNG) | `qwen-mcp-friction_v1.md` | 1 (`tessel-ai`) | `false` | `low` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **B2. Uji Pin Perilaku Quirk & Kurasi Resep `scene_batch`** | `qwen-mcp-friction_v1.md` | 1 (`tessel-ai`) | `false` | `low` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **B3. Normalisasi Parameter Eksplisit Anchor/Dry-Run Preview** | `qwen-mcp-friction_v1.md` | 2 (`tessel-core`, `tessel-ai`) | `true` | `medium` | `low` | **`neon`** | **`DONE` (2026-11-26)** |

### Phase C — GUI-Only Parity & Direct AI Verification

| Sub-Plan / Tugas | Sumber | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **C1. Paritas Tombol GUI terhadap Fitur MCP v4.x–v5.3** | `known-limitations.md` §5, `features/studio-ui/` | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **C2. Interactive Weight Painting Brush & Embedded Direct AI E2E Verification** | `known-limitations.md` §5, `features/ai-and-mcp/` | 3 (`tessel-app`, `tessel-core`, `tessel-ai`) | `true` | `high` | `high` | **`neon`** | **`DONE` (2026-11-26)** |

### Phase D — Non-Premium Futures (`v5.4` – `v5.9`)

Seluruh milestone `v5.4`–`v5.9` menyentuh **>= 2 crate** (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-ai`, `tessel-app`) serta menambah `Command` bus, MCP tools, dan/atau ekstensi ekspor glTF 2.0, sehingga **wajib `neon`**:

| Milestone | Fokus Utama | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **[`v5.4`](../futures/v5-4-advanced-deformation-secondary-motion-plan.md)** | Bone Grid, Morph Targets, Proxy Cage, VAT, Procedural Ribbon, Stick Gizmo | 4 | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-26)** |
| **[`v5.5`](../futures/v5-5-bone-rigging-completeness-plan.md)** | Bone Translation/Scale, Rotation Limits, Pole Vector, X-Ray/Heatmap, X-Mirror | 4 | `true` | `high` | `low` | **`neon`** — **`DONE` (2026-11-27, via `I3`)** |
| **[`v5.6`](../futures/v5-6-constraints-export-rig-management-plan.md)** | IK/FK Blend, Look-At, Root Motion, DQS Viewport, Bone Groups, Retargeting | 4 | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27, via `I3`)** |
| **[`v5.7`](../futures/v5-7-foot-secondary-productivity-physics-meta-plan.md)** | Reverse Foot Roll, Spring/Jiggle Bake, PSD, Pose Library, Events, Ragdoll Meta | 4 | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27, via `I3`)** |
| **[`v5.8`](../futures/v5-8-mesh-uv-scale-metadata-instancing-plan.md)** | Edge Loops, Skin-Aware LOD, Auto-UV/Atlas, ORM Packing, Collision Hulls, Instancing | 4 | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27, via `I3`)** |
| **[`v5.9`](../futures/v5-9-qa-modifier-lookdev-vfx-plan.md)** | Preflight QA, Non-Destructive Modifiers, HDRI/IBL, Bloom, Flipbook Baker | 4 | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27, via `I3`)** |

### Phase E — Remaining Audit, Roasted & Limitation Hardening (`DONE`)

Menutup sisa temuan dari [`full-workspace-audit_v1/v2`](../roasted/full-workspace-audit_v1.md), [`penilaian-studio_v1`](../roasted/penilaian-studio_v1.md), [`rachmanzz-audit-10-skills_v1`](../roasted/rachmanzz-audit-10-skills_v1.md), [`mcp-lowpoly-practice-findings_v1`](../roasted/mcp-lowpoly-practice-findings_v1.md) (#4, #6, #7 — setelah #1 ear-clipping, #2 `include_default_clips`, & #5 `CUBICSPLINE` easing selesai), serta item opsional [`known-limitations.md`](../docs/known-limitations.md) §4–§5:

| Sub-Plan / Tugas | Sumber | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **E1. MCP Ergonomics Lanjutan** (`world_rest_position` + label ruang pada `character_list_bones`, contoh `mesh_create_loft.sections`, & pengumuman `export_dir` di `initialize`/`scene_inspect`) | `mcp-lowpoly-practice-findings_v1.md` (#4, #6) | 1 (`tessel-ai`) | `false` | `low` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **E2. Hardening `SceneState` & Input Bounds** (hilangkan `unreachable!()` di `SceneState::new`, batas panjang nama node, & keputusan disiplin field `pub` vs accessor) | `full-workspace-audit_v1.md` (#2), `penilaian-studio_v1.md` (#5) | 1 (`tessel-core`) | `false` | `low` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **E3. Kebijakan Startup Fallback & Host Allowlist `base_url`** (eksplisitkan/dokumentasikan fallback `temp-dir`/settings/keyring + host-allowlist/peringatan egress `base_url`) | `full-workspace-audit_v1.md` (#3, #6) | 2 (`tessel-app`, `tessel-ai`) | `false` | `medium` | `high` | **`neon`** | **`DONE` (2026-11-27, via `H3`)** |
| **E4. True Cancel / `JoinHandle` Direct AI & HTTP Worker** (eliminasi cooperative-only stop-flag agar provider hung dapat dibatalkan bersih) | `penilaian-studio_v1.md` (#1), `rachmanzz-audit-10-skills_v1.md` | 2 (`tessel-ai`, `tessel-app`) | `false` | `high` | `high` | **`neon`** | **`DONE` (2026-11-27, via `H3`)** |
| **E5. Validasi glTF Independen & Hierarchy Depth >16** (verifikasi ekspor `.glb` via `gltf::Gltf::from_slice` + uji/dokumentasi grup >16 level; validator Khronos eksternal opsional di CI) | `full-workspace-audit_v1.md` (#4) | 1 (`tessel-io`) | `false` | `medium` | `low` | **`hydrogen`** | **`DONE` (2026-11-26)** |
| **E6. Akselerasi BVH Raycast & GPU Buffer Pooling** (BVH untuk raycast mesh/grounding + reuse buffer GPU antar-revisi & profil `sync_scene`/`capture_rgba_bytes`) | `penilaian-studio_v1.md` (#6), `full-workspace-audit_v1.md` | 2 (`tessel-core`, `tessel-render`) | `false` | `high` | `high` | **`neon`** | **`DONE` (2026-11-27, via `I2`)** |
| **E7. Reference Image Plane 3D & PNG Silhouette/Palette Helper** (reference plane viewport 3D & ekstraksi siluet/palet PNG untuk authoring 2D→3D) | `mcp-lowpoly-practice-findings_v1.md` (#7) | 4 (`tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`) | `true` | `high` | `low` | **`neon`** | **`DONE` (2026-11-27, via `I3`)** |
| **E8. NPR / *Sumi-e* Polish & Manual UV/Sculpting** (slot *MatCap* & *Face SDF Shadow Map*, hatching ramp, 4× MSAA viewport, serta manual UV seam editor / organic sculpting brush) | `known-limitations.md` (§4 #10/#14/#16/#19, §5) | 4 (`tessel-core`, `tessel-render`, `tessel-ai`, `tessel-app`) | `true` | `high` | `high` | **`neon`** | **`DONE` (2026-11-27, via `I3`)** |

---

## 3. Kriteria Selesai Roadmap

1. **Phase A & B** menutup seluruh temuan P1/P2 audit yang belum terselesaikan (`full-workspace-audit_v1/v2`, `qwen-mcp-friction_v1`).
2. **Phase C** membawa kesiapan GUI-Only dari ~60–65% menuju paritas fitur inti terhadap MCP.
3. **Phase D** (`v5.4`–`v5.9`) dieksekusi bertahap per milestone dengan `required_model: neon`, tetap menjaga *headless* `tessel-core`, zero `unwrap()`/`expect()` di production path, dan 1:1 ekspor glTF 2.0.
4. **Phase E** (`E1`–`E8`) menuntaskan sisa temuan audit/roasted & limitasi opsional sesuai routing `plan-model-routing-v1` (`E1`/`E2`/`E5` via `hydrogen`; `E3`/`E4`/`E6`/`E7`/`E8` via `neon`).
5. Setiap fase wajib lolos Quality Gate: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace`.
