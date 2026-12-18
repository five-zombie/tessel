# Post-v5.9 Pixel Mode GUI, MCP & Direct AI Parity Plan

**Status:** `DONE` (`PX1–PX3: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: low
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`PX1`**: Wajib **`neon`** (`crates_touched: 1` [`tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — perbaikan bug `P1` schema mismatch `pixel` di `tools/grouped.rs` vs `translator/pixel.rs`, filter `direct_ai_tool_definitions()` per `active_mode`, penyesuaian system prompt 2D Pixel, penambahan Pixel MCP skill, & pengayaan `pixel_inspect` / `scene_summary_json`).
> - **`PX2`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-app`], `contract_change: true`, `complexity: medium`, `risk: low` — pembersihan kontrol 3D yang bocor di standalone `AppMode::Pixel`, ekspos slider `Layer Opacity` (`SetPixelLayerOpacity`), command & UI `Delete`/`Rename`/`Reorder`/`MergeDown` layer, serta kontrol `Play/Pause`, `Delete`/`Duplicate`/`Reorder` frame di Pixel Timeline).
> - **`PX3`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-ai`, `tessel-app`], `contract_change: true`, `complexity: high`, `risk: low` — `Circle/Ellipse` tool, `Selection/Marquee` tool, opsi `Filled` untuk `Rect`, `Global` Paint Bucket, `Brush Size`, live drag preview `Line`/`Rect`, shortcut `Line`/`Rect`, serta paritas tool MCP/Direct AI untuk manajemen layer, frame, & shape 2D).

---

## 1. Sumber Audit (Roasted) & Referensi

Plan ini diangkat langsung dari:
1. [pixel-mode-gui-mcp-ai-gap-audit_v1.md](../roasted/pixel-mode-gui-mcp-ai-gap-audit_v1.md) (`P1`, `2026-12-14`)
2. [features/editor-modes/prd.md](../features/editor-modes/prd.md) (`§2.1` Pixel Mode)

---

## 2. Matriks Fase & Routing Model

