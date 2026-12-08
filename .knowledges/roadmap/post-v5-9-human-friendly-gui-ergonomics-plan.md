# Post-v5.9 Human-Friendly GUI Editing, Viewport Gizmos & Poly Edit Mode Plan

**Status:** `DONE` (`UX1–UX4: DONE` [commits `5620672`, `491abb6`, `df7c000`, `ff1b1a4`])

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Catatan Routing per Sub-Fase**:
> - **`UX1`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-render`, `tessel-app`], `contract_change: false`, `complexity: medium`, `risk: high` — merombak state navigasi kamera vs seleksi/gizmo, menambah planar handles & modal shortcuts, serta memberi gizmo Move/Target pada `showcase_camera`).
> - **`UX2`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-render`, `tessel-app`], `contract_change: false`, `complexity: medium`, `risk: low` — rendering ikon/gizmo 3D `SceneLight` di `tessel-render` + picking/drag di `viewport.rs` dan membuka kunci gadget Sun saat *Render Preview*).
> - **`UX3`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-render`, `tessel-app`], `contract_change: true`, `complexity: high`, `risk: high` — penambahan sub-element selection state `Vertex`/`Edge`/`Face`, highlight overlay di `tessel-render`, serta Transform Gizmo langsung pada face/vertex terpilih).
> - **`UX4`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: medium`, `risk: low` — mengubah *one-shot hardcoded* `Extrude`/`Inset`/`Bevel` di `toolbar.rs` & `viewport.rs` menjadi interactive drag preview + wiring UI `Loop Cut` & `Mirror X` berbasis `Command` yang sudah ada di `tessel-core`).

---

## 1. Konteks & Akar Masalah UX Saat Ini

Walaupun pipeline **MCP-first** sudah sangat matang, pengeditan manual via GUI (`crates/tessel-app/src/ui/viewport.rs`, `toolbar.rs`, `inspector.rs`) masih terasa kaku dan *not human-friendly* karena:

1. **Pindah Object & Camera Saling Mengunci**:
   - `is_transform_gizmo_enabled` mematikan gizmo 3D setiap kali `free_view` (Handfree/Pan/Walk) atau `render_preview` aktif.
   - Move/Scale gizmo hanya mendukung 1 sumbu (`X`, `Y`, `Z`) tanpa *planar drag* (`XZ`/`XY`/`YZ`) dan tanpa shortcut cepat `W/E/R` (`G/R/S`).
   - Banyaknya mode kamera terpisah (`Handfree`, `Pan`, `Walk`, `CameraHelperMode` 4 tombol) menjebak user di mode kamera terkunci di mana objek tidak bisa diklik/digeser.
2. **Sumbu Camera & Pencahayaan Selalu Terkunci di Center**:
   - **Camera Gadget (`showcase_camera`)**: Drag `LMB` biasa pada ikon kamera di viewport hanya memutar `yaw`/`pitch` mengorbit `target` (`[0, 0, 0]`); untuk menggeser sumbu/pusatnya harus tahu shortcut tersembunyi `Shift + Drag` (`pan_mode`).
   - **Sun Gadget**: Posisinya selalu dihitung mengelilingi `camera_3d.target` (karena hanya sudut `azimuth`/`elevation`), dan ikut mati total saat `free_view` atau `render_preview` aktif.
   - **`SceneLight` (`Point` / `Spot` / `Rim`)**: Belum punya wujud/gizmo 3D di viewport, sehingga tidak bisa diklik/digeser langsung di 3D dan memaksa user mengedit angka `X/Y/Z` di Inspector.
3. **Edit Object Poly (`AppMode::LowPoly`) Terlalu Kaku**:
   - `Extrude`, `Inset`, dan `Bevel` di `toolbar.rs` bersifat *one-shot hardcoded* (mis. `Extrude` selalu `distance: 0.25` pada `selected_face.unwrap_or(FaceId(0))`), bukan tarikan (*drag*) interaktif di viewport.
   - Belum ada pemisahan `Object Mode` vs `Edit Mode (Vertex / Edge / Face)` dengan multi-select & Transform Gizmo sub-elemen.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **UX1** | Always-On Camera + Gizmo Coexistence, Planar Move Handles, Shortcut `W/E/R`, & Draggable Camera Pivot/Gizmo | 2 (`render`, `app`) | `false` | `medium` | `high` | **`neon`** | **`high`** | `DONE` (`5620672`) |
