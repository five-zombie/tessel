# Roadmap Plan — Post-v5.4 Audit Hardening, Stabilization & Remaining Futures

**Status:** `DONE` (2026-11-27) — **Phase F (`F1`–`F4`), Phase G (`G1`–`G3`), Phase H (`H1`–`H4`), & Phase I (`I1`–`I3`) DONE**. Rencana terpadu pasca-`v5.4` hasil sintesis seluruh audit (`raw-workspace-audit_v1.md`, `full-workspace-audit_v3.md`, `mcp-animation-rigging-audit_v1.md`), limitasi (`docs/known-limitations.md`), dan sisa item `PROPOSED` dari [`post-v5-3-roadmap-plan.md`](./post-v5-3-roadmap-plan.md) (`E3`, `E4`, `E6`–`E8`, `v5.5`–`v5.9`).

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

## 1. Ringkasan Sumber & Cakupan

- **Baseline saat ini:** `v5.4` (`v1.0`–`v5.4`, Phase A–C, & `E1`/`E2`/`E5` **DONE**; 146 MCP tools; `cargo fmt`, `clippy -D warnings`, dan `cargo test --workspace` lulus).
- **Sumber masukan rencana ini:**
  1. [`roasted/raw-workspace-audit_v1.md`](../roasted/raw-workspace-audit_v1.md) (terkalibrasi — 13 High, 15 Medium, 5 Low).
  2. [`roasted/full-workspace-audit_v3.md`](../roasted/full-workspace-audit_v3.md) (SRP/ukuran file, startup `let _ =`, observabilitas, `cargo audit`).
  3. [`roasted/mcp-animation-rigging-audit_v1.md`](../roasted/mcp-animation-rigging-audit_v1.md) (4 temuan friksi MCP animasi & rigging).
  4. [`roadmap/post-v5-3-roadmap-plan.md`](./post-v5-3-roadmap-plan.md) (sisa `E3`, `E4`, `E6`–`E8` & `v5.5`–`v5.9`).
  5. [`docs/known-limitations.md`](../docs/known-limitations.md) (§4 item opsional #10/#14/#16/#19 & §5).
- **Di luar cakupan:** [`multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md) dan [`remote-web-adapter-premium-plan.md`](../futures/remote-web-adapter-premium-plan.md).

---

## 2. Fase Eksekusi (Evaluasi `plan-model-routing-v1`)

Aturan deterministik: `IF crates_touched >= 2 OR contract_change == true OR complexity == "high" OR risk == "high" THEN neon ELSE hydrogen`.

### Phase F — Stabilitas GUI, Render Loop & Data-Safety (`tessel-app`)

| Sub-Plan | Cakupan Temuan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **F1. Idle Redraw & Surface Recovery** | Hapus `request_redraw()` tanpa syarat (`app.rs:1537`), tambah callback device-lost/fatal `SurfaceError` recovery, samakan `pixels_per_point` (`app.rs:1394,1402`) | 1 (`tessel-app`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-26)** |
| **F2. Data-Safety, Playback & Drag State** | Hapus `mark_modified()` saat `rig.playing` (`timeline.rs:61`), perbaiki `RecoverSession` `last_saved_revision` (`project_files.rs:77`), reset kamera/drag saat Open/Recover, restore nilai awal saat cancel drag gizmo/sun (`viewport.rs:88-109`), tangani `let _ =` command startup (`app.rs:561-575`) | 1 (`tessel-app`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-26)** |
| **F3. Ortho Picking, Undo Debounce & UI Errors** | Pakai `camera.view_proj(aspect)` di proyeksi UI & ortho voxel click (`viewport.rs:889-1158`), debounce undo slider/DragValue, salurkan error `Command`/`HistoryStack` UI ke `last_error`, pisahkan UI state vs Studio Lighting `Command`, ubah `tessel.desktop` ke `Exec=tessel` | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-26)** |
| **F4. Non-Blocking Dialog/Capture & Clipboard** | Pindahkan `rfd::FileDialog`/GIF/PNG capture agar tidak memblokir main thread & Live MCP, perbaiki fallback `wl-copy` & spawn non-blocking (`mcp_dialog.rs:75-131`), sinkronkan profile Direct AI (`inspector.rs:1259-1269`) | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-26)** |

### Phase G — Invarian Core, Kebenaran Format & Batas Memori (`tessel-core`, `tessel-io`)

| Sub-Plan | Cakupan Temuan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **G1. Perbaikan Ekspor glTF 2.0 / OBJ / STL** | Perbaiki `scale` `CUBICSPLINE` + `Step` mismatch & tangent (`gltf.rs:874-888`), cegah `primitives: []` (`gltf.rs:603`), perbaiki `parent_switch_tracks` di OBJ/STL (`gltf.rs:261-346`) & `has_group_ancestor` pada group tersembunyi (`gltf.rs:153-170`) | 1 (`tessel-io`) | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-26)** |
| **G2. Hardening Panic, `NaN` & Referensi Core** | Bounds check di `extrude_face`/`inset_face`/`decimate_mesh`/`sample_vat_position`, validasi `is_finite()` di `ops.rs`/`vat.rs`/`bus.rs`, bersihkan referensi `DeleteNode` (`bus.rs:760-776`), cegah leak `AddPixelLayer` ID (`bus.rs:900-906`), cegah Voxel DDA/bounds overflow & singular `Mat4::inverse()`, dokumentasikan limitasi `greedy_mesh_volume` `> 513` | 1 (`tessel-core`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-26)** |
| **G3. Batas Input Untrusted & Alokasi Memori** | Validasi `PixelCanvas`/`PixelLayer` `<= 512` & `checked_mul` pasca-deserialisasi (`sprite.rs`, `pixel/ops.rs`), batas vertex/face/accessor GLB/OBJ (`mesh_io.rs`), bounds check XYZI `.vox` (`vox.rs`), perbaiki varian error overflow `project.rs:100` | 2 (`tessel-core`, `tessel-io`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-26)** |

### Phase H — Keamanan MCP/AI, Validasi Ketat & Ergonomi (`tessel-ai`, `tessel-app`)

| Sub-Plan | Cakupan Temuan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **H1. Hardening Server HTTP MCP & Token** | Validasi `Origin` berbasis authority penuh + auth `/health`, dukung `Host: [::1]`, tolak duplikat `Content-Length`/`Transfer-Encoding`/header >8 KiB terpecah, pool/non-blocking accept loop, CSPRNG token di non-Unix, tolak token kosong, permission `0o600` file token (`http.rs`, `settings.rs`) | 2 (`tessel-ai`, `tessel-app`) | `false` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |
| **H2. Validasi Ketat Argumen AI & MCP** | Ganti `as i32`/`as u32` dengan `try_from` (`translator.rs:1164,2081`), cek `is_finite()`, tolak tipe argumen salah alih-alih silent `unwrap_or` (`translator.rs`, `headless.rs`, `mcp/mod.rs`), terapkan batas schema pada `fps`/`samples`/`max_frames`/`duration_secs`/array vertex, map invalid `project_export` ke `INVALID_ARGUMENTS` | 1 (`tessel-ai`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-27)** |
| **H3. Keamanan Direct AI, Parity Provider & True Cancel** *(menggabungkan E3 & E4)* | Kebijakan redirect/SSRF & allowlist/peringatan `http://` non-loopback `base_url`, log error keyring (`settings.rs:198`), implementasi `tools`/`tool_calls` Gemini & Anthropic (`direct/mod.rs`), deliminasi prompt injection & gerbang konfirmasi tool destruktif/tulis file, shared Tokio runtime & true cancel (`inspector.rs:1320`), rollback catatan side-effect disk `scene_batch` | 2 (`tessel-ai`, `tessel-app`) | `false` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |
| **H4. Ergonomi MCP Animasi & Rigging** | Perjelas `local` vs `world` pada `character_add_bone.position` & `delta` pada `scene_set_node_keyframe.translation`, tambah `scene_create_clip` / samakan inisialisasi clip, dokumentasikan limitasi headless `camera_set_pose` & format output `viewport_screenshot`, perbaiki `contact_chains` `minimum: 0` & `character_apply_biped_rig` `append: true` | 1 (`tessel-ai`) | `true` | `low` | `low` | **`neon`** — **`DONE` (2026-11-27)** |

### Phase I — Arsitektur SRP, Performa GPU & Sisa Roadmap (`E6`–`E8`, `v5.5`–`v5.9`)

| Sub-Plan | Cakupan Temuan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **I1. Refactor SRP & Kebersihan Kode** | Pecah `translator.rs` (11.8k baris) per domain + ekstrak helper `mirror_x/y/z`, pecah `command/bus.rs` (3.9k baris), ganti 9 `#[allow(clippy::too_many_arguments)]` dengan parameter struct | 3 (`tessel-core`, `tessel-ai`, `tessel-app`) | `false` | `medium` | `low` | **`neon`** — **`DONE` (2026-11-27)** |
| **I2. GPU Buffer Pooling, BVH & Render Polish** *(menggabungkan E6)* | Reuse buffer GPU antar-revisi & hover (`viewport.rs`, `overlay_pass.rs`), akselerasi BVH raycast, tangani error dimensi `PixelPass::upload_canvas`, perbaiki seam `outline_hull.wgsl` | 2 (`tessel-core`, `tessel-render`) | `false` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |
| **I3. Sisa Fitur Roadmap (`E7`–`E8`, `v5.5`–`v5.9`)** | Eksekusi bertahap `E7` (Reference Image Plane), `E8` (NPR Polish/4× MSAA), serta Futures `v5.5`–`v5.9` (`PROPOSED` di `post-v5-3-roadmap-plan.md`) | 4 (`tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`) | `true` | `high` | `high` | **`neon`** — **`DONE` (2026-11-27)** |

---

## 3. Urutan Eksekusi & Quality Gate

1. **Prioritas langsung:** `F1` → `F2` → `G1` → `G2` → `G3` → `H1` → `H2` → `H3`.
2. **Eksekusi `hydrogen`:** `F3` dan `F4` dapat dijalankan oleh model `hydrogen`.
3. **Eksekusi `neon`:** Seluruh sub-plan lain (`F1`, `F2`, `G1`–`G3`, `H1`–`H4`, `I1`–`I3`) wajib dieskalasi ke `neon` sesuai `plan-model-routing-v1`.
4. **Quality Gate per sub-plan:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace` wajib lulus.
