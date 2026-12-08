# crates/tessel-core/src/mesh/polyguard.rs

- imports: 5 exact, 0 lazy (10 specifiers unresolved)
- `PolyGuardSeverity` (enum, line 33)
- `PolyGuardWarning` (struct, line 40)
- `PolyGuardReport` (struct, line 52)
- `PolyGuardReport.into_result` (method, line 69) calls 2 linked, 4 skipped (external-callee 1, local-receiver 3)
- `resolve_polyguard_hard_limit` (function, line 95) calls 0 linked, 2 skipped (local-receiver 2)
- `estimate_smooth_subdivide_counts` (function, line 106) calls 0 linked, 11 skipped (local-receiver 11)
- `evaluate_smooth_subdivide_guard` (function, line 124) calls 2 linked, 12 skipped (local-receiver 12)
- `evaluate_texture_bake_guard` (function, line 180) calls 1 linked, 42 skipped (local-receiver 41, external-callee 1)
- `estimate_voxel_remesh_counts` (function, line 298) calls 1 linked, 20 skipped (local-receiver 20)
- `evaluate_voxel_remesh_guard` (function, line 347) calls 2 linked, 28 skipped (local-receiver 28)
- `evaluate_bridge_remesh_guard` (function, line 452) calls 1 linked, 34 skipped (local-receiver 32, external-callee 2)
- `check_generated_triangle_limit` (function, line 565) calls 2 linked, 2 skipped (local-receiver 1, external-callee 1)
- `smooth_subdivide_guard_predicts_exact_counts_and_blocks_explosion` (function, line 592) calls 9 linked, 6 skipped (local-receiver 6)
- `texture_bake_guard_warns_and_blocks_heavy_jobs` (function, line 628) calls 4 linked, 0 skipped
- `voxel_remesh_guard_warns_and_blocks_excessive_grid_or_triangles` (function, line 660) calls 9 linked, 7 skipped (local-receiver 3, external-callee 4)
- `bridge_remesh_guard_warns_on_high_resolution_and_respects_limit` (function, line 698) calls 5 linked, 3 skipped (external-callee 3)
