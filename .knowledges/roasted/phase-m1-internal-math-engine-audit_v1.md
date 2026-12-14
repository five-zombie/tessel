# Audit: Fase M1 — Core Math, Spatial Metrics, Terrain Sampling & Ray Primitives (`§2.1` dasar, `§2.2`, `§2.3`, `§2.5`)

- **Audit Date**: `2026-12-14`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-internal-math-engine-plan.md` (`M1`) & `.knowledges/futures/internal-math-spatial-terrain-causal-graph-and-raycasting-plan.md` (`§2.1` dasar, `§2.2`, `§2.3`, `§2.5`)
- **Severity**: `P3` (zero open P0/P1/P2 findings; all M1 deliverables verified across 712/712 workspace tests including 252 `tessel-core` tests and 35/35 `gpu_smoke`; minor operational note: `knl-view sources sync` was deferred because local AnchorDB `127.0.0.1:7448` was offline `ECONNREFUSED` during the run)
- **Class**: `ARCH` | `QUALITY`
- **Contract Change**: `false` (additive internal `tessel_core::math` module only; zero changes to `Command` bus, `.tessel`/`.tesselstudio` formats, MCP tool surface remaining **233 MCP tools** / **228 Direct AI**, or `.glb` export)

---

## 1. Scope

- **Separate SRP Math Module (`crates/tessel-core/src/math/`, wired via `pub mod math;` in `crates/tessel-core/src/lib.rs`)**:
  - **`crates/tessel-core/src/math/mod.rs`**: Public re-exports and `#[cfg(test)] mod tests;`.
  - **`crates/tessel-core/src/math/nano.rs`**: Numeric guards (`MATH_EPSILON`, `RAY_EPSILON`, `DET_EPSILON`, `MIN_SCALE`, `ensure_finite_f32`, `ensure_finite_vec2`, `ensure_finite_vec3`, `ensure_finite_quat`, `ensure_finite_mat4`), `safe_clamp`, `lerp_f32`, `inverse_lerp`, `remap_range`, `smoothstep`, `smootherstep`, `snap_to_grid_f32`, `snap_to_grid_vec3`, `snap_angle_deg`, `wrap_angle_deg`, `wrap_angle_rad`, `PivotAnchor`.
  - **`crates/tessel-core/src/math/transform.rs`**: `safe_quat_normalize`, roll-free `quat_from_direction`, `quat_from_neg_z_direction`, `look_at_quat`, `euler_deg_to_quat`, `quat_to_euler_deg`, `quat_slerp_safe`, `quat_nlerp_safe`, `local_to_world_point`, `world_to_local_point`, `local_to_world_dir`, `world_to_local_dir`, `world_to_parent_local_matrix`, `parent_local_to_world_matrix`, `safe_normal_matrix`, `transform_normal_safe`, `pivot_point_for_bounds`, `recenter_points_by_pivot`.
  - **`crates/tessel-core/src/math/procedural.rs`**: `SeededRng` (`SplitMix64`), `hash_2d`, `hash_3d`, `EasingKind`, `ease`, `eval_quadratic_bezier`, `eval_quadratic_bezier_tangent`, `eval_cubic_bezier`, `eval_cubic_bezier_tangent`, `eval_catmull_rom`, `sample_catmull_rom_chain`, `value_noise_2d`, `value_noise_3d`, `simplex_noise_2d`, `simplex_noise_3d`, `WorleyMetric`, `WorleySample`, `worley_noise_2d`, `worley_noise_3d`, `NoiseKind`, `FbmParams`, `fbm_2d`, `fbm_3d`.
  - **`crates/tessel-core/src/math/spatial2d.rs`**: `Aabb2`, `Circle2`, `closest_point_on_segment_2d`, `distance_to_segment_2d`, `point_in_polygon_2d`, `segments_intersect_2d`, `polygons_intersect_2d`, `polygon_signed_area_2d`, `polygon_area_2d`, `distance_to_polygon_2d`, `convex_hull_2d`, `poisson_disk_2d`, `pack_footprints_2d`.
  - **`crates/tessel-core/src/math/spatial3d.rs`**: `Aabb3`, `Obb3`, `BoundingSphere`, `Frustum3`, `ClearanceReport`, `aabb_clearance_and_penetration`, `obb_clearance_and_penetration`, `compute_grounded_snap_delta_y`, `AutoFrameCamera`, `compute_auto_frame_camera`, `SpatialHashGrid3D`, `distance_3d`, `distance_squared_3d`, `distance_xz`, `manhattan_3d`, `manhattan_2d`, `density_2d`, `density_3d`, `poisson_min_spacing_from_density_2d`, `local_neighborhood_density_2d`, `local_neighborhood_density_3d`, `poly_density`, `voxel_occupancy_ratio`, `footprint_coverage_ratio_xz`, `SpatialDistributionClass`, `NearestNeighborReport`, `nearest_neighbor_index_2d`, `MeshVolumeReport`, `signed_mesh_volume_and_com`, `screen_projected_coverage`, `select_lod_by_coverage`.
  - **`crates/tessel-core/src/math/terrain.rs`**: `TerrainHeightBand`, `TerrainHeightBands`, `TerrainSurfaceSample`, `WalkabilityResult`, `TerrainBrushKind`, `TerrainGrid` (`new`, `from_heights`, `from_fbm`, `cell_spacing`, `sample_height_bilinear`, `sample_height_bicubic`, `sample_normal`, `sample_surface_frame`, `check_walkability`, `apply_brush`, `quantize_terraces`, `flatten_along_spline`, `apply_thermal_erosion`, `apply_hydraulic_erosion`), `classify_height_band`.
  - **`crates/tessel-core/src/math/ray.rs`**: `Ray2`, `Ray3`, `RayHit2`, `RayHit3`, `VoxelDdaHit`, `RayPrimitive`, `bresenham_2d`, `dda_2d_traverse`, `ray2_aabb`, `ray2_circle`, `ray_triangle_moller_trumbore`, `ray_aabb`, `ray_obb`, `ray_sphere`, `ray_plane`, `ray_capsule`, `dda_3d_voxel_traverse`, `cast_ray_primitives_nearest`, `cast_ray_primitives_any`, `cast_ray_primitives_multi`, `line_of_sight_clear`, `sample_sky_visibility`.