| **UX2** | Viewport 3D Gizmo & Direct Picking/Drag untuk `SceneLight` (`Point`/`Spot`/`Rim`) + Sun Gadget aktif di *Render Preview* | 2 (`render`, `app`) | `false` | `medium` | `low` | **`neon`** | **`medium`** | `DONE` (`491abb6`) |
| **UX3** | `Object Mode` vs `Edit Mode` (`Vertex`/`Edge`/`Face`), Multi-Select Sub-Elemen, Highlight Overlay & Gizmo Sub-Elemen | 3 (`core`, `render`, `app`) | `true` | `high` | `high` | **`neon`** | **`xhigh`** | `DONE` (`df7c000`) |
| **UX4** | Interactive Drag-to-Extrude / Inset / Bevel di Viewport + Visual `Loop Cut`, `Mirror X`, & `Proportional Falloff` Controls | 1 (`app`) | `false` | `medium` | `low` | **`hydrogen`** | **`high`** | `DONE` (`ff1b1a4`) |

---

## 3. Rincian Eksekusi per Fase

### Fase UX1 — Transparent Camera Navigation, Planar Gizmos & Camera Axis Unlock (`DONE`, commit `5620672`)
1. **Koeksistensi Kamera & Seleksi**:
   - Pastikan navigasi standar (`RMB` orbit, `MMB`/`Shift+RMB` pan, `Scroll` zoom) selalu bekerja mulus di mode `Select` tanpa mematikan gizmo, dan sederhanakan indikator mode kamera agar user tidak terjebak di `free_view`.
2. **Planar Handles & Shortcut Transform**:
   - Tambah kotak handle bidang (`XY`, `XZ`, `YZ`) pada Move Gizmo serta shortcut cepat `W/E/R` (atau `G/R/S`) untuk berpindah `Move`/`Rotate`/`Scale`.
3. **Sumbu `showcase_camera` Bisa Dipindah**:
   - Saat ikon `showcase_camera` diklik/dipilih di viewport, tampilkan Transform Gizmo untuk menggeser posisi & target kamera secara langsung (bukan terkunci orbit di `[0, 0, 0]`).
4. **Ergonomi Pan & `View Renderer` *(Dari `audit-remaining.md` `au-009`, `au-012`)***:
   - Shortcut keyboard cepat (`H`/`V`) untuk toggle kunci sumbu pan saat mode pan aktif dan indikator visual di sudut *Camera Helper Dock* saat target mencapai batas `PanBounds`.
   - Opsi sudut pandang *first-person eye-cam* pada `Spawn Character Helper` dan preset kustom tinggi/step-up karakter di HUD `View Renderer`.

> **Verification Summary (`UX1`, commit `5620672`)**:
> - `tessel-render`: `GizmoAxis::{XY, XZ, YZ}` + `plane_basis()` + `intersect_ray_plane` + planar picking di `pick_move_gizmo`, `PanBounds::is_at_boundary`, 3D planar squares + `gizmo_origin_override` di `OverlayPass` / `ViewportRenderer`.
> - `tessel-app`: default `Select` mode (`free_view = false`), camera-gizmo coexistence (`is_transform_gizmo_enabled` & `is_scene_gadget_interaction_enabled` stay active alongside `free_view`, toggle-off dock/HUD buttons & `Select` exit button), `W`/`E`/`R` transform shortcuts & `Esc` exit (`handle_viewport_navigation_shortcuts`), screen-space planar Move quads (`draw_move_planar_handles_overlay`), selectable `showcase_camera` `Position` (Rig) & `Target` pivot Move Gizmo (`ShowcaseCameraHandle`, `SceneGadgetDrag::CameraGizmo`, clickable Target diamond & `[CAM Rig | Target | ×]` switcher), `H`/`V` pan axis lock shortcuts & amber `PanBounds` corner/`BOUND` indicator on Camera Helper Dock (`au-009`), and `View Renderer` `FirstPersonEye` (`C` toggle) + `WalkthroughCharacterPreset` / custom `H` & `Step` controls (`au-012`).
> - All 5 verification gates passed: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`645/645` passed: `tessel-core`: 222, `tessel-app`: 139, `tessel-ai`: 130, `tessel-io`: 76, `tessel-render`: 78 [46 lib + 32 `gpu_smoke`]), `cargo tree -p tessel-core --depth 1` (headless invariant clean), `knl-view sources sync`.

