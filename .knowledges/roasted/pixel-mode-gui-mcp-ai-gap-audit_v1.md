# Audit: Pixel Mode — Gap & Misalignment pada GUI, MCP, dan Direct AI

- **Audit Date**: `2026-12-14`
- **Severity**: `P1`
- **Class**: `BUG` | `DEBT` | `CEILING`
- **Scope**: `tessel-core` (`pixel`), `tessel-app` (GUI), `tessel-ai` (MCP & Direct AI)
- **Ref**: `.knowledges/features/editor-modes/prd.md` (§2.1 Pixel Mode)

---

## 1. Fokus GUI (`crates/tessel-app`)

### 1.1 Fungsi yang Saat Ini Ada, Tetapi Seharusnya Bukan Bagian dari Pixel Mode
1. **3D Transform, Parent 3D, & Metadata/Collision di Inspector (`Properties`)**
   - `crates/tessel-app/src/ui/inspector.rs` (`InspectorTab::Properties`, `show_transform_section`): tetap merender dropdown `Parent`, slider **Pos X/Y/Z**, **Rot X/Y/Z**, **Scale X/Y/Z**, serta `Metadata & Collision` saat standalone `AppMode::Pixel`.
   - Pada mode 2D Pixel standalone, transformasi 3D dan collision tidak relevan (hanya relevan jika `PixelCanvas` berada di *Studio Workspace* 3D).
2. **Palette Material 3D PBR/Shader di Panel Palette**
   - `crates/tessel-app/src/ui/inspector.rs` (`show_palette_section`): menampilkan `Palette Material` (`Roughness`, `Metallic`, `Emissive`, `Transmission`, `IOR`, `Wrap / SSS`, `Fresnel Fade`, `Dissolve`, `Dissolve Scale`) bahkan saat `AppMode::Pixel`.
3. **3D Scene Budget di Inspector (`Scene`)**
   - `crates/tessel-app/src/ui/inspector.rs` (`show_scene_budget_section`): menampilkan metrik 3D (`Triangles`, `Verts`, `Textures (MB)`, `Draw Calls`) saat `AppMode::Pixel`.
4. **Tombol `+ Group` di Outliner**
   - `crates/tessel-app/src/ui/inspector.rs` (`show_outliner_section`): `+ Light` sudah disembunyikan pada `AppMode::Pixel`, namun `+ Group` masih ditampilkan di standalone Pixel mode.

### 1.2 Fungsi yang Seharusnya Ada di Pixel Mode, Tetapi Belum Ada
1. **Manajemen Layer Belum Lengkap (`show_pixel_layers_section`)**
   - Saat ini hanya tersedia `+ Layer`, `Resize (W × H)`, toggle `Visible`, dan pilih active layer.
   - **Hilang**:
     - **Layer Opacity slider** — padahal `Command::SetPixelLayerOpacity` sudah tersedia di `crates/tessel-core/src/command/bus/pixel_cmd.rs` dan sudah diekspos di MCP (`pixel_set_layer`), namun belum ada UI-nya di GUI.
     - **Delete Layer**, **Rename Layer**, **Reorder Layer** (Move Up / Down), dan **Merge Down** (sesuai PRD §2.1; command-nya juga belum ada di `pixel_cmd.rs`).
2. **Tool 2D & Opsi Tool Belum Lengkap (`PixelTool`, `toolbar.rs`, `viewport.rs`)**
   - `PixelTool` di `crates/tessel-core/src/pixel/nano.rs` baru mencakup `Pencil`, `Eraser`, `Fill`, `Line`, `Rect`, `Eyedropper` (+ `Symmetry2D`).
   - **Hilang**:
     - **Circle / Ellipse tool** (outline & filled, sesuai PRD §2.1).
     - **Selection tool** (Marquee / Rect selection: move, copy/paste, flip, delete area, sesuai PRD §2.1).
     - **Opsi `Filled` untuk `Rect` tool di GUI** — `crates/tessel-app/src/ui/viewport.rs` hanya memanggil `pixel_ops::rect_outline_points` (hanya outline, tidak ada toggle *Filled* seperti MCP `pixel_draw_rect`).
     - **Paint Bucket `Global` mode** (replace color secara global, bukan hanya *contiguous* 4-connected).
     - **Brush Size** (1px, 2px, dst. untuk `Pencil` / `Eraser`).
     - **Live preview saat drag `Line` / `Rect`** di `viewport.rs` — saat ini stroke baru terlihat setelah pointer dilepas (`drag_stopped`).
