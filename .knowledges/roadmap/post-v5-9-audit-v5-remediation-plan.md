# Roadmap Plan — Post-v5.9 Full Workspace Audit v5 Remediation

**Status:** `DONE` (`X1–X6d: DONE`) (2026-12-02) — Rencana tindak lanjut terkalibrasi dari [`roasted/full-workspace-audit_v5.md`](../roasted/full-workspace-audit_v5.md) setelah rekonsiliasi terhadap perbaikan yang sudah selesai di Phase W ([`roasted/phase-w-mcp-workspaces-audit_v1.md`](../roasted/phase-w-mcp-workspaces-audit_v1.md)), dengan evaluasi deterministik [`docs/plan-model-routing-rule.md`](../docs/plan-model-routing-rule.md). Audit penutupan `X1` & `X2` tercatat di [`roasted/phases-x1-x2-audit_v1.md`](../roasted/phases-x1-x2-audit_v1.md), `X3` tercatat di [`roasted/phase-x3-audit_v1.md`](../roasted/phase-x3-audit_v1.md), `X4` tercatat di [`roasted/phases-x4-b2-audit_v1.md`](../roasted/phases-x4-b2-audit_v1.md), `X5a` tercatat di [`roasted/phase-x5a-audit_v1.md`](../roasted/phase-x5a-audit_v1.md), dan `X5b–X6d` tercatat di [`roasted/phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md).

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

## 1. Rekonsiliasi Baseline (Pasca-Phase W)

Sebelum eksekusi, temuan di `full-workspace-audit_v5.md` yang sudah ditutup pada Phase W (`327c03b`) **dikeluarkan dari cakupan** agar tidak terjadi pekerjaan ganda:
- **Sudah selesai di Phase W:**
  - `save_prefab_atomic` (`crates/tessel-io/src/prefab.rs:179-220`) sudah memakai `canonicalize`, `symlink_metadata`, `OpenOptions::create_new(true)`, `unique_temp_suffix()`, dan `sync_all()`.
  - `write_sandbox_bytes_atomic` (`crates/tessel-io/src/lib.rs`) sudah dipakai di `pixel_export_sprite_sheet`, `mesh_bake_maps`, dan `export_vat_bundle` (`vat.rs`).
  - `is_destructive_or_file_write_tool` (`direct/mod.rs`) dan `is_disk_write_tool` (`translator/helpers.rs`) sudah mencakup `project_prefab_save`, `workspace_mkdir`, dan `workspace_move_file`.

Item tersisa dari `full-workspace-audit_v5.md` dibagi menjadi **Urgent (`X1–X3`)**, **Arsitektur/Command Bus (`X4`)**, dan **Bug Lokal & Deduplikasi Per-Crate (`X5–X6`)**.

---

## 2. Fase Eksekusi (Evaluasi `plan-model-routing-v1`)

Aturan deterministik: `IF crates_touched >= 2 OR contract_change == true OR complexity == "high" OR risk == "high" THEN neon ELSE hydrogen`.

### Track Urgent (`X1–X3`) — Wajib `neon`

| Sub-Plan | Sumber (`full-workspace-audit_v5.md`) & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **X1. MCP `node_name` Parity & Direct AI Tool Gate** | Perbaiki `project_prefab_save` (`translator/project.rs`) & `scene_set_node_tint` (`translator/scene.rs`) via `resolve_single_node_id` + `handles_node_name_natively` (`translator/mod.rs`); harden `direct/mod.rs` untuk `project_restore`, `project_prefab_load`, `project_prefab_list`, `voxel_import`, `mesh_import`, `mesh_load_texture`, `mesh_load_normal_map`, `workspace_load_to_gui`, conditional `mesh_set_npr_slot(filename)`, dan fail-closed `project_checkpoint` (termasuk di `scene_batch`) — audit: [`phases-x1-x2-audit_v1.md`](../roasted/phases-x1-x2-audit_v1.md) | 1 (`tessel-ai`) | `false` | `medium` | `high` | **`neon`** — `DONE` |
| **X2. Non-Blocking UI/Render Loop & Export** | Offload `tick_autosave` ZIP/Deflate/`sync_all` (`project_files.rs`) ke `AsyncJobSlot` (`autosave_gen` + `recovery_io_lock`), offload live MCP GPU renders, `tessel://viewport/preview` & contended `viewport_screenshot_read_chunk` ke bounded `McpRenderWorker` (`mcp_render_worker.rs` + `headless.rs`), serta offload `ExportDialog` (`ui/export_dialog.rs` + `app.rs`) melalui `write_sandbox_bytes_atomic` (`tessel-io/src/lib.rs`) — audit: [`phases-x1-x2-audit_v1.md`](../roasted/phases-x1-x2-audit_v1.md) | 1 (`tessel-app` + helper `tessel-ai`/`tessel-io`) | `false` | `high` | `high` | **`neon`** — `DONE` |
| **X3. WGSL Shadow Parity, Uniformity & Deduplication** | Sinkronkan `sample_shadow_pcf` di `assets/shaders/glass_3d.wgsl` dengan `mesh_3d.wgsl` (16-tap rotated Poisson + `shadow_softness`), perbaiki non-uniform control flow sebelum `textureSampleCompare`, perbaiki WGSL uniformity/div-by-zero (`pixel_2d.wgsl`, `grid.wgsl`, `ground_shadow.wgsl`, `mesh_3d.wgsl`, `glass_3d.wgsl`), deduplikasi `CameraUniform`/`MaterialUniform`/`ShadowMapUniform` & binding via `assets/shaders/common/*.wgsl` + `tessel-render/src/shaders.rs`, dan tambah validasi Naga 12-shader headless + de-confounded `gpu_smoke` parity test — audit: [`phase-x3-audit_v1.md`](../roasted/phase-x3-audit_v1.md) | 1 (`tessel-render` + `assets/shaders/`) | `false` | `high` | `high` | **`neon`** — `DONE` |

### Track Arsitektur / Command Bus (`X4`) — Wajib `neon`

| Sub-Plan | Sumber (`full-workspace-audit_v5.md`) & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **X4. Character Timeline via Command Bus** | Pindahkan mutasi `rig.playback_time` / `bone.pose_local` & `scene.mark_modified()` dari `crates/tessel-app/src/{input.rs, ui/timeline.rs}` ke `Command` bus di `tessel-core` dengan perilaku Undo/Redo yang jelas — audit: [`phases-x4-b2-audit_v1.md`](../roasted/phases-x4-b2-audit_v1.md) | 2 (`tessel-core`, `tessel-app`) | `true` | `medium` | `high` | **`neon`** — `DONE` |

### Track Bug Lokal Per-Crate (`X5`) — Cukup `hydrogen`

*Setiap sub-plan terisolasi di 1 crate, tanpa perubahan kontrak publik, kompleksitas rendah–menengah, dan risiko regresi rendah.*

| Sub-Plan | Sumber (`full-workspace-audit_v5.md`) & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **X5a. `tessel-core` Minor Bug Fixes** | Hapus guard `canvas.frames.len() >= 128` di `AddPixelLayer` (`pixel_cmd.rs:192-203`); sinkronkan pembersihan `selected_bone` di `ClearScene` (`scene_cmd.rs`) & `ApplyBipedRig`/`ApplyHumanoidRig` (`character_cmd.rs`) — audit: [`phase-x5a-audit_v1.md`](../roasted/phase-x5a-audit_v1.md) | 1 (`tessel-core`) | `false` | `low` | `low` | **`hydrogen`** — `DONE` |
| **X5b. `tessel-io` & `tessel-ai` Minor Bug Fixes** | Perbaiki empty GLB `buffers[0].byteLength: 0` (`gltf/writer.rs`), tambah `meta.is_file()` pada `voxel_import` (`translator/voxel.rs`) — dieksekusi terpisah per crate (`X5b-io` 1 crate `tessel-io`, `X5b-ai` 1 crate `tessel-ai`) — audit: [`phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) | 1 per sub-plan | `false` | `low` | `low` | **`hydrogen`** — `DONE` (`X5b-io`, `X5b-ai`) |
| **X5c. `tessel-app` Minor Bug & Security Hygiene** | Ganti hardcoded `default_export_dir()` di `inspector_s4.rs` dengan active export dir & alihkan ke `write_sandbox_bytes_atomic`; tangani silent drop saat file-dialog slot sibuk (`app.rs`); tambahkan `O_NOFOLLOW` / symlink guard pada pembacaan `mcp_token` (`settings.rs`) — audit: [`phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — `DONE` |

### Track Deduplikasi Internal Per-Crate (`X6`) — Cukup `hydrogen`

*Seluruh refactor internal terisolasi per 1 crate tanpa mengubah kontrak publik.*

| Sub-Plan | Sumber (`full-workspace-audit_v5.md` Step 0) & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **X6a. Deduplikasi `tessel-core`** | Ekstrak builder `LowPolyMesh` (`primitives.rs`), shared Chaikin/parallel-transport helper (`primitives.rs`), helper cleanup `RemoveNode`/`RemovePrefabSubtree` (`revert.rs`), helper validasi parent/transform, dan traversal palette terpakai (`scene_cmd.rs` vs `prefab.rs`) — audit: [`phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) | 1 (`tessel-core`) | `false` | `medium` | `low` | **`hydrogen`** — `DONE` |
| **X6b. Deduplikasi `tessel-render`** | Satukan `srgb_rgb_to_wgpu_clear_color` & `srgb_to_linear_f32`, satukan `vertex_layout` & `shadow_vertex_layout` `StudioVertex3D`, ekstrak perakitan vertex custom vs palette (`viewport.rs`), dan gunakan helper `finite_or` secara konsisten — audit: [`phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) | 1 (`tessel-render`) | `false` | `low` | `low` | **`hydrogen`** — `DONE` |
| **X6c. Deduplikasi `tessel-ai`** | Gunakan `tessel_core::is_node_effectively_visible` di `translator/scene.rs`, konsolidasikan JSON parsing helpers (`read_opt_bool`, `parse_opt_vec3`, `parse_opt_f32`) ke `translator/helpers.rs`, dan satukan pola single-or-`Command::Transaction` — audit: [`phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) | 1 (`tessel-ai`) | `false` | `low` | `low` | **`hydrogen`** — `DONE` |
| **X6d. Deduplikasi Atomic Write `tessel-io` & `tessel-app`** | Ekstrak shared atomic write helper pada `tessel-io` (`project.rs` & `lib.rs` memakai pola yang sama) dan gunakan helper `tessel-io` atau helper lokal konsisten di `tessel-app` (masing-masing 1 crate per sub-step) — audit: [`phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) | 1 per sub-step | `false` | `low` | `low` | **`hydrogen`** — `DONE` |

---

## 3. Ringkasan Routing & Quality Gate

1. **Status Keseluruhan (`X1–X6d: DONE`):** Seluruh item Audit v5 Remediation selesai & tertutup (`447/447` tests passing saat penutupan `X4` di [`roasted/phases-x4-b2-audit_v1.md`](../roasted/phases-x4-b2-audit_v1.md), `452/452` tests passing pasca-`B4` — `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, dan `cargo tree -p tessel-core --depth 1` headless invariant PASS).
2. **Eksekusi `neon` (4 sub-plan — `4 DONE`, `0 PENDING`):** `X1` (`DONE`), `X2` (`DONE`) — teraudit & tertutup di [`roasted/phases-x1-x2-audit_v1.md`](../roasted/phases-x1-x2-audit_v1.md) (`11` findings + `4` residual observations `CLOSED`), `X3` (`DONE`) — teraudit & tertutup di [`roasted/phase-x3-audit_v1.md`](../roasted/phase-x3-audit_v1.md) (`11` findings `F-01`–`F-11` `CLOSED`), dan `X4` (`DONE`) — teraudit & tertutup di [`roasted/phases-x4-b2-audit_v1.md`](../roasted/phases-x4-b2-audit_v1.md) (`CLOSED`).
3. **Eksekusi `hydrogen` (`X5a–X6d` `DONE`):** `X5a` selesai & tertutup di [`roasted/phase-x5a-audit_v1.md`](../roasted/phase-x5a-audit_v1.md) (`CLOSED`, `445/445` tests passing), melengkapi `X5b-io`, `X5b-ai`, `X5c`, `X6a`, `X6b`, `X6c`, dan `X6d` di [`roasted/phases-x5b-x5c-x6-audit_v1.md`](../roasted/phases-x5b-x5c-x6-audit_v1.md) (`3` findings fixed & `CLOSED`).
4. **Quality Gate wajib per sub-plan:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, dan `cargo tree -p tessel-core` (headless invariant) tanpa `unwrap()`/`expect()` di production path.
