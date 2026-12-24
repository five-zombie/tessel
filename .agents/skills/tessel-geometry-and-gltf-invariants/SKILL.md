---
name: tessel-geometry-and-gltf-invariants
description: Enforce Tessel 3D computational geometry, UV, rigging/animation, PolyGuard, and glTF 2.0 / OBJ / STL exporter invariants in Pure Rust. Use whenever writing, editing, debugging, or auditing mesh generation, CSG/boolean, voxel remesh, SDF cutout, UV projection/unwrapping, sculpting/modifiers, character rigging/IK/clips, or 3D export/import code in tessel-core, tessel-io, tessel-render, or tessel-ai.
metadata:
  short-description: Enforce Tessel 3D geometry, UV, rig, and glTF/OBJ/STL invariants
---

# Tessel Geometry, Rigging & glTF Invariants

Use this skill to verify and preserve mathematical, topological, UV, rigging, and 3D exporter invariants across the Tessel workspace (`tessel-core`, `tessel-io`, `tessel-render`, `tessel-ai`).

This skill complements—and does not replace—adjacent workspace skills:

- Use `knl-view` for mandatory pre-edit `sources trace` and post-edit `sources sync`.
- Use `business-logic-and-input-validation` for general domain/boundary audits.
- Use `api-contracts-and-integrations` for MCP JSON schema / wire contract compatibility.
- Use `commit-parity-push-gate` before committing or pushing changes.

## 1. Coordinate System & Units (Single World Standard)

All geometry, rigging, rendering, and export math must obey `.knowledges/docs/conventions.md`:

- **Handedness & Axes:** Right-handed, `+Y` up, `+Z` front (character faces `+Z`).
- **Character Lateral Axes:** Left = `+X`, Right = `-X` (`X × Y = Z`).
- **Front-Face Winding:** Counter-Clockwise (**CCW**) matching `wgpu` and glTF 2.0.
- **Default Scale:** `1 voxel = 0.1 m` (`10 voxels = 1.0 m`).
- **2D Pixel & UV Origin:** Top-Left `(0, 0)` to `(1, 1)` (`+X` right, `+Y` down). Pixel → Voxel maps `y = 0` to `voxel.y = height - 1`.
- **Z-Up Conversion (`ExportUpAxis::ZUp`):** Right-handed `+90°` around `+X`: `(x, y, z) -> (x, -z, y)`. Rotate root translations/rest poses, and never double-rotate relative bone keyframe deltas (`(rot * rest_r) * kf_r == rot * (rest_r * kf_r)`).

## 2. Topology & Silhouette Invariants (`tessel-core::mesh`)

Run `tessel_core::mesh::validate_mesh_topology` (`TopologyReport`) on affected meshes and enforce:

1. **Zero Degenerate Input:** Reject faces with `< 3` vertices, duplicate vertex indices, out-of-bounds indices, or non-finite coordinates (`!v.is_finite()`) at creation and import boundaries (including `mesh_create_raw`).
2. **Manifoldness & Orientation (`is_clean` targets):**
   - `non_manifold_edges == 0` — enforce the manifold link condition on `mesh_decimate`, CSG/boolean (`boolean_meshes`), `voxel_remesh`, `voxel_to_lowpoly_with_params` (both `greedy` and `dual_contouring`, including hollow volumes), and SDF cutouts.
   - `inconsistent_winding_edges == 0` and `inverted_shell_count == 0`.
   - `sliver_triangles == 0` and `degenerate_normals == 0` — guard against near-collinear fans, zero-area caps, and boolean/blade sliver artifacts.
3. **Symmetry & Mirror Welding:** When mirroring with `merge_original = true`, weld vertices on the symmetry plane within tolerance and strip internal coplanar faces along the seam.
4. **Nyquist Sampling Invariant (Grid / SDF Operations):** For thin cutouts or fine features (e.g., `thin_slit`, organic SDF extraction), enforce `local_cell_size <= feature_width / 2.0`. If grid limits cannot satisfy Nyquist resolution, return an explicit `CoreError` rather than emitting non-watertight or disconnected geometry.
5. **Polycount Guard (`tessel-core::mesh::polyguard`):** Estimate triangle/work budgets via `evaluate_*_guard` and `resolve_polyguard_hard_limit` before allocating output buffers (`DEFAULT_POLYGUARD_WARN_TRIANGLES = 16_000`, `DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES = 65_536`, `ABSOLUTE_POLYGUARD_MAX_TRIANGLES = 250_000`). Cap planar subdivision on thin/wide slabs.
6. **Smooth Outline Normals (NPR):** Preserve spatially averaged smooth outline normals (`compute_smooth_outline_normals`) across UV/hard-edge splits so `outline_hull.wgsl` does not crack at corners.

## 3. UV, Texel Density & Material Persistence Invariants