### Fase UX2 — Viewport Lighting Gizmos (`SceneLight` & Sun Preview) (`DONE`, commit `491abb6`)
1. **3D Gizmo untuk `SceneLight`**:
   - Gambar ikon/wireframe gizmo untuk setiap `Point`, `Spot` (dengan kerucut arah), dan `Rim` light di `tessel-render`/`viewport.rs`, lengkap dengan raycast picking agar bisa diklik & digeser langsung pakai Move/Rotate Gizmo.
2. **Sun Gadget Aktif di *Render Preview***:
   - Pisahkan kontrol visibilitas gizmo Sun dari penguncian `render_preview` agar user bisa menggeser arah matahari sambil melihat bayangan dan pencahayaan final secara real-time.
3. **Gizmo Cepat `DecalNode` *(Dari `audit-remaining.md` `au-020`)***:
   - Tambah gizmo edit cepat di viewport untuk properti proyeksi `DecalNode` (posisi, orientasi normal, ukuran).

> **Verification Summary (`UX2`, commit `491abb6`)**:
> - `tessel-render`: `push_scene_light_gizmo` (`Point` octahedron + 6 star rays + selected equatorial range ring, `Spot` direction arrow + 12-seg outer cone + 4 ribs + selected inner cone, `Rim` direction arrow + twin grazing-edge crescent arcs), `push_decal_gizmo` (projection box + outward `+Z` normal arrow + `-Z` depth ray + selected `+X`/`+Y`/`-Z` extent crosshairs), unit tests `ux2_push_scene_light_gizmo_emits_distinct_point_spot_and_rim_wireframes` & `ux2_push_decal_gizmo_emits_projection_box_normal_arrow_and_selected_handles`.
> - `tessel-app`: `effective_gadget_visibility` decoupling Sun gadget visibility from `render_preview` so Sun stays draggable live during Render Preview while Camera proxy hides, 3D raycast picking (`intersect_ray_sphere` / `intersect_ray_aabb`) in `pick_scene_node` + screen-space clickable badges (`pick_viewport_light_or_decal_badge`, `draw_scene_light_and_decal_badges`) & exact `selected_node_world_bounds` for `SceneLight` and `DecalNode`, direct Decal quick-edit viewport handles (`DecalGizmoHandle::{NormalTip, ExtentX, ExtentY, ExtentZ}`, `SceneGadgetDrag::DecalHandle`, `handle_decal_gizmo_input`, `draw_selected_decal_handles`) + floating `DECAL` quick-edit pill (normal presets `+Y/-Y/+X/-X/+Z/-Z/View` + `W/H/D` DragValues) in `show_camera_helper_dock` (`au-020`), unit tests `scene_gadget_interaction_coexists_with_free_view_and_keeps_sun_in_preview` & `ux2_scene_light_and_decal_raycast_picking_bounds_and_quick_edit_gizmo`.
> - All 5 verification gates passed: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`648/648` passed: `tessel-core`: 222, `tessel-app`: 140, `tessel-ai`: 130, `tessel-render`: 80 [48 lib + 32 `gpu_smoke`], `tessel-io`: 76), `cargo tree -p tessel-core --depth 1` (headless invariant clean), `knl-view sources sync`.

### Fase UX3 — Low-Poly `Object Mode` vs `Edit Mode` (`Vertex` / `Edge` / `Face`) (`DONE`, commit `df7c000`)
1. **Sub-Element Selection & Highlight**:
   - Tambah state seleksi `Vertex` / `Edge` / `Face` (single & `Shift+Click` multi-select) di `tessel-core` serta overlay highlight titik/garis/muka yang jelas di `tessel-render`.
2. **Transform Gizmo Sub-Elemen**:
   - Gunakan Move / Rotate / Scale gizmo langsung pada `selected_faces` / `selected_vertices` (memanggil `TranslateMeshFace` / `MoveMeshVertices` dengan `ProportionalFalloff` & `Mirror X` saat aktif).