3. **Keyboard Shortcut Tidak Lengkap (`input.rs`)**
   - `crates/tessel-app/src/input.rs` baru mengikat `B` (Pencil), `E` (Eraser), `G` (Fill), `I` (Eyedropper), `X`/`Y` (Symmetry). Shortcut untuk **`Line`** dan **`Rect`** belum ada.
4. **Kontrol Animasi di Pixel Timeline (`show_pixel_timeline`)**
   - `crates/tessel-app/src/ui/timeline.rs` baru menyediakan daftar frame, `+ Frame`, `Onion Skin`, dan `fps`.
   - **Hilang**: tombol **Play / Pause** langsung di timeline (saat ini playback hanya ada di jendela terpisah `2D Preview` pada `pixel_preview.rs`), serta **Delete Frame**, **Duplicate Frame**, dan **Reorder Frame**.

---

## 2. Fokus MCP & Direct AI (`crates/tessel-ai`)

### 2.1 Fungsi / Schema / Prompt yang Bermasalah atau Tidak Sesuai Pixel Mode
1. **BUG (P1) — Schema Mismatch pada Grouped Tool `pixel` (`tools/grouped.rs` vs `translator/pixel.rs`)**
   - `tool_definitions()` (`crates/tessel-ai/src/tools/mod.rs`) mengekspor 16 grouped tools sebagai schema publik tunggal untuk MCP `tools/list` dan Direct AI, dan `dispatch.rs` meneruskan aksi `pixel` langsung (`inner_action_key: None`) ke `crates/tessel-ai/src/translator/pixel.rs`.
   - Ketidakcocokan pada `crates/tessel-ai/src/tools/grouped.rs`:
     - Mendefinisikan `x0`, `y0`, `x1`, `y1` untuk `draw_line` / `draw_rect`, **padahal** `translator/pixel.rs` mewajibkan `start: [x, y]`, `end: [x, y]` (`pixel_draw_line`) dan `min: [x, y]`, `max: [x, y]` (`pixel_draw_rect`).
     - Mendefinisikan `layer_index` dan `frame_index`, **padahal** `translator/pixel.rs` membaca `layer_id` dan `frame`.
     - Parameter `set_onion_skin` (`enabled`, `prev_color`, `next_color`, `prev_frames`, `next_frames`) serta `export_sprite_sheet` (`padding_px`, `columns`) tidak tercantum di schema `grouped.rs`.
2. **Direct AI Mengirim Semua Tool 3D saat Berada di Pixel Mode (`direct/mod.rs`)**
   - `direct_ai_tool_definitions()` di `crates/tessel-ai/src/direct/mod.rs` selalu mengirim seluruh 16 grouped tools (`voxel`, `mesh_create`, `mesh_edit`, `mesh_material`, `character`, dll.) tanpa memfilter berdasarkan `scene.active_mode` (berbeda dengan MCP yang memiliki `tool_definitions_for_modes` / `--modes pixel`).
   - `build_system_prompt()` juga masih berorientasi 3D (*"voxels, low-poly meshes, rigs, or exports"*) tanpa instruksi khusus 2D Pixel.

### 2.2 Fungsi yang Seharusnya Ada di MCP & Direct AI, Tetapi Belum Ada
1. **Belum Ada Pixel MCP Skill di `prompts/list`**
   - `crates/tessel-ai/src/mcp/mod.rs` memiliki 6 MCP skills (`create-lowpoly-character`, `create-voxel-character`, `create-lowpoly-prop`, `inspect-and-refine`, `paint-and-smooth-lowpoly`, `rig-and-animate-character`), namun **0 skill untuk Pixel Art / Sprite Animation**.
2. **Tool Manajemen Layer, Frame, & Shape Pixel yang Belum Ada (`tools/pixel.rs`, `translator/pixel.rs`)**
   - **Layer**: `pixel_delete_layer`, `pixel_rename_layer`, `pixel_reorder_layer`, `pixel_merge_layer_down`.
   - **Frame**: `pixel_delete_frame`, `pixel_duplicate_frame`, `pixel_reorder_frame`.
   - **Drawing**: `pixel_draw_circle` / `pixel_draw_ellipse`, serta opsi global color replace pada `pixel_flood_fill`.
3. **Inspeksi Data Piksel & Ringkasan Scene Terbatas**
   - `pixel_inspect` (`crates/tessel-ai/src/translator/pixel.rs`) hanya mengembalikan hitungan `painted_pixels` per layer tanpa opsi membaca isi piksel (mis. crop region atau sparse pixel list).
   - `scene_summary_json` (`crates/tessel-ai/src/translator/mod.rs`) untuk `NodeKind::PixelCanvas` hanya mengembalikan `{"frames": frames}` tanpa `width`, `height`, atau `active_frame`.