| Urgensi | Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **High (P1)** | **PX1** | **MCP Schema Fix, Direct AI Mode Filter & Pixel Skill**: `tools/grouped.rs` vs `translator/pixel.rs`, `direct/mod.rs`, `mcp/mod.rs`, `pixel_inspect`, `scene_summary_json` | 1 (`ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **High (P1)** | **PX2** | **Pixel GUI Purity, Layer Management & Timeline Controls**: isolasi 3D UI di `AppMode::Pixel`, `Layer Opacity` slider, `Delete`/`Rename`/`Reorder`/`MergeDown` layer, & `Play/Pause`/frame ops di `timeline.rs` | 2 (`core`, `app`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **Medium (P1)** | **PX3** | **2D Drawing Tools, Shortcuts & MCP Parity**: `Circle/Ellipse`, `Selection/Marquee`, `Rect` Filled, `Global` Fill, `Brush Size`, live drag preview `Line`/`Rect`, shortcuts, & MCP tools | 3 (`core`, `ai`, `app`) | `true` | `high` | `low` | **`neon`** | High | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase PX1 — MCP Schema Fix, Direct AI Mode Filter & Pixel Skill (`neon`) — `DONE`
1. **`crates/tessel-ai/src/tools/grouped.rs` & `translator/pixel.rs`**:
   - Selaraskan schema grouped tool `pixel` dengan kontrak `translator/pixel.rs`: ganti parameter `x0`/`y0`/`x1`/`y1` menjadi `start: [x, y]`, `end: [x, y]` (`draw_line`) dan `min: [x, y]`, `max: [x, y]` (`draw_rect`), ganti `layer_index`/`frame_index` menjadi `layer_id` dan `frame`, serta lengkapi parameter `set_onion_skin` (`enabled`, `prev_color`, `next_color`, `prev_frames`, `next_frames`) dan `export_sprite_sheet` (`padding_px`, `columns`).
2. **`crates/tessel-ai/src/direct/mod.rs`**:
   - Filter `direct_ai_tool_definitions()` berdasarkan `scene.active_mode` agar tidak mengirim tool 3D (`voxel`, `mesh_create`, `mesh_edit`, `mesh_material`, `character`, dll.) saat berada di `AppMode::Pixel`.
   - Sesuaikan `build_system_prompt()` agar menyertakan instruksi khusus 2D Pixel saat `AppMode::Pixel` aktif.
3. **`crates/tessel-ai/src/mcp/mod.rs`, `translator/pixel.rs` & `translator/mod.rs`**:
   - Tambahkan minimal 1 Pixel MCP skill pada `prompts/list` untuk alur *Pixel Art / Sprite Animation*.
   - Perluas `pixel_inspect` dengan opsi membaca isi piksel (crop region / sparse pixel list) selain `painted_pixels`.
   - Perkaya `scene_summary_json` untuk `NodeKind::PixelCanvas` agar menyertakan `width`, `height`, dan `active_frame`.

### Fase PX2 — Pixel GUI Purity, Layer Management & Timeline Controls (`neon`) — `DONE`
1. **`crates/tessel-app/src/ui/inspector.rs` (Isolasi Standalone `AppMode::Pixel`)**:
   - Sembunyikan dropdown `Parent`, slider 3D `Pos/Rot/Scale X/Y/Z`, dan `Metadata & Collision` (`show_transform_section`) pada standalone `AppMode::Pixel` (tetap tampil jika `PixelCanvas` berada di *Studio Workspace* 3D).
   - Sembunyikan section `Palette Material` 3D PBR/Shader (`Roughness`, `Metallic`, `Emissive`, `Transmission`, `IOR`, `Wrap / SSS`, `Fresnel Fade`, `Dissolve`) pada `show_palette_section` saat `AppMode::Pixel`.
   - Sembunyikan atau ganti `show_scene_budget_section` metrik 3D (`Triangles`, `Verts`, `Textures (MB)`, `Draw Calls`) saat `AppMode::Pixel`.
   - Sembunyikan tombol `+ Group` di `show_outliner_section` saat standalone `AppMode::Pixel`.
2. **`crates/tessel-core/src/command/bus/pixel_cmd.rs` & `crates/tessel-app/src/ui/inspector.rs` (`show_pixel_layers_section`)**:
   - Ekspos slider **Layer Opacity** yang terhubung ke `Command::SetPixelLayerOpacity` (dengan debounce undo yang rapi).
   - Tambahkan command atomik & undoable di `pixel_cmd.rs` + kontrol GUI untuk **Delete Layer**, **Rename Layer**, **Reorder Layer** (Move Up / Down), dan **Merge Down**.
3. **`crates/tessel-core/src/command/bus/pixel_cmd.rs` & `crates/tessel-app/src/ui/timeline.rs` (`show_pixel_timeline`)**:
   - Tambahkan tombol **Play / Pause** langsung di Pixel Timeline (selaras dengan jendela `2D Preview`).
   - Tambahkan command atomik & kontrol GUI untuk **Delete Frame**, **Duplicate Frame**, dan **Reorder Frame**.

### Fase PX3 — 2D Drawing Tools, Shortcuts & MCP Parity (`neon`) — `DONE`
1. **`crates/tessel-core/src/pixel/` & `crates/tessel-app/src/ui/` (`toolbar.rs`, `viewport.rs`, `input.rs`)**:
   - Tambahkan **`Circle / Ellipse`** tool (outline & filled) pada `PixelTool` dan `pixel/ops.rs`.
   - Tambahkan **`Selection` (Marquee / Rect)** tool (move, copy/paste, flip, delete area) pada `PixelTool`, `pixel_cmd.rs`, dan `viewport.rs`.
   - Tambahkan opsi **`Filled`** untuk `Rect` tool di GUI, mode **`Global`** (replace color non-contiguous) pada Paint Bucket, serta kontrol **`Brush Size`** (`1px`, `2px`, dst.) untuk `Pencil` & `Eraser`.
   - Tambahkan **live preview** saat drag `Line` / `Rect` / `Circle` di `viewport.rs` sebelum pointer dilepas.
   - Lengkapi keyboard shortcuts di `input.rs` untuk `Line`, `Rect`, `Circle`, dan `Selection`.
2. **`crates/tessel-ai/src/tools/` & `translator/pixel.rs`**:
   - Ekspos command baru ke MCP & Direct AI: `pixel_delete_layer`, `pixel_rename_layer`, `pixel_reorder_layer`, `pixel_merge_layer_down`, `pixel_delete_frame`, `pixel_duplicate_frame`, `pixel_reorder_frame`, `pixel_draw_circle` / `pixel_draw_ellipse`, serta opsi `global` pada `pixel_flood_fill`.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
