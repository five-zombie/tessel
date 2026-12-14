# Audit: Fase M2–M3 — Surface Deformation, SDF Cutouts, Knife-Cut, Relief, Blade & File-Scoped Causal Graph (`§2.1` lanjutan, `§2.4`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-internal-math-engine-plan.md` (`M2`, `M3`) & `.knowledges/futures/internal-math-spatial-terrain-causal-graph-and-raycasting-plan.md` (`§2.1` lanjutan, `§2.4`)
- **Severity**: `P3` (zero open P0/P1/P2 findings; all M2–M3 deliverables verified across **717/717** workspace tests including 256 `tessel-core` tests, 137 `tessel-ai` tests, and **35/35 `gpu_smoke`**; `knl-view sources sync` executed cleanly against AnchorDB)
- **Class**: `PROCESS` (with `ARCH` | `QUALITY` scope notes)
- **Contract Change**: `true` — added `Command::ReplaceLowPolyMesh` in `tessel-core` (reusing `UndoDelta::RestoreLowPolyMesh` with full undo/redo & byte accounting, plus `HistoryStack::undo_commands`) and 7 new MCP/Direct AI tools (**233 -> 240 MCP tools** / **228 -> 235 Direct AI**):
  - **M2 (5 `LowPoly` tools)**: `mesh_create_surface_deform`, `mesh_sdf_cutout`, `mesh_engrave_knife_cut`, `mesh_create_surface_relief`, `mesh_create_blade`
  - **M3 (2 read-only `Scene` tools, permitted in `View Renderer` read-only mode)**: `scene_causal_trace`, `scene_causal_impact`

---

## 1. Scope

- **M2 Core SRP Modules (`crates/tessel-core/src/math/`)**:
  - **`crates/tessel-core/src/math/surface_deform.rs`**: `QuadSphereParams`, `HalfCylinderParams`, `HalfCylinderRegion`, `BeveledCubeParams`, `spherify_cube_point`, `eval_quad_sphere_point`, `generate_quad_sphere_mesh` (`12*N²` tris, analytic radial smooth normals), `half_cylinder_cube_point`, `half_cylinder_analytic_normal`, `generate_half_cylinder_mesh`, `bevel_cube_point`, `bevel_cube_normal`, `beveled_cube_triangle_count` (`12 + 24s + 8s²`, exact `44` tris at `s=1`), `generate_beveled_cube_mesh` ($L_k$ Superellipse + edge-only subdivision).
  - **`crates/tessel-core/src/math/sdf_cutout.rs`**: `CutoutFaceAxis`, `OrganicCutoutBase`, `SdfCutoutKind` (`Box`, `CylinderFraction`, `SphereFraction`, `Organic`, `ThinSlit`), `SdfCutoutParams`, `SdfCutoutResult`, `sdf_box`, `sdf_sphere`, `sdf_capped_cylinder`, `sdf_subtract_hard`, `sdf_subtract_smooth`, `sdf_smooth_union`, `cylinder_fraction_opening_width`, `sphere_fraction_opening_radius`, `sdf_spline_swept_variable_radius`, `distance_to_polyline_3d`, `eval_sdf_cutout`, `generate_sdf_cutout_mesh` (non-uniform rectilinear adaptive Dual Contouring/Surface Nets keeping `cell_size <= slit_width / 2` locally while outer faces stay low-poly and watertight).
  - **`crates/tessel-core/src/math/knife_cut.rs`**: `GrooveProfileKind` (`VGroove`, `UGroove`), `PolylineGrooveSample`, `KnifeCutParams`, `KnifeCutResult`, `resolve_knife_half_width`, `polyline_closest_point_2d`, `eval_tapered_groove_depth`, `eval_groove_displacement`, `sdf_knife_groove_wedge`, `generate_knife_cut_mesh` (miter-clamped ribbon + Catmull-Rom S-curve + hard-edge crease records).
  - **`crates/tessel-core/src/math/surface_relief.rs`**: `VeinProfileKind`, `SurfaceCrawlPoint`, `SurfaceReliefBranch`, `CreepingRootParams`, `WeldSeamParams`, `SurfaceAttachment`, `SurfaceReliefResult`, `murrays_law_child_radii`, `eval_vein_profile`, `ridged_vein_noise_3d`, `evaluate_slope_lump_mask`, `sdf_root_smooth_union`, `closest_point_on_mesh`, `crawl_surface_branches`, `generate_creeping_roots_mesh`, `generate_weld_seam_mesh`, `scatter_surface_rivets_poisson`, `apply_height_emboss_to_mesh`.
  - **`crates/tessel-core/src/math/blade.rs`**: `BladeGrindKind` (`Flat`, `Saber`, `Hollow`, `Convex`, `DoubleEdgeDagger`), `BladeTipKind` (`DropPoint`, `ClipPoint`, `Tanto`, `SpearDagger`), `BladeFullerParams`, `BladeSerrationParams`, `BladeParams`, `eval_blade_profile_u`, `eval_blade_half_thickness`, `generate_blade_mesh` (parametric cross-section loft + distal taper + fuller + serration + beveled guard + Superellipse handle with finger choil & rivets).
