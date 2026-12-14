# Audit: Fase ARP1–ARP2 — Formal Audit Closure (`au-004`, `au-029`–`au-035`) & Studio Organizer / UI Layout Polish (`au-030`, `au-035`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md` (`ARP1`, `ARP2`)
- **Severity**: `P3` (zero open P0/P1/P2 findings; all `ARP1` audit closures and `ARP2` polish deliverables verified across **727/727** workspace tests including **35/35** `gpu_smoke`; `ARP3` and `ARP4` remain `PENDING`)
- **Class**: `ARCH` | `QUALITY` | `UX`
- **Contract Change**: `false` (strictly additive UI/ergonomics helpers, keyboard shortcuts, and formal audit calibration inside `crates/tessel-app/src/` and `.knowledges/`; zero serialized schema or `tessel-core` contract changes)

---

## 1. Scope

- **ARP1 — Formal Audit Closure (`au-004`, `au-029`, `au-030`, `au-031`, `au-032`, `au-033`, `au-034`, `au-035`)**:
  - Formal two-track audit (`rules <root>/audit.md` and `raw audit & no knl-view`) covering:
    - `au-004` (`MF3–MF6`), previously implemented and closed via `au-005`–`au-014` and `AR1–AR5`.
    - `au-029` (`SO1`), `au-030` (`SO2–SO3`), `au-031`–`au-034` (`UX1–UX4`), and `au-035` (`UL1–UL4`).
  - Identification of 3 open `ARP2` polish gaps (`PARTIAL` in `au-030` and `au-035`) and calibration of `.knowledges/audit-remaining.md` flags (`0 -> 1`).
