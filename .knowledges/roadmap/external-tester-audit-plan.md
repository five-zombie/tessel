# External Tester Audit Roadmap & Plan (Post-v5.9)

**Status:** `DONE` (`T1–T4: DONE`, verified & closed via `.knowledges/roasted/phases-t4-a2-a3-b1-b2-audit_v1.md` & commit `5108ba6`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Routing per Fase**:
> - **Fase `T1`, `T2`, `T3`**: Cukup **`hydrogen`** (`crates_touched: 0`, `contract_change: false`, `complexity: low`/`medium`, `risk: low` — berfokus pada penyiapan *tester kit*, eksekusi uji *black-box* GUI/MCP/glTF eksternal, dan pencatatan temuan audit).
> - **Fase `T4` (Remediation & Closure)**: Wajib **`neon`** (`crates_touched: 5`, `contract_change: true`, `complexity: high`, `risk: high` — perbaikan bug lintas crate, penyesuaian kontrak Command/MCP/glTF bila ditemukan gap, dan *regression gate*).

---

## 1. Tujuan & Referensi Fondasi

Menyiapkan, mengeksekusi, dan menutup audit oleh **penguji eksternal (External Tester Audit)** terhadap **Tessel** pada baseline **v5.9** (216 MCP tools, 4 resources, 6 prompt skills) sebelum distribusi beta/publik, dengan acuan:
- [`docs/release-engineering.md`](../docs/release-engineering.md) — Matriks OS/GPU (`wgpu`), fallback adapter, dan *Pre-Release QA Checklist*.
- [`docs/testing-strategy.md`](../docs/testing-strategy.md) — Standar invariant, validasi glTF 2.0, keamanan MCP, dan target performa.
- [`docs/known-limitations.md`](../docs/known-limitations.md) — Batas lingkup *out of scope* (fisika runtime, partikel VFX runtime, batas 16-hop hierarki grup) agar tester tidak melaporkan *by-design limitations* sebagai bug.
- [`roadmap/post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md`](./post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md) — Konteks paritas GUI↔MCP (`S1–S5: DONE`).

**Target akhir**: Mendapatkan verifikasi independen pada mesin bersih (*clean machine*), mendokumentasikan seluruh temuan audit secara terstruktur, dan menuntaskan seluruh temuan `P0`/`P1` dengan *regression test* sebelum rilis.

---

## 2. Matriks Roadmap, Model & Effort

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **T1** | External Tester Kit, Clean-Machine Packaging & Test Matrix | 0 (Docs/Kit) | `false` | **`hydrogen`** | **`low`** | `DONE` |
| **T2** | Cross-Mode Studio UX, Cold-Start, HiDPI & Crash Recovery Audit (GUI) | 0 (Audit) | `false` | **`hydrogen`** | **`medium`** | `DONE` |
| **T3** | External MCP Client, Headless CLI & Cross-Engine `.glb` Interop Audit | 0 (Audit) | `false` | **`hydrogen`** | **`medium`** | `DONE` |
| **T4** | Triage, Remediation Lintas Crate & Regression Gate Closure | 5 (`core`, `render`, `io`, `ai`, `app`) | `true` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase T1 — External Tester Kit, Clean-Machine Packaging & Test Matrix (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: low`
- **Deliverables**:
  1. **Tester Playbook & Scope Guard**: Checklist skenario uji terstruktur untuk tester eksternal (mencakup daftar *Known Limitations / Out of Scope* dari `docs/known-limitations.md` serta status paritas GUI↔MCP `S1–S5` yang sudah *done*).
  2. **Clean-Machine Artefak & Golden Samples**: Paket uji per OS (`AppImage`/`.deb`, `.msi`/`.zip`, `.dmg`), contoh proyek `.tessel` (Pixel 4K, Voxel, Low-Poly, Character Rig), dan sampel `.tesselrig.json`.
  3. **Template Laporan & Log Collection**: Format pelaporan standar (`Severity: P0|P1|P2|P3`, `Class: BUG|PERF|VULN|DEBT|CEILING|PROCESS`) beserta panduan menyertakan log lokal `tracing-appender` dan info GPU/OS.

### Fase T2 — Cross-Mode Studio UX, Cold-Start, HiDPI & Crash Recovery Audit (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: medium`
- **Deliverables**:
  1. **Startup, GPU & Display Matrix**: Verifikasi *cold-start* `< 1 detik`, RAM idle `< 150 MB`, behavior GPU hardware vs software fallback (`lavapipe`/WARP + banner non-blocking), serta ketajaman UI di HiDPI `100%`/`200%` dan *resizable right sidebar*.
  2. **End-to-End 4 Mode Authoring**:
     - **Pixel 4K**: Zoom-out `0.01..=64.0`, *auto-fit* (`F`), resize kanvas `W`/`H`, dan save/load RLE `schema_version = 2`.
     - **Voxel & Low-Poly**: Mode Switch Dialog, tool **Select** vs **Place**, **Floating Circular Rotate Gizmo**, serta *Large-Scene Pan/Focus `F`* dan modal shortcut (`?`).
     - **Character Rig & Animation**: *Rig Target Connector*, Outliner Group Hierarchy (hingga batas 16 hop), Custom Rig Builder, serta *Timeline scrubbing* & *Turntable GIF*.
  3. **Atomic Save & Crash Recovery**: Uji paksa `kill -9` setelah perubahan scene → buka ulang → verifikasi pemulihan sesi dan integritas file `.tessel`.

### Fase T3 — External MCP Client, Headless CLI & Cross-Engine `.glb` Interop Audit (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: medium`
- **Deliverables**:
  1. **External MCP Client Verification**: Uji koneksi dari klien eksternal (Claude Desktop / MCP Inspector / klien HTTP MCP) ke `stdio` dan live HTTP `/mcp` (`Origin` validation, bearer auth, `tools/list` 216 tools, 4 resources, 6 prompt skills, plus `tessel batch` headless CLI).
  2. **Cross-Engine glTF 2.0 / `.glb` Interop**: Ekspor aset PBR, HDR (`KHR_materials_emissive_strength`, `KHR_materials_transmission`, `KHR_materials_ior`), NPR *Sumi-e* (`COLOR_0`, `KHR_materials_unlit`), `CUBICSPLINE`, `STEP` visibility, dan `.tesselrig.json`; validasi ulang di **Godot 4**, **Blender**, dan **Three.js** / glTF Validator.
  3. **Security & Boundary Probe**: Uji penolakan path traversal (`EXPORT_PATH_DENIED`), koordinat voxel di luar `±256` (`OUT_OF_BOUNDS`), batch `> 50_000` (`BATCH_LIMIT_EXCEEDED`), dan batas decode Pixel 4K (`256M` piksel).

### Fase T4 — Triage, Remediation Lintas Crate & Regression Gate Closure (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: high`
- **Prasyarat Routing**: Dijalankan menggunakan **`neon`** untuk perbaikan lintas crate (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-ai`, `tessel-app`) dan penyesuaian kontrak.
- **Deliverables**:
  1. **Triage & Prioritas**: Seluruh temuan P0–P3 di-triage dan didokumentasikan di `.knowledges/roasted/phases-t4-a2-a3-b1-b2-audit_v1.md`.
  2. **Fix & Regression Tests**: Commit `5108ba6` — dukungan open/save bundel direktori modular `.tessel`/`.tesselstudio` & shared `HistoryStack` pada `tessel batch` (`crates/tessel-ai/src/batch.rs`), pembaruan help CLI (`crates/tessel-app/src/main.rs`), perluasan `tester-kit/scripts/verify_t3.py` (`11/11` checks), dan pembaruan `tester-kit/PLAYBOOK.md`; `560/560` tests lulus, `11/11` `verify_t3.py` lulus, `cargo fmt` & `cargo clippy` 0 warnings.
  3. **Document Sync**: Selesai dan disinkronkan (`knl-view sources sync`: `74951 files, 3398 symbols, 8680 edges`).

---

## 4. Verification Gates (Lulus & Diverifikasi — Commit `5108ba6`)

1. `cargo fmt --check` — PASS
2. `cargo clippy --workspace --all-targets -- -D warnings` — PASS (0 warnings)
3. `cargo test --workspace` — **560 passed / 0 failed / 0 ignored** (`tessel-core`: 168, `tessel-app`: 134, `tessel-ai`: 120, `tessel-io`: 72, `tessel-render`: 66 including 26/26 `gpu_smoke`)
4. `cargo tree -p tessel-core --depth 1` — strictly headless (`glam`, `serde`, `thiserror`)
5. `verify_t3.py` — **11/11 PASS** (216 tools, `VIEW_RENDERER_READ_ONLY`, `tessel_change` dry_run, `.tesselstudio` modular roundtrip)
6. `knl-view sources sync` — Verified clean graph state (`74951 files, 3398 symbols, 8680 edges`)
