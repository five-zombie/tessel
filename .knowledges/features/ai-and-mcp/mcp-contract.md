# MCP Tool Contract & LLM-Friendly Design

Dokumen ini mendefinisikan kontrak payload JSON untuk **MCP Server** (yang juga dipakai oleh **Direct AI**), termasuk primitif tingkat tinggi agar AI dapat membangun karakter dan objek secara akurat.

---

## 1. Mengapa Butuh Primitif Tingkat Tinggi untuk AI?
LLM lemah jika diminta menulis ribuan koordinat `(x, y, z)` voxel secara manual satu per satu. Untuk menghasilkan karakter dan prop berkualitas tinggi, tool MCP menyediakan **primitif geometris & simetri**:
- `voxel_fill_box` — Balok solid atau hollow (`hollow: true`).
- `voxel_fill_ellipsoid` — Kepala, bahu, bola, batu, atau bentuk organik bulat.
- `voxel_fill_cylinder` — Lengan, kaki, gagang pedang, pilar.
- `voxel_place_symmetric` — Menempatkan daftar voxel sekaligus cerminnya pada sumbu `X` (krusial untuk karakter).
- `character_build_part` — Membuat node bagian tubuh bernama (`head`, `torso`, `left_arm`, `right_arm`, `left_leg`, `right_leg`) dengan anchor pivot otomatis untuk rigging.

---

## 2. Contoh Kontrak Tool JSON

### `voxel_fill_box`
**Input:**
```json
{
  "node_id": "torso",
  "min": [-3, 6, -2],
  "max": [3, 14, 2],
  "palette_index": 4,
  "hollow": false,
  "mirror_x": false
}
```
**Output Sukses:**
```json
{
  "ok": true,
  "transaction_id": "tx-0042",
  "voxels_modified": 315,
  "bounds": { "min": [-3, 6, -2], "max": [3, 14, 2] }
}
```

### `project_export`
**Input:**
```json
{
  "format": "glb",
  "preset": "godot4",
  "filename": "knight_v1.glb",
  "include_animations": true
}
```
**Output Sukses:**
```json
{
  "ok": true,
  "output_path": "/allowed/export/dir/knight_v1.glb",
  "file_size_bytes": 48210,
  "triangles": 1240,
  "materials": 1,
  "animations": ["idle", "walk"]
}
```

---

## 3. Kode Error Terstruktur (Agar LLM Bisa Self-Correct)
Setiap error dikembalikan dalam format JSON konsisten dengan `code`, `message`, dan `hint`:

| Error Code | Penyebab | Hint untuk AI |
| --- | --- | --- |
| `NODE_NOT_FOUND` | `node_id` tidak ada di scene | Panggil `tessel://scene/summary` untuk melihat daftar `node_id` yang valid |
| `OUT_OF_BOUNDS` | Koordinat melewati batas aman (`±256`) | Perkecil koordinat atau pecah objek menjadi node terpisah |
| `BATCH_LIMIT_EXCEEDED` | Jumlah voxel > `50_000`, `scene_batch` > `512` call, atau Direct AI tool-call > `8` | Pecah operasi ke beberapa batch terstruktur |
| `INVALID_PALETTE_INDEX` | Index palet di luar rentang `1..=255` | Baca `tessel://palette/current` atau atur warna lewat `palette_set_color` |
| `EXPORT_PATH_DENIED` | Path mengandung `..`, symlink escape, atau path absolut di luar `exports/` | Kirimkan `filename` relatif (atau path absolut yang valid di dalam `exports/`) |
| `MODE_MISMATCH` | Tool dipanggil pada jenis node yang tidak sesuai | Konversi node terlebih dahulu (`pixel_convert_to_voxel` / `voxel_convert_to_lowpoly`) |

---

## 4. Visual Feedback Loop (Multimodal AI)
Setelah memanggil tool mutasi, agent AI dapat memverifikasi hasil secara visual via:
- **`viewport_set_shading_mode`**: Memilih mode pratinjau viewport (`pbr`, `npr_sumie`, `silhouette_check`, `luminance_value_check`) yang berlaku merata di live viewport, screenshot offscreen, dan turntable GIF.
- **`viewport_screenshot`**: Render offscreen sRGB PNG (`width`, `height`, `target`, `yaw_deg`/`pitch_deg` dalam derajat atau `yaw`/`pitch` dalam radian, `distance >= 0.25`, `preview: true`, `orthographic`, `telephoto`). Berjalan pada stdio MCP maupun live GUI HTTP MCP.
- **`viewport_render_turntable_gif`**: Render 360° turntable animasi `.gif` (opsional memutar `clip_name`/`clip_index`, `orthographic`, `telephoto`) langsung ke direktori `exports/`.
- **`tessel://viewport/preview`**: Resource snapshot PNG dari live viewport GUI.