- **M3 Core SRP Module (`crates/tessel-core/src/math/`)**:
  - **`crates/tessel-core/src/math/causal_graph.rs`**: `CausalEntityId` (`MainGroup`, `ChildGroup`, `Node`, `MaterialSlot`, `Prefab`, `Bone`, `DecalTexture`), `CausalRelation` (`ContainsGroup`, `ContainsObject`, `UsesMaterial`, `InstancesPrefab`, `AttachedToBone`, `ProjectsOnto`, `Illuminates`, `DependsOn`), `CausalEdge`, `TraversalDirection`, `TraceVia`, `CausalTraceNode`, `CausalTraceResult`, `DirtyPropagationReport`, `CausalLineageEntry`, `CausalGraph` (`from_scene`, `trace`, `detect_cycles`, `topological_order`, `propagate_dirty`), `command_affected_entities`, `extract_command_lineage`.
- **Command Bus & `tessel-ai` Integration**:
  - **`crates/tessel-core/src/command/bus/{mod.rs, mesh_cmd.rs}`**, **`crates/tessel-core/src/command/memory.rs`**, **`crates/tessel-core/src/command/history.rs`**: Added `Command::ReplaceLowPolyMesh` (reusing `UndoDelta::RestoreLowPolyMesh` with full undo/redo & byte accounting) and `HistoryStack::undo_commands`.
  - **`crates/tessel-ai/src/translator/{mesh_m2.rs, causal.rs, mod.rs, mesh.rs, guards.rs}`**: Added M2 (`mesh_m2.rs`) and M3 (`causal.rs`) translator handlers, `handles_node_name_natively` entries for `scene_causal_trace`/`scene_causal_impact`, and `is_allowed_in_view_renderer` read-only permission for M3 query tools.
  - **`crates/tessel-ai/src/tools/{mesh.rs, scene.rs, mod.rs}`**: Registered 7 new tool schemas (**233 -> 240 MCP tools** / **228 -> 235 Direct AI**).
- **Verification Tests Added (+5 comprehensive tests, `tessel-core`: `252 -> 256`, `tessel-ai`: `136 -> 137`, workspace: `712 -> 717`)**:
  - `crates/tessel-core/src/math/tests.rs`: 4 new M2/M3 unit tests (`m2_surface_deformations_quad_sphere_half_cylinder_and_beveled_cube`, `m2_sdf_cutouts_all_five_conditions_and_analytic_openings`, `m2_knife_cut_ribbon_relief_roots_and_parametric_blade`, `m3_causal_graph_scene_relations_multihop_cycles_dirty_and_lineage`).
  - `crates/tessel-ai/src/tools/mod.rs`: 1 end-to-end MCP roundtrip, Undo/Redo, and `View Renderer` read-only guard test (`phase_m2_and_m3_mcp_tools_roundtrip_and_undo`).
