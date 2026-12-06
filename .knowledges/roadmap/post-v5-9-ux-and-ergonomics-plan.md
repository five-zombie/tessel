# Roadmap Plan — Post-v5.9 Studio UX, Gizmo Controls & MCP Ergonomics

**Status:** `DONE` (2026-11-27) — Seluruh Phase N–P (`N1`, `N2`, `N3`, `O1`, `O2`, `P1`) telah selesai diimplementasikan, diverifikasi, dan diaudit.

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

---

## 1. Konteks Baseline & Sumber Masukan

- **Baseline saat ini:** `v5.9` (`v1.0`–`v5.9`, Post-v5.3 Phase A–C, Post-v5.4 Phase F–I, dan Post-v5.9 Phase J–M semuanya berstatus **DONE**, `164` MCP tools).
- **Sumber terbuka yang dihimpun ke roadmap ini:**
  1. [`roasted/viewport-gadget-drag-pov_v1.md`](../roasted/viewport-gadget-drag-pov_v1.md) — `P2 BUG` (`OPEN`): drag gizmo **Camera** & **Sun** tidak mengikuti arah kursor berdasarkan POV *screen view* `camera_3d`.
  2. [`roasted/mode-switch-canvas-dialog_v1.md`](../roasted/mode-switch-canvas-dialog_v1.md) — `P2 BUG` (`OPEN`): perpindahan antar mode **Pixel / Voxel / Low-Poly** tidak menampilkan dialog konfirmasi pembuatan canvas baru (`<x_name>`) berbahasa Inggris saat scene sudah berisi objek/fill.
  3. [`roasted/object-select-place-rotate-gizmo_v1.md`](../roasted/object-select-place-rotate-gizmo_v1.md) — `P2 DEBT` (`OPEN`): belum ada pemisahan tool **Select/Transform** vs **Placing Object** dan belum ada **Rotate Gizmo** di viewport 3D.
  4. [`futures/new-project-template-and-save-menu-plan.md`](../futures/new-project-template-and-save-menu-plan.md) — `PLANNED`: pilihan jenis project (**Pixel**, **Voxel**, **Low-Poly**) pada modal **New Project**, serta menu dropdown **Save** / **Save As...** di Top Bar.
  5. [`roasted/qwen-mcp-friction_v1.md`](../roasted/qwen-mcp-friction_v1.md) — `P2 DEBT` (sisa item yang belum tertutup `H4`): reproduksi uji pin & normalisasi/dokumentasi eksplisit jangkar primitif (`bottom-anchored` vs `center`) + tanda arah rotasi bone + resep niat di panduan MCP.
- **Tetap Di Luar Cakupan (*By Design* / Pending Premium per [`docs/known-limitations.md`](../docs/known-limitations.md) §3):**
  - Runtime particle/trail VFX dan runtime physics/ragdoll.
  - Produk premium terpisah: [`multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md) & [`remote-web-adapter-premium-plan.md`](../futures/remote-web-adapter-premium-plan.md) (`PENDING`).

---

## 2. Fase Eksekusi (Evaluasi `plan-model-routing-v1`)

Aturan deterministik: `IF crates_touched >= 2 OR contract_change == true OR complexity == "high" OR risk == "high" THEN neon ELSE hydrogen`.

### Phase N — Project Lifecycle & Viewport POV Controls

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **N1. New Project Selector & Save / Save As Menu** | Modal **New Project** dengan pilihan template awal (**Pixel** / **Voxel** / **Low-Poly**) + dropdown menu **Save** / **Save As...** (`Ctrl+S` / `Ctrl+Shift+S`) di `top_bar.rs` & `app.rs` | 1 (`tessel-app`) | `false` | `low` | `low` | **`hydrogen`** — **`DONE` (2026-11-27)** |
| **N2. Screen-View POV Drag untuk Camera & Sun Gizmo** | Proyeksikan delta kursor (`dx`, `dy`) ke basis `right` & `up` `camera_3d` saat men-drag `SceneGadgetDrag::Sun` dan `SceneGadgetDrag::Camera` (`orbit` & `Shift` pan) di `viewport.rs` + unit test proyeksi multi-sudut | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-27)** |
| **N3. Dialog Konfirmasi Mode Switch (Pixel / Voxel / Low-Poly)** | Tambah `SceneState::has_authored_content()` di `tessel-core` dan arahkan seluruh entrypoint mode switch (`top_bar.rs`, `input.rs`, `command_palette.rs`) ke modal dialog berbahasa Inggris (*Create new `<Mode>` canvas `<x_name>`?*) via `Command` bus | 2 (`tessel-core`, `tessel-app`) | `false` | `medium` | `low` | **`neon`** — **`DONE` (2026-11-27)** |

### Phase O — Object Selection, Interactive Placing & Rotate Gizmo

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **O1. Pemisahan Tool Select/Transform vs Placing Object** | Pisahkan tool `Select` (memilih & mentransformasi objek tanpa memicu edit/sculpt/voxel-place) dari mode `Place` (ghost preview + raycast grid/surface untuk menempatkan objek baru) di `toolbar.rs` & `viewport.rs` | 2 (`tessel-render`, `tessel-app`) | `false` | `high` | `low` | **`neon`** — **`DONE` (2026-11-27)** |
| **O2. Viewport 3D Rotate Gizmo (Ring X/Y/Z)** | Tambah `push_rotate_gizmo` (`overlay_pass.rs`), `pick_rotate_gizmo` (`camera.rs`), switcher `Move` / `Rotate` di toolbar/HUD, serta drag rotasi quaternion via `Command::SetNodeTransform` (`viewport.rs`) | 2 (`tessel-render`, `tessel-app`) | `false` | `high` | `low` | **`neon`** — **`DONE` (2026-11-27)** |

### Phase P — Sisa Ergonomi & Uji Pin MCP (`qwen-mcp-friction_v1.md`)

| Sub-Plan | Sumber & Cakupan | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **P1. Uji Pin & Normalisasi Jangkar Primitif / Sign Rotasi MCP** | Konfirmasi perilaku *bottom-anchored* primitif, *sign* rotasi bone, dan perilaku mode *export PNG* lewat uji pin deterministik; dokumentasikan di schema `tools/` dan/atau tambah parameter/opsi eksplisit serta resep tugas di `MCP_SERVER_INSTRUCTIONS` | 2 (`tessel-core`, `tessel-ai`) | `true` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-27)** |

---

## 3. Ringkasan Routing & Urutan Eksekusi

1. **Eksekusi `hydrogen` (2 sub-plan):**
   - `N1` (New Project Mode Selector + Save / Save As Menu)
   - `N2` (Screen-View POV Drag untuk Camera & Sun Gizmo)
2. **Eksekusi `neon` (4 sub-plan):**
   - `N3` (Dialog Konfirmasi Mode Switch lintas `tessel-core` & `tessel-app`)
   - `O1` (Pemisahan Tool Select vs Placing Object + Ghost Raycast)
   - `O2` (Viewport 3D Rotate Gizmo Ring X/Y/Z)
   - `P1` (Uji Pin & Normalisasi Kontrak MCP dari `qwen-mcp-friction_v1.md`)
3. **Quality Gate per sub-plan:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace` wajib lulus tanpa `unwrap()`/`expect()` di production path.