> **Verification Summary (`UX3`, commit `df7c000`)**:
> - `tessel-core`: `EdgeId`, `MeshEditMode::{Object, Edit}`, `SubElementMode::{Vertex, Edge, Face}` (`mesh/nano.rs`), `MeshSelection` multi-select + additive toggle + `Vertex`/`Edge`/`Face` mode conversion + bounds/centroid (`mesh/selection.rs`), zero-texture-clone proportional & `Mirror X` Move/Rotate/Scale vertex solvers (`mirror_x_quat`, `compute_moved_vertices_symmetric`, `compute_transformed_vertices_symmetric`, `transform_mesh_vertices_symmetric`, `compute_mesh_vertex_updates` in `mesh/ops/symmetry.rs`), `SceneState` Edit Mode selection/pivot/preview (`active_edit_gizmo_origin`, `preview_mesh_vertices` blocked when `view_renderer.active`) & Command Bus pruning (`scene/state.rs`, `command/bus/{mod,scene_cmd,revert}.rs`), unit tests `ux3_mesh_selection_multi_select_toggle_and_mode_conversion`, `ux3_transform_vertices_rotate_and_scale_respect_mirror_x_and_proportional_falloff`, `ux3_edit_mode_selection_pivot_preview_and_view_renderer_lock`.
> - `tessel-render`: Edit Mode sub-element Move/Scale gizmo pivot anchoring at `active_edit_gizmo_origin()`, `append_edit_mode_sub_element_overlays` (Signal Amber selected vertices/edges/faces, cyan Mirror-X twin highlights, muted strided unselected vertex crosshairs, 3 orthogonal `ProportionalFalloff` radius rings in `overlay_pass.rs`), `hash_edit_overlay_state` automatic overlay invalidation (`viewport.rs`), unit test `ux3_edit_mode_emits_vertex_edge_and_face_highlights_mirror_x_and_proportional_rings`.
> - `tessel-app`: `Object`/`Edit` Mode toggle (`Tab`), `1`/`2`/`3` `Vertex`/`Edge`/`Face` switching & `Delete` guard (`input.rs`), screen-space & depth-aware Vertex/Edge/Face picking with `Shift+Click` multi-select, `A` select-all toggle, `O` proportional toggle, `Esc` two-stage clear/exit, 2D Tactile Precision Studio sub-element highlight overlays & floating Edit Mode bar, shared Move/Rotate/Scale sub-element gizmo drag with zero-texture-clone live preview & single atomic Command Bus commit (`TranslateMeshFace` / `MoveMeshVertices` / `SetMeshVerticesBatch`) in `ui/viewport.rs` & `ui/rotate_gizmo.rs`, Toolbar `Obj|Edit`, `Vtx|Edge|Face`, `Sym X`, `Prop` falloff/radius & multi-face/mirror `Extrude`/`Inset` (`ui/toolbar.rs`), Inspector Edit Mode centroid & 6-axis nudge (`ui/inspector.rs`), Status Bar badge & Shortcuts Dialog section (`ui/status_bar.rs`, `ui/shortcuts_dialog.rs`), unit tests `ux3_edit_mode_routes_num123_to_sub_elements_and_guards_delete_node` & `ux3_edit_mode_sub_element_picking_shortcuts_and_gizmo_transforms`.
> - All 5 verification gates passed: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`654/654` passed: `tessel-core`: 225, `tessel-app`: 142, `tessel-ai`: 130 [126 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 76 [75 lib + 1 `parser_fuzz_smoke`], `tessel-render`: 81 [49 lib + 32 `gpu_smoke`]), `cargo tree -p tessel-core --depth 1` (headless invariant clean), `knl-view sources sync`.

### Fase UX4 — Interactive Drag Poly Tools (`Extrude`, `Inset`, `Bevel`, `Loop Cut`) (`DONE`, commit `ff1b1a4`)
1. **Interactive Viewport Drag (`viewport.rs` & `toolbar.rs`)**:
   - Ubah `Extrude`, `Inset`, dan `Bevel` dari tombol *one-shot* (`distance: 0.25`) menjadi mode drag interaktif dengan live preview sebelum di-commit ke `HistoryStack`.
2. **Akses Cepat Tool Poly `tessel-core`**:
   - Tambah preview/klik interaktif untuk `Loop Cut` dan toggle `Mirror X` langsung saat Edit Mode aktif.
3. **Paritas Kontrol Edit & Sculpt/UV/Remesh di Viewport/Toolbar *(Dari `audit-remaining.md` `au-023`–`au-026`)***:
   - Ring gizmo radius *proportional editing* interaktif di viewport, slider `auto_smooth_angle_deg`, dan kontrol *reorder* modifier (`mesh_move_modifier`) (`au-023`).
   - Kontrol GUI Inspector/Toolbar untuk `Boolean` & `Bridge` serta toggle `Live Mirror-X` (`au-024`).
   - Kontrol *soft-paint* (`falloff`/`hardness`/`opacity`), opsi *organic remesh* (`Dual Contouring` / `Laplacian`) pada `Convert to Mesh` di mode Voxel, dan dialog/preset pembuatan `Billboard` (`au-025`).
   - Tombol/dialog `Auto-Unwrap UV` (`angle limit`, `margin`, `LSCM` toggle) dan toast/warning visual `Polycount Guard` (`au-026`).

