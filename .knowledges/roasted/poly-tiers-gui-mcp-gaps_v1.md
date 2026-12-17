# Roast: Poly Tiers (`low-poly` .. `mid-high-poly`) — GUI, MCP & AI Gaps (`v1`)

Audit fokus 4 tier **Poly** (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) pada `tessel-core`, `tessel-app`, dan `tessel-ai` per `2026-12-14`.

---

## Ringkasan Klasifikasi

| ID | Area | Ringkasan | Severity | Class |
| --- | --- | --- | --- | --- |
| `PL-01` | GUI (`tessel-app`) | Zero tier enforcement di GUI: `Sculpt`, `Smooth`, `Subdiv Face`, `Shade Smooth`, `Bake Maps` terbuka identik di semua 4 tier (termasuk `low-poly` 10k cap) | `P1` | `BUG` |
| `PL-02` | MCP / AI (`tessel-ai`) | `validate_poly_tier_tool_limits` di `guards.rs` hanya mengecek 3 tool (`mesh_sculpt_stroke`, `mesh_smooth_subdivide`, `mesh_create_raw`); tool pengganda poligon lain lolos tanpa cek `max_triangles_per_mesh()` | `P1` | `BUG` |
| `PL-03` | GUI (`tessel-app`) | `Scene Budget` hardcode limit `50_000` dan `ToolbarAction::Smooth` pakai `max_triangles: None` alih-alih membaca `single_asset_type_file().max_triangles_per_mesh()` | `P1` | `BUG` |
| `PL-04` | MCP / AI (`tessel-ai`) | Skema grouped `mesh_edit` / `mesh_create` tidak menyertakan parameter spesifik tool lanjutan (`bridge` `voxel_remesh`, `sdf_cutout`, `deform_nonlinear`, `solidify_shell`, `fracture_voronoi`) | `P2` | `DEBT` |
| `PL-05` | GUI (`tessel-app`) | Bocoran UI non-Poly: `AppMode::LowPoly` mengaktifkan rig playback/timeline (`Space`, `Left/Right`, `Home`) & tombol quick-key animasi | `P2` | `DEBT` |
| `PL-06` | GUI & MCP (`tessel-app`, `tessel-ai`) | Fitur berbasis volumetrik/SDF Voxel (`MeshBridgeMode::VoxelRemesh`, `sdf_cutout`) dan simulasi (`simulate_rope_whip`) ditempelkan ke domain Poly | `P2` | `DEBT` |
| `PL-07` | GUI (`tessel-app`) | Fitur core/MCP Poly (`Decimate` ratio custom, `Solidify`, `Displace Noise`, `Nonlinear Deform`, `Knife Cut`, `Fracture`, `Cage Deform`, `Morph`) belum punya kontrol GUI; tier hanya 1-way upgrade | `P2` | `CEILING` |
| `PL-08` | MCP / AI (`tessel-ai`) | Direct AI & MCP `tools/list` tidak memfilter atau menandai aksi yang terlarang pada tier aktif (`low-poly` tetap melihat `sculpt_stroke` & `smooth_subdivide`) | `P3` | `DEBT` |

---

## Detail Temuan

### 1. `PL-01` — Zero Tier Enforcement & Cross-Feature Leakage di GUI Poly
- **Severity**: `P1`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-core/src/scene/studio.rs:140-163`
  - `crates/tessel-app/src/ui/toolbar.rs:367-935`
  - `crates/tessel-app/src/ui/inspector.rs:384-582`
  - `crates/tessel-app/src/ui/inspector_s4.rs:761-2332`
- **Temuan**:
  `GroupTypeFile` di `tessel-core` membedakan 4 tier secara tegas (`LowPoly`: 10k tris & `allows_dense_sculpt_or_smooth_subdivide() == false`, `LowMidPoly`: 30k & 1x subdiv, `MidPoly`: 100k & 2x subdiv, `MidHighPoly`: 250k & 2x subdiv). Namun seluruh `crates/tessel-app/src/` tidak pernah memanggil `allows_dense_sculpt_or_smooth_subdivide()`, `max_smooth_subdivide_levels()`, atau `max_triangles_per_mesh()`. Akibatnya `Sculpt`, `Smooth`, `Subdiv Face`, `Shade Smooth`, `Normal Map`, `Bake Maps`, dan `Paint Layers` tampil identik untuk ke-4 tier tanpa gating atau pembedaan workflow.

### 2. `PL-02` — Guard Tier MCP Hanya Mengecek 3 Tool Mesh
- **Severity**: `P1`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-ai/src/translator/guards.rs:203-280`
- **Temuan**:
  `validate_poly_tier_tool_limits` hanya memvalidasi `mesh_sculpt_stroke`, `mesh_smooth_subdivide`, dan `mesh_create_raw`. Tool pengganda/pembuat poligon lainnya (`mesh_subdivide_face`, `mesh_boolean`, `mesh_bridge`, `mesh_bevel`, `mesh_extrude_face`, `mesh_create_terrain`, `mesh_create_lathe`, `mesh_create_loft`, `mesh_create_sweep`, `mesh_create_curve_tube`, `mesh_array_linear`, `mesh_array_radial`, `mesh_solidify_shell`, `mesh_fracture_voronoi`, `mesh_displace_noise`) lolos tanpa cek `max_triangles_per_mesh()`.

