# crates/tessel-io/src/project.rs

- imports: 1 exact, 0 lazy (25 specifiers unresolved)
- `default_unit_scale` (function, line 15)
- `ProjectManifest` (struct, line 20)
- `encode_tessel_project` (function, line 31) calls 1 linked, 0 skipped
- `encode_tessel_project_with_thumbnail` (function, line 36) calls 0 linked, 20 skipped (local-receiver 15, external-callee 5)
- `validate_mesh_texture` (function, line 81) calls 0 linked, 16 skipped (external-callee 7, local-receiver 9)
- `validate_loaded_scene` (function, line 110) calls 2 linked, 80 skipped (local-receiver 54, external-callee 26)
- `decode_tessel_project` (function, line 235) calls 1 linked, 22 skipped (external-callee 9, local-receiver 13)
- `save_tessel_project_atomic` (function, line 275) calls 1 linked, 0 skipped
- `save_tessel_project_with_thumbnail` (function, line 280) calls 1 linked, 40 skipped (local-receiver 27, external-callee 13)
- `load_tessel_project` (function, line 338) calls 1 linked, 6 skipped (external-callee 4, local-receiver 2)
- `tessel_project_roundtrip_preserves_scene_and_thumbnail` (function, line 355) calls 6 linked, 15 skipped (local-receiver 11, external-callee 4)
- `tessel_project_zip_is_byte_stable_with_pinned_mtime` (function, line 386) calls 6 linked, 18 skipped (local-receiver 13, external-callee 5)
- `tessel_project_validates_manifest_and_preserves_legacy_v1_compat` (function, line 424) calls 8 linked, 67 skipped (local-receiver 57, external-callee 10)
- `five_layer_4k_pixel_project_roundtrips_compactly_under_scene_json_limit` (function, line 524) calls 4 linked, 20 skipped (local-receiver 18, external-callee 2)
- `pixel_layer_serde_supports_legacy_flat_array_and_rejects_rle_bombs` (function, line 583) calls 7 linked, 17 skipped (local-receiver 14, external-callee 3)
- `mesh_texture_4k_compact_roundtrip_legacy_compat_and_validation` (function, line 684) calls 6 linked, 22 skipped (local-receiver 21, external-callee 1)
- `decode_tessel_project_rejects_corrupt_rig_and_sanitizes_overrides` (function, line 767) calls 2 linked, 9 skipped (local-receiver 9)