- **Internal Math Engine Roadmap Status**: Completes **`M2`** and **`M3`** (**`M1–M3: DONE; M4–M6: PENDING`**).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| M2 analytic surface deformations (`Quad Sphere`, `Half-Cylinder`, `Beveled Cube` $L_k$ Superellipse) | `crates/tessel-core/src/math/surface_deform.rs` | `VERIFIED_IN_SCOPE` | `m2_surface_deformations_quad_sphere_half_cylinder_and_beveled_cube`, `phase_m2_and_m3_mcp_tools_roundtrip_and_undo` |
| M2 localized SDF cutouts across all 5 conditions (`Box`, `CylinderFraction`, `SphereFraction`, `Organic`, `ThinSlit`) | `crates/tessel-core/src/math/sdf_cutout.rs` | `VERIFIED_IN_SCOPE` | `m2_sdf_cutouts_all_five_conditions_and_analytic_openings`, `phase_m2_and_m3_mcp_tools_roundtrip_and_undo` |
| M2 Knife-Cut Ribbon, Raised Surface Relief (`Murray's Law` roots/veins/weld/emboss), & Parametric Blade | `crates/tessel-core/src/math/{knife_cut.rs, surface_relief.rs, blade.rs}` | `VERIFIED_IN_SCOPE` | `m2_knife_cut_ribbon_relief_roots_and_parametric_blade`, `phase_m2_and_m3_mcp_tools_roundtrip_and_undo` |
| M3 file-scoped `CausalGraph` (`from_scene`, `trace`, `detect_cycles`, `topological_order`, `propagate_dirty`, `extract_command_lineage`) | `crates/tessel-core/src/math/causal_graph.rs`, `crates/tessel-core/src/command/history.rs` | `VERIFIED_IN_SCOPE` | `m3_causal_graph_scene_relations_multihop_cycles_dirty_and_lineage`, `phase_m2_and_m3_mcp_tools_roundtrip_and_undo` |
| `Command::ReplaceLowPolyMesh` undo/redo parity, 7 new MCP/Direct AI tools (**240 MCP / 235 Direct AI**), & `View Renderer` read-only guard | `crates/tessel-core/src/command/bus/{mod.rs, mesh_cmd.rs}`, `crates/tessel-core/src/command/memory.rs`, `crates/tessel-ai/src/translator/{mesh_m2.rs, causal.rs, mod.rs, mesh.rs, guards.rs}`, `crates/tessel-ai/src/tools/{mesh.rs, scene.rs, mod.rs}` | `VERIFIED_IN_SCOPE` | `cargo test --workspace -- --test-threads=1` (**717/717**; `tessel-core`: 256, `tessel-ai`: 137) |
| Headless `tessel-core` invariant, zero production `unwrap()`/`expect()`, clean formatting/clippy, & `knl-view sources sync` | `cargo tree -p tessel-core --depth 1` (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`), 0 `.unwrap(`/`expect(` matches across all 8 new production files | `VERIFIED_IN_SCOPE` | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo check -p tessel-core --no-default-features --all-targets`, `knl-view sources sync` |

---

## 3. Findings

- **M2 Deliverables (`M2: DONE`)**:
  1. **Analytic Cube Deformations (`surface_deform.rs` — `DONE`)**: Implemented `Cube → Quad Sphere` (`12*N²` tris, analytic radial smooth normals, `morph` blend), `Cube → All-Quad Half-Cylinder` (elliptical half-disk mapping, flat cut plane, split normals via `HalfCylinderRegion`), and `Bevel of Cube` (Inner-Core Clamp $L_k$ Superellipse projection + edge-only subdivision yielding `12 + 24s + 8s²` tris, exact `44` tris at `s=1`).
  2. **Localized SDF Subtraction (`sdf_cutout.rs` — `DONE`)**: Implemented all 5 cutout conditions (`Box`, `CylinderFraction` with exact $W_{open}=4R\sqrt{f(1-f)}$, `SphereFraction` with exact $r_{open}=2R\sqrt{f(1-f)}$, `Organic` fBM noise / swept spline, and `ThinSlit` shell/onioning SDF) using non-uniform rectilinear adaptive Dual Contouring/Surface Nets keeping `cell_size <= slit_width / 2` locally while keeping outer host faces low-poly and watertight.
  3. **Localized Knife-Cut Ribbon (`knife_cut.rs` — `DONE`)**: Implemented `VGroove`/`UGroove` straight and Catmull-Rom S-curve connected polyline ribbons with miter clamping, tip tapering, optional lip micro-ridge, hard-edge crease records, and `sdf_knife_groove_wedge` fallback.
  4. **Raised Surface Relief, Roots & Seam (`surface_relief.rs` — `DONE`)**: Implemented `Murray's Law` branching radii, `crawl_surface_branches` tangent projection + `closest_point_on_mesh` re-projection, `generate_creeping_roots_mesh`, `generate_weld_seam_mesh`, `scatter_surface_rivets_poisson`, ridged vein noise, slope lump mask, `sdf_root_smooth_union`, and `apply_height_emboss_to_mesh`.
  5. **Parametric Blade (`blade.rs` — `DONE`)**: Implemented parametric cross-section loft with 5 grind profiles (`Flat`, `Saber`, `Hollow`, `Convex`, `DoubleEdgeDagger`), 4 tip convergences (`DropPoint`, `ClipPoint`, `Tanto`, `SpearDagger`), distal taper, symmetric fuller U-groove, serration, beveled guard, and ergonomic Superellipse handle with finger choil and rivets.
- **M3 Deliverables (`M3: DONE`)**:
  1. **File-Scoped Causal Graph (`causal_graph.rs` — `DONE`)**: Implemented pure-Rust deterministic `CausalGraph` (`BTreeMap`/`BTreeSet`, zero external daemon) covering `MainGroup`, `ChildGroup`, `Node`, `MaterialSlot`, `Prefab`, `Bone`, and `DecalTexture` across all 8 `CausalRelation` edges (`ContainsGroup`, `ContainsObject`, `UsesMaterial`, `InstancesPrefab`, `AttachedToBone`, `ProjectsOnto`, `Illuminates`, `DependsOn`).
  2. **Multi-Hop Traversal, Cycle Detection, Dirty Propagation & Lineage (`DONE`)**: Implemented `trace` (`in`/`out`/`both`, `max_hops` up to `MAX_CAUSAL_HOPS`), `detect_cycles`, `topological_order`, `propagate_dirty`, and deterministic `command_affected_entities` / `extract_command_lineage` backed by `HistoryStack::undo_commands`.
- **Command Bus & MCP/Direct AI Exposure (`Contract Change: true`)**:
  - Added `Command::ReplaceLowPolyMesh` (`crates/tessel-core/src/command/bus/{mod.rs, mesh_cmd.rs}`, `memory.rs`) reusing `UndoDelta::RestoreLowPolyMesh` for in-place `mesh_sdf_cutout`, `mesh_engrave_knife_cut`, and `mesh_create_surface_relief` (`emboss`) mutations with full Undo/Redo and byte-budget tracking.
  - Added 7 new MCP/Direct AI tools (**233 -> 240 MCP tools** / **228 -> 235 Direct AI**): 5 mutating `LowPoly` tools in `tools/mesh.rs` + `translator/mesh_m2.rs` and 2 read-only `Scene` tools (`scene_causal_trace`, `scene_causal_impact`) in `tools/scene.rs` + `translator/causal.rs`, with `is_allowed_in_view_renderer` permitting M3 read-only queries while blocking M2 mutations under `View Renderer` lock.
- **Operational Notes (`PROCESS` / `ARCH` / `QUALITY`)**:
  - **Headless Core Invariant**: `tessel-core` retains strictly 3 direct dependencies (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`), verified with `--no-default-features`.
  - **Zero Production Panic Macros**: Static scan across all 8 new production files confirmed `0` `.unwrap(` / `.expect(` calls.
  - **Knowledge Graph Sync**: `knl-view sources sync` completed cleanly (exit `0`), synchronizing AnchorDB with all M2–M3 modules.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**717/717** passed — `tessel-core`: 256 [+4 M2/M3 tests], `tessel-render`: 94 [59 lib + **35/35 `gpu_smoke`**], `tessel-io`: 81 [80 lib + 1 `parser_fuzz_smoke`], `tessel-ai`: 137 [133 lib (+1 M2/M3 roundtrip/undo/view-renderer test) + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-app`: 149)
- `cargo check -p tessel-core --no-default-features --all-targets`: **PASS** (exit `0`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap(` / `.expect(` scan across all 8 new production files: **PASS** (0 matches)
- `knl-view sources sync`: **PASS** (exit `0`, synced cleanly with AnchorDB)

---

## 5. Assumptions and Remaining Risks

- `M1–M3` are now complete and verified across headless math, Command Bus, Undo/Redo, Direct AI, and MCP surfaces; **`M4–M6`** (`Deformers/Shell/Curves/Curvature/UV/3-Point Light`, `Anatomical Bone Physics & Rational Gait`, and `Environment Dynamics/Facial/Buoyancy/Fracture/Modular Snap`) remain `PENDING`.