1. **Positive 2D UV Winding (`det_uv > 0`):** Every UV projection (`box`, `cylindrical`, `spherical`) and procedural generator (e.g., blades, sweeps, bevels) must construct a right-handed tangent basis (`tangent × bitangent == +n`) and handle periodic `atan2` wrap seams cleanly so `flipped_face_count == 0`.
2. **UV Preservation Across Topology Edits:** Operations that split or create faces (`mesh_smooth_subdivide`, `mesh_bevel`, `mesh_extrude_face`, `loop_cut_mesh`, modifiers) must interpolate face-varying UVs onto all new corners while respecting UV island seams—never wipe existing UVs.
3. **Zero UV Self-Overlap (`AutoUnwrapReport`):** `auto_unwrap_mesh` must produce `overlapping_triangles == 0`, finite coordinates in `[0, 1]`, and honor `island_margin` / `margin_px / target_texture_size`.
4. **Texel Density Consistency:** After `normalize_texel_density`, verify uniform world-to-UV scale across islands without introducing inverted triangles or extreme stretch.
5. **Persist Synthesized UVs on Bake / Paint:** If `bake_mesh_maps` or `generate_smart_material_texture` auto-generates UVs for a UV-less mesh, persist those UVs onto the target `PolyMesh` inside the same `Command` so viewport rendering and `.glb` export stay identical.
6. **UV Gutter Dilation:** Apply `dilate_rgba_texture` to painted/baked `MeshTexture` outputs before `.glb` export to eliminate mipmap seam bleeding.

## 4. Rigging, Skinning & Animation Invariants (`tessel-core::character`)

1. **Relative Keyframe Deltas:** Procedural clip generators (`gait`, `action`) must author bone `translation` as deltas relative to `local_rest_position`—never absolute rest positions that double-offset or rescale the skeleton.
2. **Scoped Auto-Skinning:** Rig application (`biped_rig` / `AutoSkinSolver`) must honor explicit `group_path`, `target_node_ids`, and `auto_skin` flags, and exclude static environment geometry (`static_trimesh`) across `.tesselstudio` `MainGroup` boundaries.
3. **Floor Clamping & Grounding:** `clamp_clip_to_floor(floor_y)` must measure actual posed contact bounds and translate the root so feet sit at `floor_y` without launching the character vertically.
4. **Quaternion & Track Roundtrip:** Normalize quaternions via `tessel_core::safe_quat_normalize`, reject non-finite transforms, and ensure `set_node_keyframe` persists and reports full TRS (including `rotation_deg`) on clip inspection.

## 5. 3D Exporter, Determinism & `.tesselstudio` Invariants (`tessel-io`)

1. **Byte-for-Byte Determinism:** Never iterate `HashMap` when ordering vertices, faces, nodes, materials, or archive entries; use `BTreeMap` / `BTreeSet` or deterministic sorting.
2. **Cross-Format Geometry Parity (`.glb` / `.obj` / `.stl`):** `export_glb_bytes`, `export_obj_string`, and `export_stl_bytes` must all route through `prepare_scene_for_export` (`selected_only`, `pivot`, `up_axis`, `effective_scale`) and expand GPU `mesh_instances` so exported triangle counts match across formats.
3. **glTF 2.0 Parse-Back Gate:** Every `.glb` export test must parse the output with `gltf::Gltf::from_slice` and verify:
   - Valid GLB header and 4-byte aligned JSON/BIN chunks.
   - Exact finite accessor `min`/`max` bounds and in-bounds triangle/joint indices.
   - Accurate `COLOR_0`, `AlphaMode` (`Opaque`/`Mask`/`Blend`), `KHR_materials_unlit`, node hierarchy, skinning, and animation channels.
4. **`.tesselstudio` Hierarchy & Prefab Safety:** Importing `.tessel`/`.obj`/`.glb` or loading prefabs into a `.tesselstudio` scene must preserve the `MainGroup -> ChildGroup -> Object` invariant with deduplicated sibling names so `project_save` and `preflight_check_scene` remain valid.
5. **Safe Sandbox Export:** Route every file export through `resolve_safe_export_path` and atomic write (`write_export_bytes_atomic`) to block path traversal and symlink escapes.
6. **Viewport vs Headless Parity (`tessel-render`):** Render states and toggles (such as `structural_clay_only`, shading modes, shadow maps, and `AlphaMode`) must produce consistent behavior across live viewport, headless `viewport_screenshot`, turntable renders, and `gpu_smoke`.

## 6. Rust Purity & Verification Workflow

1. **Pre-Edit Trace:** Run `knl-view sources trace --target=<path>#<symbol>` before editing code.
2. **Core Constraints:**
   - Zero `unwrap()` / `expect()` outside `#[cfg(test)]`; return `Result<T, E>` via `thiserror`.
   - Zero `wgpu`, `winit`, `egui`, `tokio`, or `reqwest` imports in `tessel-core`.
   - All scene mutations must go through `Command` with Undo/Redo roundtrip tests (`state_before == apply -> undo`, `state_after == apply -> undo -> redo`).
   - Avoid per-frame heap allocations (`Vec`/`HashMap`) for static geometry in `tessel-render`.
3. **Quantitative Tests Required:** Every geometry, UV, rig, or exporter fix must include deterministic unit tests asserting exact invariants (`TopologyReport`, `flipped_face_count == 0`, `overlapping_triangles == 0`, `gltf::Gltf::from_slice` parse-back, or `.glb`/`.obj`/`.stl` triangle parity).
4. **Post-Edit Sync & Workspace Gate:**
   - Run `knl-view sources sync`.
   - Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace -- --test-threads=1`.
   - Validate commit hygiene with `commit-parity-push-gate` (`gate_check.py`).