- **ARP2 — Studio Organizer & UI Layout Polish (`crates/tessel-app/src/`)**:
  - **Drag-and-Drop Hover Highlight (`au-030`)**:
    - `crates/tessel-app/src/ui/mod.rs`: Added `set_converter_dialog_open`, `is_converter_dialog_open`, and `has_hovered_files` helpers.
    - `crates/tessel-app/src/ui/viewport.rs`: Added `draw_studio_drop_hover_overlay` in `show_viewport` when `active_tab_is_studio_workspace(ctx) && !view_locked && !is_converter_dialog_open(ctx) && has_hovered_files(ctx)` + unit test `arp2_studio_viewport_draws_drop_hover_overlay_when_files_hovered`.
    - `crates/tessel-app/src/ui/converter_dialog.rs`: Added drop-zone hover highlight (`tokens::PRIMARY` border/fill and prompt text) when `!state.is_running && has_hovered_files(ui.ctx())` + unit test `arp2_converter_dialog_highlights_drop_zone_on_hovered_files`.
  - **Outliner Group Checkbox Shift-Click Range Selection (`au-030`)**:
    - `crates/tessel-app/src/ui/inspector.rs`: Added `OutlinerRenameState::last_checked_group` and `apply_group_checkbox_toggle` for Shift-Click contiguous range selection across visible `NodeKind::Group` rows + unit test `arp2_shift_click_group_checkbox_toggles_contiguous_range`.
  - **Studio UI Layout Keyboard Shortcuts (`au-035`)**:
    - `crates/tessel-app/src/input.rs`, `crates/tessel-app/src/app.rs`, `crates/tessel-app/src/ui/top_bar.rs`, `crates/tessel-app/src/ui/shortcuts_dialog.rs`: Added `UiLayoutShortcutOutcome` and `handle_ui_layout_shortcuts` (`T` toggles Left Toolbar, `N` toggles Right Sidebar, `Ctrl/Cmd + \` toggles `Clean Viewport` vs `Default` preset), unified `ui_vis_changed` side-effect sync in `app.rs`, documented shortcuts in `top_bar.rs` View menu and `shortcuts_dialog.rs` (`Studio Layout & Panels`), + unit test `arp2_ui_layout_shortcuts_toggle_sidebars_and_clean_viewport`.

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `au-004` (`MF3–MF6`) already implemented & closed via `au-005`–`au-014` & `AR1–AR5` | `.knowledges/audit-remaining.md` (`au-005`–`au-014`, `AR1–AR5`) | `VERIFIED_IN_SCOPE` | Audit 1 inspection + **727/727** workspace tests PASS |
| Studio viewport & Converter dialog drag-and-drop hover highlight overlays | `crates/tessel-app/src/ui/{mod.rs, viewport.rs, converter_dialog.rs}` (`set_converter_dialog_open`, `is_converter_dialog_open`, `has_hovered_files`, `draw_studio_drop_hover_overlay`) | `VERIFIED_IN_SCOPE` | `arp2_studio_viewport_draws_drop_hover_overlay_when_files_hovered`, `arp2_converter_dialog_highlights_drop_zone_on_hovered_files` |
| Outliner Shift-Click contiguous range selection across visible `NodeKind::Group` rows | `crates/tessel-app/src/ui/inspector.rs` (`OutlinerRenameState::last_checked_group`, `apply_group_checkbox_toggle`) | `VERIFIED_IN_SCOPE` | `arp2_shift_click_group_checkbox_toggles_contiguous_range` |
| Layout shortcuts (`T`, `N`, `Ctrl/Cmd + \`), unified `ui_vis_changed` sync, & View menu / shortcuts dialog docs | `crates/tessel-app/src/{input.rs, app.rs}`, `crates/tessel-app/src/ui/{top_bar.rs, shortcuts_dialog.rs}` (`UiLayoutShortcutOutcome`, `handle_ui_layout_shortcuts`) | `VERIFIED_IN_SCOPE` | `arp2_ui_layout_shortcuts_toggle_sidebars_and_clean_viewport` |
| Zero `.unwrap(`/`expect(` in production across all 8 modified `crates/tessel-app/src/` files | Static audit across all 8 modified files (`ui/mod.rs`, `ui/viewport.rs`, `ui/converter_dialog.rs`, `ui/inspector.rs`, `input.rs`, `app.rs`, `ui/top_bar.rs`, `ui/shortcuts_dialog.rs`) | `VERIFIED_IN_SCOPE` | Audit 1 scan (0 violations outside `#[cfg(test)]`) |
| Workspace build, clippy, tests, headless core invariant, & source graph sync | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`, `cargo tree -p tessel-core --depth 1`, `knl-view sources sync` | `VERIFIED_IN_SCOPE` | All 5 gates PASS (**727/727** tests; `knl-view` `81681 files, 5088 symbols, 13133 edges`) |

---

## 3. Audit 1 & Audit 2 Findings

### Audit 1 (`rules <root>/audit.md`)
1. **Backlog Calibration (`au-004`, `au-029`, `au-031`–`au-034`)**: Verified `au-004` (`MF3–MF6`) is already closed via `au-005`–`au-014` and `AR1–AR5`, and verified `au-029` (`SO1`) and `au-031`–`au-034` (`UX1–UX4`) meet in-scope requirements with zero open P0/P1/P2 findings.
2. **Open `ARP2` Gaps (`PARTIAL` in `au-030` & `au-035` -> `FIXED` in `ARP2`)**:
   - Missing drag-and-drop hover highlight overlay in Studio viewport and Converter dialog (`viewport.rs`, `converter_dialog.rs`).
   - Missing Shift-Click contiguous range selection on outliner `NodeKind::Group` checkboxes (`inspector.rs`).
   - Missing direct keyboard shortcuts for `Left Toolbar` (`T`), `Right Sidebar` (`N`), and `Clean Viewport` (`Ctrl/Cmd + \`) (`input.rs`, `app.rs`, `top_bar.rs`, `shortcuts_dialog.rs`).
3. **Production Reliability Scan**: Confirmed **0** `.unwrap(` / `.expect(` calls outside `#[cfg(test)]` in all 8 modified `crates/tessel-app/src/` files.

### Audit 2 (Raw Audit without `audit.md` and without `knl-view`)
1. **New `inspector.rs` Unit Test Compilation (`FIXED`)**: Raw compilation caught 2 issues in the new `inspector.rs` test — `Command::CreateGroupNode` missing `transform` and `build_outliner_rows` requiring `build_outliner_tree_rows`.
2. **Test-Harness Alignment (`FIXED`)**: Raw test execution caught 2 test-harness issues — `RawInput::modifiers` setup in `input.rs` and 2-frame `egui::Window` layout timing in `converter_dialog.rs`. Both were fixed and re-verified with full-workspace tests passing (**727/727**).

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (exit `0`, **727/727** passed — `tessel-ai`: `134` lib + `3` `direct_ai_e2e` + `1` `mcp_http_fuzz_smoke` = `138`; `tessel-app`: `154`; `tessel-core`: `259`; `tessel-io`: `80` lib + `1` `parser_fuzz_smoke` = `81`; `tessel-render`: `60` lib + `35/35` `gpu_smoke` = `95`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- `knl-view sources sync`: **PASS** (`81681 files, 5088 symbols, 13133 edges, 270 records saved, 272 tombstoned, 2 labels written`)
- Production `.unwrap(` / `.expect(` check across all 8 modified `crates/tessel-app/src/` files: **PASS** (0 violations outside `#[cfg(test)]`)

---

## 5. Assumptions and Remaining Risks

- **Remaining `ARP3` & `ARP4` Scope (`PENDING`)**:
  - `ARP3` (`au-031` `FirstPersonEye` relative pointer lock, `au-033` Edit Mode marquee `B` / edge-loop `Alt+Click` / scroll-wheel proportional radius, `au-034` normal face drag handle `Extrude`/`Inset` & scroll-wheel `Loop Cut` cuts, `au-035` `light_gizmos` render toggle wiring in `tessel-render`) remains `PENDING` in `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md`.
  - `ARP4` (`au-034` native `Command::MoveMeshModifier` + `UndoDelta`) remains `PENDING` in `.knowledges/roadmap/post-v5-9-audit-remaining-phase2-plan.md`.
- **Workspace Test Threading**: `cargo test --workspace -- --test-threads=1` is used to avoid pre-existing concurrent software-Vulkan/wgpu `SIGSEGV` interference noted in `au-034`.
