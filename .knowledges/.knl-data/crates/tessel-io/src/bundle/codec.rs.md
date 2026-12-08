# crates/tessel-io/src/bundle/codec.rs

- imports: 2 exact, 0 lazy (10 specifiers unresolved)
- `encode_msgpack_named` (function, line 62) calls 0 linked, 2 skipped (external-callee 1, local-receiver 1)
- `compress_zstd` (function, line 67) calls 0 linked, 4 skipped (local-receiver 2, external-callee 2)
- `encode_msgpack_zstd` (function, line 78) calls 2 linked, 0 skipped
- `decompress_zstd_bounded` (function, line 85) calls 1 linked, 8 skipped (local-receiver 5, external-callee 3)
- `decode_msgpack_zstd` (function, line 100) calls 1 linked, 2 skipped (external-callee 1, local-receiver 1)
- `decode_msgpack_zstd_with_budgets` (function, line 110) calls 1 linked, 4 skipped (local-receiver 3, external-callee 1)
- `fnv1a_64` (function, line 124) calls 0 linked, 2 skipped (local-receiver 2)
- `read_regular_file_bounded` (function, line 134) calls 3 linked, 10 skipped (external-callee 6, local-receiver 4)
- `is_regular_non_symlink_file` (function, line 159) calls 0 linked, 6 skipped (local-receiver 5, external-callee 1)
- `ensure_real_dir_inside_bundle` (function, line 167) calls 5 linked, 25 skipped (local-receiver 14, external-callee 11)
- `validate_single_entry_file` (function, line 225) calls 3 linked, 16 skipped (local-receiver 11, external-callee 5)
- `allocate_entry_filename` (function, line 262) calls 0 linked, 22 skipped (local-receiver 22)
- `read_legacy_zip_archive_bytes` (function, line 308) calls 0 linked, 34 skipped (external-callee 15, local-receiver 19)
- `detect_legacy_zip_archive` (function, line 362) calls 1 linked, 2 skipped (external-callee 1, local-receiver 1)
