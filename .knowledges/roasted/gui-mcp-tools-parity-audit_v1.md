# GUI ↔ MCP 1:1 Tools Parity Audit v1 (2026-11-28)

Audit paritas 1:1 menyeluruh antara seluruh tool/aksi di **GUI** (`crates/tessel-app/src/ui/`) dan seluruh **169 MCP tools** (`crates/tessel-ai/src/tools/*.rs` + live handlers di `crates/tessel-app/src/app.rs`).

---

## 1. Ada di GUI, Belum Ada (atau Parsial) di MCP (12 item)

### A. NPR / Sumi-e Style
1. **Sumi-e Ink & Paper Settings** (`Command::SetSumieSettings` — `crates/tessel-app/src/ui/inspector.rs:2683-2749`): `ink_color`, `outline_width`, `paper_grain`, `ink_rim_strength`, `specular_strength`, `Reset`.

### B. Character Rig Authoring
2. **Rename Bone** (`Command::RenameBone` — `inspector.rs:781-809`) — belum ada `character_rename_bone`.
3. **Reparent Bone** (`Command::ReparentBone` — `inspector.rs:1362-1385`) — belum ada `character_reparent_bone`.
4. **New Empty Rig** (`toolbar.rs:539-543`, `inspector.rs:853-869`) — MCP hanya punya `character_apply_biped_rig`.
5. **Spherical Weight Paint Brush** (`Command::PaintMeshWeights` — `toolbar.rs:571-621`, `viewport.rs:624-633`) — MCP hanya punya `mesh_set_vertex_weights` per-vertex, belum brush berbasis radius/falloff.

### C. Viewport Camera & Overlays
6. **Focus Camera on Selection / Scene (`F`)** (`viewport.rs:1587-1606,1816-1833`, `command_palette.rs:146-150`, `inspector.rs:2768-2776`) — MCP hanya punya `camera_look_at` manual `[x,y,z]`.
7. **Continuous Camera FOV (`fov_deg` 15°–110°)** (`inspector.rs:2802-2819,2887-2902`) — *parsial*: `camera_set_pose` hanya menerima boolean `telephoto` (22° vs 45°).
8. **Snap Viewport Camera to Scene Camera** (`viewport.rs:1749-1756`, `inspector.rs:2877-2883`) — *parsial*: di MCP perlu 2 call manual (`camera_get` + `camera_set_pose`).
9. **Per-Gadget Visibility (Camera Gizmo / Sun Gizmo)** (`viewport.rs:1758-1783`) — MCP hanya punya `viewport_set_preview` global.

### D. Project, Symmetry & Timeline Prefs
10. **New Project (Reset Workspace)** (`top_bar.rs:47-49`, `command_palette.rs:67-70`) — MCP punya `scene_clear`, belum ada `project_new` untuk reset penuh workspace/history.
11. **Symmetry Toggles** (Pixel X/Y, Voxel X/Y/Z, Low-Poly Paint Mirror X — `toolbar.rs:119-356`) — di MCP hanya `mesh_sculpt_stroke` yang punya `mirror_x`.
12. **Timeline Playback Speed (`0.25x`–`2.0x`) & Display FPS (`12`/`24`/`30`)** (`timeline.rs:22-23,274-300`) — belum ada di `character_set_playback_time`.

---

## 2. Ada di MCP, Belum Ada di GUI (75 fitur authoring/export + 11 helper AI)

*(Di luar 11 helper read-only/batch khusus AI: `scene_inspect`, `scene_batch`, `voxel_inspect`, `pixel_inspect`, `mesh_inspect`, `mesh_list_vertices`, `mesh_layer_list`, `character_list_bones`, `character_inspect_weights`, `character_inspect_clip`, `character_sample_pose`, `camera_get`.)*

### A. Scene, LookDev & Metadata (`crates/tessel-ai/src/tools/scene.rs`)
- `scene_set_lookdev` (LookDev preset daylight/night/indoor/sunset, camera bookmarks, MSAA/hatching)
- `scene_set_node_metadata` (Node extras/tags & Collision Hull)
- `scene_set_node_keyframe`, `scene_create_clip` (animasi transform node tanpa rig)
- `scene_duplicate_node` *(hanya shortcut `Ctrl+D`, belum ada tombol di Outliner/Palette)*

### B. Voxel & Pixel (`tools/voxel.rs`, `tools/pixel.rs`)
- **Voxel**: `voxel_import` (import `.vox` MagicaVoxel), `voxel_fill_ellipsoid` (GUI hanya `BoxFill`).
- **Pixel**: `pixel_set_fps` (FPS animasi pixel), `pixel_export_sprite_sheet` (GUI export dialog hanya `.png`/`.gif`).

### C. Low-Poly / Mesh / Sculpt / UV / Bake / Paint (`tools/mesh.rs` — 38 fitur)
- **Procedural Mesh (6)**: `mesh_create_lathe`, `mesh_create_extruded_polygon`, `mesh_create_loft`, `mesh_create_raw`, `mesh_create_curve_tube`, `mesh_create_ribbon`.
- **Deformers, Topology & Modifiers (15)**: `mesh_move_vertices`, `mesh_set_vertex`, `mesh_set_vertices`, `mesh_set_face_material`, `mesh_join`, `mesh_taper`, `mesh_bend`, `mesh_set_origin`, `mesh_set_vertex_colors`, `mesh_set_crease_edges`, `mesh_set_proxy_normals`, `mesh_proxy_cage_deform`, `mesh_cleanup`, `mesh_add_modifier`, `mesh_preflight`.
- **Texture Layers, Paint & Bake (9)**: `mesh_layer_add`, `mesh_layer_set`, `mesh_layer_delete`, `mesh_paint_line`, `mesh_paint_rect`, `mesh_clear_texture`, `mesh_bake_vat`, `mesh_set_npr_slot`, serta opsi penuh `mesh_bake_maps` (curvature/thickness/normal — GUI hanya `Bake AO` default).
- **UVs, Weights & Morphs (6)**: `mesh_set_face_uvs`, `mesh_set_uv_seams`, `mesh_set_vertex_weights`, `mesh_morph_delta`, `mesh_morph_clear`, `mesh_morph_set_deltas`.

### D. Character / Rig / IK / Cloth / Animation (`tools/character.rs` — 23 fitur)
- **Rigging, IK, Cloth & Secondary Motion (11)**: `character_create_bone_grid`, `character_bake_cloth_wind`, `character_set_bone_scale`, `character_set_bone_properties`, `character_set_constraint`, `character_set_socket`, `character_pose_preset`, `character_bake_spring_bones`, `character_apply_foot_roll`, `character_solve_ik`, `character_solve_chain_ik`.
- **Animation Clips, Layers & Events (12)**: `character_remove_clip`, `character_set_clip_layer`, `character_bake_clip_layers`, `character_clamp_clip_to_floor` *(GUI hanya clamp pose saat ini)*, `character_set_parent_switch_keyframe`, `character_set_visibility_keyframe`, `character_remove_morph_weight`, `character_add_event`.

### E. Viewport Capture (`tools/project.rs`)
- `viewport_screenshot` (render & simpan screenshot PNG offscreen — GUI export dialog saat ini hanya menyediakan Turntable GIF).