*Timeout & Observability Live HTTP MCP*: `120 detik` untuk operasi render/export/batch berat (`viewport_render_turntable_gif`, `viewport_screenshot`, `project_export`, `scene_batch`, `mesh_bake_maps`, `mesh_fill_smart_material`), `15 detik` untuk tool standar, serta endpoint `GET /health` dengan telemetri latensi dispatch.

---

## 5. Ringkasan 240 MCP Tools (235 Direct AI), 4 Resources & 6 MCP Skills (Baseline v5.9 + M1–M3)
> *Catatan*: Daftar historis v5.4 (`146` tools) di bawah telah diperluas menjadi **240 MCP tools** (**235 Direct AI** tanpa 5 tool `workspace_*`), **4 resources** (`tessel://scene/summary`, `tessel://palette/current`, `tessel://viewport/preview`, `tessel://recipes/scene_batch`), dan **6 MCP skills**, termasuk 7 tool baru **Phase M2–M3**:
> - **M2 (`LowPoly`)**: `mesh_create_surface_deform` (`quad_sphere` / `half_cylinder` / `beveled_cube`), `mesh_sdf_cutout` (`box` / `cylinder_fraction` / `sphere_fraction` / `organic` / `thin_slit`), `mesh_engrave_knife_cut` (`v_groove` / `u_groove`), `mesh_create_surface_relief` (`creeping_roots` / `veins` / `weld_seam` / `emboss`), `mesh_create_blade`.
> - **M3 (`Scene`, read-only — diizinkan pada mode `View Renderer`)**: `scene_causal_trace` (`in` / `out` / `both`, `max_hops`, `relations`), `scene_causal_impact` (blast radius, `dirty_nodes`/`dirty_groups`/`dirty_lights`/`dirty_decals`, `topological_order`, cycle detection, dan `Command` lineage).

