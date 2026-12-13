# crates/tessel-render/src/static_batch.rs

- imports: 2 exact, 0 lazy (5 specifiers unresolved)
- `CustomStaticBatchKey` (struct, line 16)
- `fnv1a_byte` (function, line 28) calls 0 linked, 2 skipped (local-receiver 2)
- `fnv1a_u64` (function, line 34) calls 1 linked, 1 skipped (local-receiver 1)
- `fnv1a_f32` (function, line 42) calls 0 linked, 4 skipped (local-receiver 3, ambiguous-callee 1)
- `hash_mesh_material_state` (function, line 54) calls 12 linked, 28 skipped (ambiguous-callee 22, local-receiver 6)
- `hash_node_override_full` (function, line 116) calls 0 linked, 1 skipped (ambiguous-callee 1)
- `hash_optional_mesh_texture` (function, line 141) calls 3 linked, 11 skipped (ambiguous-callee 4, local-receiver 7)
- `hash_mesh_texture_set` (function, line 162) calls 7 linked, 7 skipped (local-receiver 7)
- `make_static_custom_batch_draw_id` (function, line 176) calls 6 linked, 12 skipped (ambiguous-callee 5, local-receiver 7)
- `transform_world_normal` (function, line 207) calls 0 linked, 9 skipped (local-receiver 9)
- `bake_studio_vertex_world` (function, line 231) calls 11 linked, 13 skipped (local-receiver 13)
- `extend_baked_indices` (function, line 279) calls 0 linked, 7 skipped (local-receiver 7)
- `bake_studio_vertex_world_preserves_normals_under_non_uniform_scale_and_reflection` (function, line 305) calls 2 linked, 8 skipped (local-receiver 8)
- `extend_baked_indices_flips_triangles_only_on_negative_determinant` (function, line 335) calls 2 linked, 2 skipped (local-receiver 2)
- `custom_static_batch_keys_separate_distinct_materials_and_draw_ids_never_collide` (function, line 347) calls 6 linked, 0 skipped
