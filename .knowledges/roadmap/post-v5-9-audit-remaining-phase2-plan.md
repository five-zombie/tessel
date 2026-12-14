# Post-v5.9 Audit Remaining Phase 2 — Formal Audit Closure & Residual Enhancements Plan

**Status:** `DONE` (`ARP1–ARP4: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: medium
risk: medium
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`ARP1`**: Cukup **`hydrogen`** (`crates_touched: 0`, `contract_change: false`, `complexity: medium`, `risk: low` — audit formal & pembaruan status `0 -> 1` pada `.knowledges/audit-remaining.md` untuk `au-004`, `au-029`–`au-035` beserta laporan di `.knowledges/roasted/`).
> - **`ARP2`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: low`, `risk: low` — drag-and-drop hover highlight, shift-click range checkbox grup, dan keyboard shortcut `Left Toolbar`/`Right Sidebar`/`Clean Viewport`).
> - **`ARP3`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-app`, `tessel-render`], `contract_change: false`, `complexity: medium`, `risk: medium` — relative pointer lock `FirstPersonEye`, Edit Mode marquee/lasso `B` & `Alt+Click` edge-loop, scroll-wheel proportional radius & `Loop Cut` cuts, normal face drag handle `Extrude`/`Inset`, dan wiring `light_gizmos` di `tessel-render`).
> - **`ARP4`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-app`], `contract_change: true`, `complexity: medium`, `risk: medium` — varian native `Command::MoveMeshModifier` + `UndoDelta` untuk reorder modifier satu-delta).

---

## 1. Sumber Data (`audit-remaining.md`)

Seluruh item pada rencana ini diekstrak dari [`.knowledges/audit-remaining.md`](../audit-remaining.md) yang masih memiliki flag audit `0` (`rules <root>/audit.md : 0` / `raw audit & no knl-view: 0`) atau `potensi` yang belum tertutup oleh `AR1–AR5`, `SO2–SO4`, maupun `G1–G6`:

- **Audit Flags `0` (Belum Diaudit Formal):** `au-004` (`MF3–MF6`), `au-029` (`SO1`), `au-030` (`SO2–SO3`), `au-031` (`UX1`), `au-032` (`UX2`), `au-033` (`UX3`), `au-034` (`UX4`), `au-035` (`UL1–UL4`).
- **Potensi Terbuka:** `au-030` (drag-drop hover highlight, shift-click range), `au-031` (`FirstPersonEye` relative pointer lock), `au-033` (marquee `B`, edge-loop `Alt+Click`, scroll wheel proportional radius), `au-034` (normal handle `Extrude`/`Inset`, scroll wheel `Loop Cut` cuts, `Command::MoveMeshModifier`), `au-035` (shortcut `Left Toolbar`/`Right Sidebar`/`Clean Viewport`, wiring `light_gizmos` di `tessel-render`).

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Ref Audit | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **ARP1** | Audit formal (`rules <root>/audit.md` + `raw audit & no knl-view`) untuk `MF3–MF6`, `SO1–SO3`, `UX1–UX4`, `UL1–UL4` + update `0 -> 1` | `au-004`, `au-029`–`au-035` | 0 (docs/audit) | `false` | `medium` | `low` | **`hydrogen`** | Medium | `DONE` |
| **ARP2** | Drag-and-drop hover highlight, shift-click range checkbox grup, & shortcut `Left Toolbar` / `Right Sidebar` / `Clean Viewport` | `au-030`, `au-035` | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | Low | `DONE` |
| **ARP3** | `FirstPersonEye` pointer lock, Edit Mode marquee/edge-loop/scroll-wheel, normal handle `Extrude`/`Inset`, & `light_gizmos` render toggle | `au-031`, `au-033`, `au-034`, `au-035` | 2 (`app`, `render`) | `false` | `medium` | `medium` | **`neon`** | High | `DONE` |
| **ARP4** | Varian native `Command::MoveMeshModifier` + `UndoDelta` untuk reorder modifier stack satu-delta | `au-034` | 2 (`core`, `app`) | `true` | `medium` | `medium` | **`neon`** | Medium | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase ARP1 — Formal Audit Closure (`hydrogen`, `DONE`)
1. Lakukan audit formal (`rules <root>/audit.md` dan `raw audit & no knl-view`) terhadap `au-004` (`MF3–MF6`), `au-029`–`au-030` (`SO1–SO3`), `au-031`–`au-034` (`UX1–UX4`), dan `au-035` (`UL1–UL4`).
2. Simpan laporan audit di [`.knowledges/roasted/phase-arp1-arp2-audit_v1.md`](../roasted/phase-arp1-arp2-audit_v1.md) dan ubah status `0` → `1` pada `.knowledges/audit-remaining.md`.

