# crates/tessel-core/src/mesh/bvh.rs

- imports: 4 exact, 0 lazy (1 specifier unresolved)
- `MeshBvhTriangle` (struct, line 11)
- `BvhTri` (struct, line 20)
- `BvhNode` (struct, line 30)
- `build_flat_bvh` (function, line 39) calls 2 linked, 11 skipped (local-receiver 9, external-callee 2)
- `update_bvh_bounds` (function, line 71) calls 0 linked, 11 skipped (local-receiver 8, external-callee 3)
- `subdivide_bvh` (function, line 96) calls 2 linked, 17 skipped (local-receiver 10, external-callee 5, self-call 2)
- `MeshBvh` (struct, line 195)
- `MeshBvh.from_mesh` (method, line 202) calls 2 linked, 24 skipped (local-receiver 24)
- `MeshBvh.is_empty` (method, line 263) calls 0 linked, 1 skipped (local-receiver 1)
- `MeshBvh.triangle_count` (method, line 267) calls 0 linked, 1 skipped (local-receiver 1)
- `MeshBvh.aabb` (method, line 272) calls 0 linked, 4 skipped (local-receiver 4)
- `MeshBvh.query_aabb_triangles` (method, line 279) calls 0 linked, 16 skipped (local-receiver 14, ambiguous-callee 2)
- `MeshBvh.raycast` (method, line 332) calls 1 linked, 0 skipped
- `MeshBvh.raycast_max_t` (method, line 337) calls 4 linked, 23 skipped (local-receiver 21, external-callee 2)
- `intersect_triangle` (function, line 445) calls 0 linked, 10 skipped (local-receiver 9, external-callee 1)
- `bvh_raycast_matches_linear_scan_on_subdivided_mesh` (function, line 480) calls 4 linked, 3 skipped (local-receiver 2, external-callee 1)