- **Scene, Palette & Batch**: `scene_set_mode` (menerima `"lowpoly"`, `"Low-Poly"`, `"pixel"`, `"voxel"`, `"character"`), `scene_inspect` (alias `scene_list_nodes`), `scene_select_node`, `scene_batch` (hingga `512` call atomik dengan rollback penuh & placeholder referensi `"$N.field"`), `scene_rename_node`, `scene_delete_node`, `scene_clear`, `scene_duplicate_node`, `scene_set_node_visibility`, `scene_set_node_transform`, `scene_set_parent`, `scene_set_lighting`, `scene_set_node_keyframe` (mendukung `interpolation: "cubic_bezier"`), `palette_set_color` (slot `1..=255`, `rgb`/`hex`, `alpha`, `roughness`, `metallic`, `emissive`).
- **Pixel & Voxel**: `pixel_create_canvas`, `pixel_add_layer`, `pixel_set_layer` (`visible`, `opacity`), `pixel_set_onion_skin`, `pixel_draw` (`mirror_x`/`mirror_y`, `null` erase), `pixel_draw_line`, `pixel_draw_rect`, `pixel_flood_fill`, `pixel_add_frame`, `pixel_set_active_frame`, `pixel_set_fps`, `pixel_inspect`, `pixel_export_sprite_sheet`, `pixel_convert_to_voxel`, `voxel_create_volume`, `voxel_set_voxels` (`mirror_x`/`mirror_y`/`mirror_z`), `voxel_fill_box` (`hollow`, `null` carve, `mirror_*`), `voxel_fill_ellipsoid` (`null` carve, `mirror_*`), `voxel_inspect`, `voxel_import` (`.vox`), `voxel_convert_to_lowpoly`.
- **Low-Poly Procedural Generators & Sculpting**: `mesh_create_primitive` (7 primitif; `size` skalar `>= 0.005` atau `[sx, sy, sz]` yang dibakar langsung ke geometri), `mesh_create_lathe`, `mesh_create_extruded_polygon`, `mesh_create_loft`, `mesh_create_terrain` (heightmap / fBm noise terrain), `mesh_create_curve_tube`, `mesh_create_ribbon`, `mesh_create_raw`, `mesh_import` (`.obj`/`.glb`), `mesh_join`, `mesh_mirror`, `mesh_apply_transform`, `mesh_weld_vertices`, `mesh_flip_normals`, `mesh_taper`, `mesh_bend`, `mesh_set_origin`, `mesh_subdivide_face`, `mesh_set_face_material`, `mesh_set_vertices`, `mesh_inspect`, `mesh_inset_face`, `mesh_extrude_face`, `mesh_bevel`, `mesh_translate_face`, `mesh_move_vertices`, `mesh_set_vertex`, `mesh_smooth_subdivide`, `mesh_set_shading`, `mesh_decimate`, `mesh_morph_delta` (`vertex_ids` atau seleksi spasial `bounds_min`/`bounds_max`), `mesh_morph_set_deltas`, `mesh_morph_set_weight`, `mesh_proxy_cage_deform`, `mesh_bake_vat`.
- **Low-Poly Texture, Baking, Layers, PBR & NPR**: `mesh_project_uvs`, `mesh_bake_maps` (CPU AO/Curvature/Thickness + glTF `occlusionTexture`), `mesh_fill_smart_material`, `mesh_layer_add`, `mesh_layer_set`, `mesh_layer_delete`, `mesh_layer_list`, `mesh_fill_texture`, `mesh_paint_spot` (`mirror_x`, `across_seams`, `radius_world`, `camera_pos`), `mesh_paint_line`, `mesh_paint_rect`, `mesh_load_texture` & `mesh_load_normal_map` (`.png`/`.jpg`/`.tga`/`.tiff`/`.exr`), `mesh_clear_texture`, `mesh_set_vertex_colors` (`COLOR_0`), `mesh_set_crease_edges`, `mesh_validate_topology`, `mesh_set_material` (`metallic`, `roughness`, `emissive`, `double_sided`, `cast_shadow`, `receive_shadow`, `alpha_mode`, `alpha_cutoff`, `unlit`).
- **Character Rigging, IK, Grounding & Animation**: `character_apply_biped_rig` (`preset: "starter"` 7-bone atau `"humanoid"` 19-bone; mendukung `append`, `prefix`, `offset`, `yaw_deg`, `include_default_clips`), `character_add_bone`, `character_remove_bone`, `character_set_bone_rest_position`, `character_create_bone_grid`, `character_bake_cloth_wind`, `character_bind_node`, `character_set_node_bone_mask`, `character_inspect_weights`, `character_set_bone_pose`, `character_stick_gizmo_pose`, `character_solve_ik` (2-bone analytic IK dengan `pole_target`/`pole_vector` & `end_world_rotation_deg`), `character_solve_chain_ik` (2..=32 multi-bone CCD chain IK), `character_clamp_to_floor` & `character_clamp_clip_to_floor` (grounding v2: `surface_node_ids`, `step_up_clearance`, `solve_foot_ik`, `align_foot_normal`, `pelvis_tilt`, `contact_chains`), `character_snapshot_pose_to_keyframe`, `character_set_keyframe` (termasuk `cubic_bezier`), `character_remove_keyframe`, `character_set_clip_stepped_fps` (quantized FPS & bake), `character_set_clip_layer`, `character_bake_clip_layers`, `character_set_parent_switch_keyframe`, `character_set_morph_weight`, `character_remove_morph_weight`, `character_set_visibility_keyframe`, `character_set_playback_time`, `character_reset_pose`.
- **Viewport, Project I/O, Export & History**: `viewport_set_shading_mode`, `viewport_screenshot`, `viewport_render_turntable_gif`, `viewport_set_preview`, `camera_get`, `camera_set_pose` (`orthographic`, `telephoto`), `camera_look_at`, `camera_zoom`, `camera_orbit`, `camera_pan`, `camera_preset`, `camera_reset`, `project_save` / `project_open` (`.tessel`), `project_export` (`.glb` dengan deduplikasi material PBR, `occlusionTexture`, `COLOR_0`, `alphaMode`, `KHR_materials_unlit`, `CUBICSPLINE`, `STEP` visibility, `skins`/animasi/morphs; `.obj`, `.stl`, `.vox`, `.png`, `.gif`), `history_undo`, `history_redo`.
- **6 MCP Skills (`prompts/list`)**: `create-lowpoly-character`, `create-voxel-character`, `create-lowpoly-prop`, `inspect-and-refine`, `paint-and-smooth-lowpoly`, `rig-and-animate-character`.
- **Batas Lingkup (Non-Goals)**: Tessel adalah studio *asset authoring* (bukan runtime game engine) sehingga tidak menyertakan sistem particle/VFX runtime, physics collision, maupun logika gameplay. Kolaborasi Multi-Agent MCP dipisahkan sebagai produk premium tersendiri ([`multi-agent-premium-plan.md`](../../futures/multi-agent-premium-plan.md)).
