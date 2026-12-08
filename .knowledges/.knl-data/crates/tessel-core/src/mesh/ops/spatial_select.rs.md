# crates/tessel-core/src/mesh/ops/spatial_select.rs

- imports: 6 exact, 0 lazy (2 specifiers unresolved)
- `MeshSpatialFilter` (struct, line 15)
- `MeshSpatialFilter.default` (method, line 25)
- `MeshSpatialFilter.is_active` (method, line 35) calls 0 linked, 2 skipped (local-receiver 2)
- `MeshSpatialFilter.validate` (method, line 39) calls 3 linked, 7 skipped (local-receiver 6, external-callee 1)
- `parse_facing_direction` (function, line 58) calls 0 linked, 9 skipped (local-receiver 3, external-callee 6)
- `face_centroid_and_normal` (function, line 70) calls 0 linked, 10 skipped (local-receiver 9, external-callee 1)
- `select_faces_by_filter` (function, line 99) calls 1 linked, 10 skipped (local-receiver 8, ambiguous-callee 1, external-callee 1)
- `select_vertices_by_filter` (function, line 130) calls 1 linked, 26 skipped (local-receiver 21, external-callee 4, ambiguous-callee 1)
- `spatial_filter_selects_cube_top_face_and_top_vertices` (function, line 189) calls 8 linked, 5 skipped (local-receiver 4, external-callee 1)
