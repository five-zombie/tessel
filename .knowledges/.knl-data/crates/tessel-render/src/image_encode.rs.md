# crates/tessel-render/src/image_encode.rs

- imports: 1 exact, 0 lazy (9 specifiers unresolved)
- `ImageOutputFormat` (enum, line 12)
- `ImageOutputFormat.parse` (method, line 20) calls 0 linked, 6 skipped (local-receiver 3, external-callee 3)
- `ImageOutputFormat.mime_type` (method, line 29)
- `ImageOutputFormat.extension` (method, line 37)
- `ImageOutputFormat.label` (method, line 45)
- `encode_rgba_image` (function, line 56) calls 2 linked, 33 skipped (local-receiver 24, external-callee 9)
- `resize_rgba_image` (function, line 119) calls 1 linked, 21 skipped (local-receiver 15, external-callee 6)
- `compose_rgba_grid_2x2` (function, line 151) calls 2 linked, 41 skipped (local-receiver 33, external-callee 8)
- `encodes_png_jpeg_and_webp_with_valid_magic_bytes` (function, line 226) calls 3 linked, 4 skipped (local-receiver 4)
- `ar5_lossy_webp_respects_quality_and_compresses_smaller_than_lossless` (function, line 240) calls 3 linked, 10 skipped (local-receiver 10)
- `composes_2x2_grid_with_expected_dimensions` (function, line 291) calls 1 linked, 2 skipped (local-receiver 2)