### 3. `PL-03` — Scene Budget & Smooth Subdivide GUI Mengabaikan Cap Tier
- **Severity**: `P1`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector.rs:4490-4491`
  - `crates/tessel-app/src/ui/toolbar.rs:1255-1273`
- **Temuan**:
  `show_scene_budget_section` memanggil `preflight_check_scene(scene, 50_000)` dengan angka hardcoded `50_000`, dan `ToolbarAction::Smooth` memanggil `evaluate_smooth_subdivide_guard(mesh, 1, None)` tanpa meneruskan cap tier (`10k` / `30k` / `100k` / `250k`).

### 4. `PL-04` — Parameter Grouped Schema `mesh_edit` / `mesh_create` Tidak Lengkap
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-ai/src/tools/grouped.rs:323-378`
- **Temuan**:
  Deskripsi `mesh_edit` mencantumkan `bridge`, `sdf_cutout`, `engrave_knife_cut`, `deform_nonlinear`, `solidify_shell`, `apply_foliage_sway`, dan `fracture_voronoi`, tetapi parameter spesifiknya (`resolution`, `blend_radius`, `kind`, `thickness`, `seed`, `angle_rad`, dll.) tidak didefinisikan pada `inputSchema` grouped tool.

### 5. `PL-05` — Bocoran UI Rig/Animasi di Mode Poly
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/input.rs:329-346`
  - `crates/tessel-app/src/ui/timeline.rs:218-226`
  - `crates/tessel-app/src/ui/inspector.rs:3592-3596`
- **Temuan**:
  `AppMode::LowPoly` berbagi handler playback rig (`Space`, `ArrowLeft/Right`, `Home`), menampilkan *Character Timeline* ketika ada `character_rig`, dan menampilkan tombol quick-key animasi di Transform Inspector.

### 6. `PL-06` — Fitur Voxel / Simulasi yang Dipaksakan ke Domain Poly
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector_s4.rs:1794-1843`
  - `crates/tessel-ai/src/tools/mesh.rs:1341-1357, 1435`
  - `crates/tessel-ai/src/tools/grouped.rs:324, 351`
- **Temuan**:
  - `Bridge / Stitch` mode `Remesh` (`MeshBridgeMode::VoxelRemesh`) melakukan union berbasis grid voxel SDF (`resolution`, `blend_radius`) di dalam domain `LowPoly`.
  - `mesh_sdf_cutout` menempatkan operasi cutout berbasis Signed Distance Field di `mesh_edit`.
  - `simulate_rope_whip` menempatkan simulasi dinamika/fisika tali di `mesh_create`.

### 7. `PL-07` — Gap Fitur GUI Poly & Tier Switch 1-Arah
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-app/src/ui/toolbar.rs:1274-1286`
  - `crates/tessel-app/src/ui/studio_panel.rs:266-317`
  - `crates/tessel-app/src/ui/inspector_s4.rs`
- **Temuan**:
  - `Decimate` di toolbar hardcoded `ratio: 0.5`; fitur core/MCP seperti `Solidify`, `Displace Noise`, `Nonlinear Deform`, `Knife Cut`, `SDF Cutout`, `Fracture Voronoi`, `Proxy Cage Deform`, `Morph Targets`, dan `Set Origin` belum punya UI di GUI.
  - `show_asset_poly_tier_section` hanya mendukung upgrade 1 arah (`LowPoly -> LowMidPoly`, `MidPoly -> MidHighPoly`) tanpa opsi pindah/downgrade antar 4 tier.

### 8. `PL-08` — Schema MCP & Direct AI Tidak Tier-Aware
- **Severity**: `P3`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-ai/src/tools/mod.rs:220-240`
  - `crates/tessel-ai/src/direct/mod.rs:216-225`
- **Temuan**:
  `tool_definitions()` dan `direct_ai_tool_definitions()` mengirim tool `mesh_create`, `mesh_edit`, dan `mesh_material` yang identik tanpa memfilter atau memberi anotasi batasan tier aktif (`low-poly` tetap melihat `sculpt_stroke` & `smooth_subdivide` di schema).
