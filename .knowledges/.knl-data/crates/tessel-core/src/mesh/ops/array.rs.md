# crates/tessel-core/src/mesh/ops/array.rs

- imports: 7 exact, 0 lazy (6 specifiers unresolved)
- `LinearArrayParams` (struct, line 18)
- `LinearArrayParams.validate` (method, line 30) calls 1 linked, 5 skipped (local-receiver 4, external-callee 1)
- `RadialArrayParams` (struct, line 47)
- `RadialArrayParams.validate` (method, line 67) calls 1 linked, 8 skipped (local-receiver 7, external-callee 1)
- `RadialArrayParams.angle_at` (method, line 83) calls 0 linked, 3 skipped (local-receiver 3)
- `RadialArrayParams.radial_offset` (method, line 93) calls 0 linked, 4 skipped (local-receiver 1, external-callee 3)
- `RadialArrayParams.arc_rotation` (method, line 102) calls 0 linked, 3 skipped (external-callee 3)
- `compute_linear_array_transforms` (function, line 113) calls 2 linked, 14 skipped (local-receiver 10, ambiguous-callee 2, external-callee 2)
- `compute_radial_array_transforms` (function, line 150) calls 1 linked, 12 skipped (local-receiver 9, ambiguous-callee 2, external-callee 1)
- `compute_relative_instance_transforms` (function, line 179) calls 3 linked, 13 skipped (local-receiver 9, external-callee 2, ambiguous-callee 2)
- `bake_mesh_array_copies` (function, line 209) calls 1 linked, 34 skipped (local-receiver 31, external-callee 2, ambiguous-callee 1)
- `array_linear_mesh` (function, line 270) calls 3 linked, 0 skipped
- `array_radial_mesh` (function, line 279) calls 3 linked, 0 skipped
- `linear_array_computes_exact_offsets_and_bakes_geometry` (function, line 295) calls 5 linked, 5 skipped (local-receiver 3, external-callee 2)
- `radial_array_full_circle_and_arc_align_outward` (function, line 315) calls 4 linked, 3 skipped (local-receiver 2, external-callee 1)
- `relative_instance_transforms_roundtrip_exact_world_matrix` (function, line 354) calls 1 linked, 8 skipped (external-callee 7, local-receiver 1)
