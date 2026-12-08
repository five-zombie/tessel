# Post-v5.9 Studio UI Layout, View Menu Checkboxes & Panel Ergonomics Plan

**Status:** `PENDING` (`UL1–UL4: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 1
contract_change: false
complexity: medium
risk: low
required_model: hydrogen
```

> **Catatan Routing**: Seluruh sub-fase (`UL1`–`UL4`) terisolasi pada 1 crate (`tessel-app`) tanpa mengubah `Command` bus, format `.tessel`, skema MCP, maupun pipeline glTF 2.0 (`contract_change: false`, `complexity: low/medium`, `risk: low`), sehingga seluruhnya dapat dieksekusi oleh **`hydrogen`**.

---

## 1. Konteks & Masalah Tata Letak Saat Ini

Hasil pemindaian UI (`crates/tessel-app/src/ui/`) menunjukkan beberapa titik yang membuat layar editor terasa penuh (*rame*), kaku, dan tidak memiliki kontrol *hide/show*:

1. **Top Bar (`top_bar.rs`) Belum Memiliki Menu Bar Standar**:
   - Semua kontrol berjejer langsung sebagai tombol acak tanpa pengelompokan **`File | Edit | View | Help`**.
   - Belum ada menu **`View`** dengan sub-menu & sub-sub-menu ber-checkbox `[x]` (ala Adobe/Blender/Godot) untuk memunculkan atau menyembunyikan panel, toolbar, dan overlay viewport.
2. **Sidebar Kanan (`inspector.rs`) Terlalu Numpuk dalam 1 Kolom Scroll**:
   - `SidePanel::right("tessel_inspector")` (default `256px`) menumpuk 10–13 section vertikal sekaligus (`Assembly`, `Palette`, `Layers/Rig`, `Outliner`, `Transform & Material`, `Procedural/Deformers/Bake`, `Sumi-e`, `Camera`, `Lighting`, `Environment & Grid`, `Direct AI`) tanpa opsi hide per panel ataupun pemisahan Tab.
3. **Sidebar Kiri (`toolbar.rs` & `studio_panel.rs`) Terlalu Kaku**:
   - `SidePanel::left("tessel_toolbar")` dikunci pada `exact_width(112.0)` dan `resizable(false)`, tanpa mode *slim icon rail*, collapse, maupun toggle hide/show.
4. **Viewport HUD (`viewport.rs`) Terlalu Ramai**:
   - `show_viewport_hud` di kanan-atas viewport menjejalkan ~18+ ikon sekaligus (termasuk kontrol yang redundan seperti `Zoom +/-` dan `Iso/Front/Right/Top`) plus `Camera Helper Dock` di kanan-bawah, tanpa opsi hide/compact.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **UL1** | Menu Bar `File \| Edit \| View \| Help` dengan sub-menu & sub-sub-menu checkbox `[x]` (`Panels`, `Viewport Overlays`, `Workspace Presets`) + `UiVisibilitySettings` | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | **`medium`** | `PENDING` |
| **UL2** | Sidebar Kiri fleksibel (`toolbar.rs`, `studio_panel.rs`): slim *icon rail* (~48–56px), collapse/expand, & toggle hide/show | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | **`low`** | `PENDING` |
| **UL3** | Sidebar Kanan berbasis Tab (`Scene`, `Properties`, `World`, `AI`) di `inspector.rs` + integrasi filter checkbox dari menu `View` | 1 (`app`) | `false` | `medium` | `low` | **`hydrogen`** | **`medium`** | `PENDING` |
| **UL4** | Ringkaskan `show_viewport_hud` (grouping kontrol sekunder) + toggle visibilitas `Viewport HUD` & `Camera Helper Dock` via menu `View` | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | **`low`** | `PENDING` |

---

## 3. Rincian Eksekusi per Fase

### Fase UL1 — Menu Bar `File | Edit | View | Help` & `UiVisibilitySettings` (`PENDING`)
1. **`crates/tessel-app/src/settings.rs` & `app.rs`**:
   - Tambah struct `UiVisibilitySettings` (panel & overlay booleans + active sidebar tab + compact toolbar toggle) yang tersimpan persisten di `settings.json`.
2. **`crates/tessel-app/src/ui/top_bar.rs`**:
   - Tambah menu bar **`File`**, **`Edit`**, **`View`**, **`Help`**.
   - Di menu **`View`**, sediakan sub-menu & sub-sub-menu ber-checkbox `[x]`:
     - **`Panels`**: `Left Toolbar`, `Right Sidebar`, `Scene Outliner`, `Transform & Material`, `Palette`, `Camera`, `Lighting & Atmosphere`, `Environment & Grid`, `Direct AI`, `Animation Timeline`, `Status Bar`.
     - **`Viewport Overlays`**: `Top-Right HUD`, `Camera Helper Dock`, `Transform Gizmo`, `Grid & Axis`, `Sun & Camera Gadgets`, `Light Gizmos`.
     - **`Workspace Presets`**: `Default`, `Modeling`, `Studio Assembly`, `Clean Viewport` (1-klik mengatur visibilitas panel).

### Fase UL2 — Collapsible & Slim Left Toolbar Rail (`PENDING`)
1. **`crates/tessel-app/src/ui/toolbar.rs` & `studio_panel.rs`**:
   - Lepas penguncian kaku `.exact_width(112.0).resizable(false)`.
   - Sediakan mode *slim icon rail* ramping (~48–56px, atau expanded saat dibutuhkan) + toggle show/hide lewat menu `View → Panels → Left Toolbar` & shortcut.

### Fase UL3 — Tabbed & Modular Right Sidebar (`PENDING`)
1. **`crates/tessel-app/src/ui/inspector.rs`**:
   - Pisahkan tumpukan 10–13 section menjadi Tab ringkas: **`Scene`** (`Outliner` + `Studio Assembly` / `Poly Tier`), **`Properties`** (`Transform & Material` + `Palette` + `Mesh/Rig/Pixel`), **`World`** (`Camera` + `Lighting` + `Environment & Grid` + `Sumi-e`), dan **`AI`** (`Direct AI`).
   - Sembunyikan otomatis tab/section yang di-uncheck di menu `View → Panels`.
2. **`crates/tessel-app/src/ui/inspector.rs`, `timeline.rs` & Dialog Terkait *(Paritas GUI dari `audit-remaining.md` `au-015`, `au-017`, `au-020`–`au-022`, `au-027`–`au-028`)***:
   - **Tab `Properties` (Material, Decal, GI & Procedural)**: Slider `Wrap/SSS` & `Fresnel/Dissolve` pada Palette/Mesh Material (`au-015`), kontrol properti `Decal` (`au-020`), pemilih `Smart Material` *noise kind*, `Pattern Fill` (`brick`/`shingles`/`cobblestone`/`stripes`), tombol 1-klik `PBR Preset`, dan toggle `GPU Triplanar Mapping` (`au-021`), serta tombol `Bake GI Lightmap / Vertex Bounce` + slider `Lightmap Intensity` (`au-027`).
   - **Tab `Scene` & Export Dialog**: Dialog `Array` & `Scatter` (`au-022`), serta kontrol Export Dialog (`generate_lods`, `merge_texture_atlas`, `atlas_max_size`, `preserve_instances`, `split_palette_materials`) dan panel visual `Scene Budget` (`au-028`).
   - **Character Timeline & `FloorClamp` Drawer**: Kontrol `contact_chains` kustom multi-kaki (quadruped), pilihan multi-surface node di `FloorClamp`, dan indikator visual keyframe morph di kanvas Timeline (`au-017`).

### Fase UL4 — Minimalist & Toggleable Viewport HUD (`PENDING`)
1. **`crates/tessel-app/src/ui/viewport.rs`**:
   - Ringkaskan `show_viewport_hud` agar ikon yang jarang dipakai (*Zoom +/-*, *View Presets*, *BG*) terkelompok rapi dalam dropdown/sub-menu kecil tanpa menutupi sudut viewport.
   - Hubungkan visibilitas `Viewport HUD` & `Camera Helper Dock` ke `UiVisibilitySettings` di menu `View → Viewport Overlays`.
   - *(Dari `audit-remaining.md` `au-011`)*: Tambah indikator *workspace switcher* (`Tessel` ↔ `Tessel Studio`) pada Status Bar.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