- **Verification Tests Added (7 comprehensive unit tests, `tessel-core`: `245 -> 252`, workspace: `705 -> 712`)**:
  - `crates/tessel-core/src/math/tests.rs`: 7 comprehensive unit tests covering all M1 domains (numeric guards, transforms, procedural curves/noises, 2D/3D spatial metrics, terrain sampling/shaping, and 2D/3D ray primitives).
- **Internal Math Engine Roadmap Status**: Completes **`M1`** (`M1: DONE; M2–M6: PENDING`).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Separate SRP `tessel_core::math` module wired via `pub mod math;` | `crates/tessel-core/src/lib.rs`, `crates/tessel-core/src/math/mod.rs` | `VERIFIED_IN_SCOPE` | `cargo check -p tessel-core --no-default-features --all-targets`, `cargo test --workspace -- --test-threads=1` (`tessel-core`: 252) |
| Numeric guards, roll-free orientation, space/pivot transforms, & procedural curves/PRNG/noise | `crates/tessel-core/src/math/{nano.rs, transform.rs, procedural.rs}` | `VERIFIED_IN_SCOPE` | 7 unit tests in `crates/tessel-core/src/math/tests.rs` |
| 2D/3D spatial primitives, Poisson-disk, packing, clearance/penetration, density/NNI, signed volume & Auto-LOD coverage | `crates/tessel-core/src/math/{spatial2d.rs, spatial3d.rs}` | `VERIFIED_IN_SCOPE` | 7 unit tests in `crates/tessel-core/src/math/tests.rs` |
| Terrain height/normal sampling, walkability, brush/terrace/spline flattening & thermal/hydraulic erosion | `crates/tessel-core/src/math/terrain.rs` | `VERIFIED_IN_SCOPE` | 7 unit tests in `crates/tessel-core/src/math/tests.rs` |
| 2D Bresenham/DDA, 3D Amanatides–Woo voxel DDA, ray primitives & nearest/any/multi/LOS/sky visibility queries | `crates/tessel-core/src/math/ray.rs` | `VERIFIED_IN_SCOPE` | 7 unit tests in `crates/tessel-core/src/math/tests.rs` |
| Strictly headless `tessel-core`, zero contract change, zero production `unwrap()`/`expect()`, & full workspace gate parity | `cargo tree -p tessel-core --depth 1` (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`), 0 `.unwrap(`/`expect(` matches outside `tests.rs`, **233 MCP tools** / **228 Direct AI** unchanged | `VERIFIED_IN_SCOPE` | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1` (**712/712**), `cargo check -p tessel-core --no-default-features --all-targets` |

---

## 3. Findings

- **M1 Deliverables (`M1: DONE`)**:
  1. **`§2.1` Dasar (`nano.rs`, `transform.rs`, `procedural.rs` — `DONE`)**: Implemented pure-Rust numeric guards, clamping/interpolation/snapping/pivot anchors, roll-free `quat_from_direction` / `look_at_quat` / Euler-Quaternion conversions / safe `slerp`/`nlerp`, `Local ↔ World ↔ Parent` matrices, non-uniform-scale-safe normal transforms, `SplitMix64` `SeededRng`, 2D/3D hashes, easing, quadratic/cubic Bezier & Catmull-Rom splines, and `Value`/`Simplex`/`Worley`/`fBM` noise.
  2. **`§2.2` 2D/3D Spatial & Density (`spatial2d.rs`, `spatial3d.rs` — `DONE`)**: Implemented 2D AABB/Circle/Polygon geometry, convex hull, Poisson-disk sampling, footprint packing, 3D `Aabb3`/`Obb3`/`BoundingSphere`/`Frustum3`, clearance & penetration depth, grounded snap delta, `AutoFrameCamera`, `SpatialHashGrid3D`, distance/density/occupancy/coverage metrics, `nearest_neighbor_index_2d`, `signed_mesh_volume_and_com`, and `screen_projected_coverage` / `select_lod_by_coverage`.
  3. **`§2.3` Terrain Math (`terrain.rs` — `DONE`)**: Implemented `TerrainGrid` with bilinear/bicubic height sampling, surface normal & frame sampling, height-band & walkability checks, terrain brushes, terrace quantization, spline flattening, and seeded thermal/hydraulic erosion.
  4. **`§2.5` Ray Casting (`ray.rs` — `DONE`)**: Implemented 2D Bresenham/DDA & 2D AABB/Circle rays, 3D Amanatides–Woo voxel DDA, Möller–Trumbore ray-triangle, ray-AABB/OBB/Sphere/Plane/Capsule, and nearest/any/multi/LOS/sky-visibility helpers.
- **Operational Notes (`P3` / `ARCH` / `QUALITY`)**:
  - **Headless Core & Zero Contract Drift**: `tessel-core` retains strictly 3 direct dependencies (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`), with zero changes to `Command` bus, `.tessel`/`.tesselstudio` formats, `.glb` export, or MCP tool surface (**233 MCP tools** / **228 Direct AI**).
  - **Zero Production Panic Macros**: Static scan across `crates/tessel-core/src/math/` (excluding `tests.rs`) confirmed 0 `.unwrap(` / `expect(` calls.
  - **`knl-view sources sync` Deferred**: Local AnchorDB (`127.0.0.1:7448`) was offline (`ECONNREFUSED`) during the M1 verification run, so `knl-view sources sync` must be executed once AnchorDB is back online.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit `0`, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**712/712** passed — `tessel-core`: 252, `tessel-render`: 94 [59 lib + **35/35 `gpu_smoke`**], `tessel-app`: 149, `tessel-ai`: 136 [132 lib + 3 `direct_ai_e2e` + 1 `mcp_http_fuzz_smoke`], `tessel-io`: 81 [80 lib + 1 `parser_fuzz_smoke`])
- `cargo check -p tessel-core --no-default-features --all-targets`: **PASS** (exit `0`)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- Production `.unwrap(` / `expect(` scan in `crates/tessel-core/src/math/` (excluding `tests.rs`): **PASS** (0 matches)
- `knl-view sources sync`: **DEFERRED** (local AnchorDB `127.0.0.1:7448` offline `ECONNREFUSED`)

---

## 5. Assumptions and Remaining Risks

- `M1` delivers the additive headless `tessel_core::math` foundation without altering `Command` bus, MCP tool schemas, or serialized project formats; `M2–M6` remain `PENDING` to wire surface deformations, file-scoped causal graph, deformers/IK, anatomical gait/actions, environment dynamics, and MCP exposure.
- `knl-view sources sync` remains pending until the local AnchorDB daemon (`127.0.0.1:7448`) is running so source graph symbols/edges reflect the new `crates/tessel-core/src/math/` files.