### Fase ARP2 — Studio Organizer & UI Layout Polish (`hydrogen`, `DONE`)
1. **`crates/tessel-app/src/ui/viewport.rs` & `converter_dialog.rs` (`au-030`)**: Tambah overlay sorotan visual (*hover highlight*) saat drag-and-drop berkas ke viewport `TesselStudio` atau dialog Converter (`set_converter_dialog_open`, `is_converter_dialog_open`, `has_hovered_files`, `draw_studio_drop_hover_overlay`).
2. **`crates/tessel-app/src/ui/inspector.rs` (`au-030`)**: Tambah dukungan *shift-click range* untuk multi-seleksi checkbox grup di outliner sidebar kanan (`OutlinerRenameState::last_checked_group`, `apply_group_checkbox_toggle`).
3. **`crates/tessel-app/src/input.rs`, `app.rs`, `ui/top_bar.rs` & `ui/shortcuts_dialog.rs` (`au-035`)**: Tambah keyboard shortcut langsung untuk toggle `Left Toolbar` (`T`), `Right Sidebar` (`N`), dan preset `Clean Viewport` (`Ctrl/Cmd + \`) — diaudit di [`.knowledges/roasted/phase-arp1-arp2-audit_v1.md`](../roasted/phase-arp1-arp2-audit_v1.md).

### Fase ARP3 — Viewport Ergonomics, Edit Mode & Light Gizmos Wiring (`neon`, `DONE`)
1. **`crates/tessel-app/src/{app.rs, ui/view_renderer_bar.rs, ui/viewport.rs}` (`au-031`, commit `d76893d`)**: Tambah opsi *relative mouse pointer lock* saat `FirstPersonEye` aktif di `View Renderer` (`should_engage_first_person_pointer_lock`, `should_forward_window_event_to_egui`, `sync_cursor_lock`, `DeviceEvent::MouseMotion` -> `apply_first_person_relative_mouse_look`, tombol `"Mouse Lock (L)"`, two-stage `Esc`, dan reticle HUD `draw_first_person_pointer_lock_overlay`).
2. **`crates/tessel-app/src/ui/viewport.rs` (`au-033`, commit `d76893d`)**: Tambah seleksi marquee box/lasso (`B`, `EditMarqueeMode::{Box, Lasso}`, `apply_edit_mode_marquee_selection`, `Shift` add / `Ctrl/Cmd` subtract), *edge-loop* / *face-loop* (`Alt+Click`, `compute_mesh_edge_loop`, `compute_mesh_face_loop`) di Edit Mode, serta penyesuaian radius *proportional falloff* via scroll wheel saat drag sub-elemen aktif (`adjust_proportional_radius_from_scroll`).
3. **`crates/tessel-app/src/ui/viewport.rs` & `crates/tessel-render/src/{overlay_pass.rs, viewport.rs, lib.rs}` (`au-034`, commit `d76893d`)**: Tambah handle gizmo drag visual 3D+2D langsung pada normal face saat `Extrude`/`Inset` aktif (`PolyFaceHandleOverlay`, `push_poly_face_normal_handle`, `compute_active_poly_face_handle`, click-to-reanchor face, & kompensasi world-scale), serta penyesuaian jumlah `Cuts` via scroll wheel saat hover/drag `Loop Cut` (`step_loop_cut_scroll_accum` dengan raw scroll + trackpad accumulator & supresi zoom kamera).
4. **`crates/tessel-app/src/{app.rs, ui/viewport.rs}` & `crates/tessel-render/src/{overlay_pass.rs, viewport.rs}` (`au-035`, commit `d76893d`)**: Hubungkan toggle `light_gizmos` di `UiVisibilitySettings` ke pass wireframe light gizmo di `tessel-render` (`set_show_light_gizmos`, `append_scene_light_gizmos`), badge 2D, target gizmo, serta raycast picking 3D (`pick_scene_node`) — diaudit 2 jalur di [`.knowledges/roasted/phase-arp3-audit_v1.md`](../roasted/phase-arp3-audit_v1.md) (**734/734** tests PASS).

### Fase ARP4 — Native `Command::MoveMeshModifier` (`neon`, `DONE`)
1. **`crates/tessel-core/src/command/{bus/{mod.rs, mesh_cmd.rs, revert.rs, tests.rs}, diff.rs}` (`au-034`, commit `99c294f`)**: Tambah varian native `Command::MoveMeshModifier { node_id, from_index, to_index }` dan `UndoDelta::MoveMeshModifier { node_id, from_index, to_index }` untuk reorder modifier stack satu-delta atomik (tanpa `Command::Transaction` & nol kloning `LowPolyMesh` di undo delta), guard zero-clone no-op `from_index == to_index` pada `bump_mesh_versions_for_delta` / `bump_generation_counters_for_delta`, serta hashing urutan modifier pada `compute_mesh_material_sig` agar `scene_diff` mendeteksi perubahan urutan modifier.
2. **`crates/tessel-app/src/ui/{inspector_s4.rs, inspector.rs}` (`au-034`, commit `99c294f`)**: Alihkan tombol reorder `↑`/`↓` modifier stack ke `Command::MoveMeshModifier` dengan `pending_mod_cmd` satu-per-frame — diaudit 2 jalur di [`.knowledges/roasted/phase-arp4-audit_v1.md`](../roasted/phase-arp4-audit_v1.md) (**735/735** tests PASS).

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