> **Verification Summary (`UX4`, commit `ff1b1a4`)**:
> - `tessel-app`:
>   - `ui/icons.rs` & `ui/mod.rs`: `ToolIcon::LoopCut`, `ToolbarAction::{LoopCut, BillboardDialog, AutoUnwrapDialog}`, `UiWarningToast` (`push_ui_warning`, `report_polyguard_warnings`, `show_ui_warning_toast`), `LowPolyPaintBrushSettings` (`SculptFalloff`, `hardness`, `opacity`), `VoxelConvertSettings` (`VoxelRemeshMode::{Greedy, DualContouring, Laplacian}`, smooth iterations), `BillboardDialogState` (`open_billboard_dialog`), `AutoUnwrapDialogState` (`open_auto_unwrap_dialog`), & `show_ux4_dialogs`.
>   - `ui/viewport.rs`: `PolyInteractiveTool::{Extrude, Inset, Bevel, LoopCut}` (`PolyToolDragState`, `LoopCutUiState`, `cancel_poly_tool_drag`, `handle_poly_tool_input`, `draw_poly_tool_overlay`) untuk live preview drag-to-commit/cancel (`Esc`/`RMB`), `Loop Cut` `Cuts`/`Slide`/`Axis` interaktif, shortcut `M` `Live Mirror-X`, drag rim handle ring gizmo *proportional editing* (`proportional_ring_geometry`, `handle_proportional_ring_gizmo_input`, `draw_proportional_ring_gizmo_overlay`), serta soft-paint brush (`LowPolyPaintBrushSettings`) & sculpt stroke (`SculptBrushKind::{Flatten, Pinch, DrawSharp}`).
>   - `ui/toolbar.rs`: wiring interactive tool toggle `Extrude`/`Inset`/`Bevel`/`LoopCut` (`toggle_poly_interactive_tool`), kontrol `Soft Paint` (`Sm`/`Lin`/`Shp`/`Cst`, `Hardness`, `Opacity`), `Voxel -> Mesh` remesh selector (`Grd`/`DC`/`Lap` + smooth iterations), tombol `Billboard` & `Auto-Unwrap`, serta guard `Polycount Guard` pada `SmoothSubdivideMesh` & `ConvertVoxelToLowPoly`.
>   - `ui/inspector.rs` & `ui/inspector_s4.rs`: kontrol `Auto-Smooth` + `Split Angle` (`0..=180°`, `Command::SetMeshSmoothShading`), reorder modifier stack (`↑`/`↓` via atomic `Command::Transaction`, `×` remove, `+ Mirror`/`+ Bevel`/`+ Solidify`/`+ Decimate`, `Apply All Modifiers`), `Live Mirror-X (Symmetry)`, panel `CSG Boolean` & `Bridge / Stitch` (`EdgeLoop`/`VoxelRemesh`), `Billboard Card` (`Options…`, `Quick Foliage`), dan `Auto-Unwrap UV` (`angle`, `margin`, `LSCM` toggle, `Dialog…`) dengan `report_polyguard_warnings`.
>   - `app.rs`, `ui/shortcuts_dialog.rs`, & `ui/status_bar.rs`: `cancel_poly_tool_drag` sebelum flush/save, `show_ux4_dialogs` + `show_ui_warning_toast` di frame UI, shortcut `M` (`Live Mirror-X`), & dokumentasi drag `Extrude / Inset / Bevel / Loop Cut`.
>   - Unit tests: `ux4_interactive_poly_tool_drag_preview_commit_cancel_and_prop_ring` (`ui/viewport.rs`) & `ux4_parity_controls_toolbar_modifiers_boolean_bridge_unwrap_and_polyguard` (`ui/inspector.rs`).
> - All 5 verification gates passed: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `cargo test --workspace -- --test-threads=1` (`656/656` passed: `tessel-core`: 225, `tessel-app`: 144, `tessel-ai`: 130 [126 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 76 [75 lib + 1 `parser_fuzz_smoke`], `tessel-render`: 81 [49 lib + 32 `gpu_smoke`]), `cargo tree -p tessel-core --depth 1` (`glam`, `serde`, `thiserror` only — headless invariant clean), `knl-view sources sync`.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
