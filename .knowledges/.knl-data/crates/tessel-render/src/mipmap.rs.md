# crates/tessel-render/src/mipmap.rs

- imports: 0 exact, 0 lazy (1 specifier unresolved)
- `MipmapFilter` (enum, line 11)
- `srgb_u8_to_linear_lut` (function, line 20) calls 0 linked, 5 skipped (external-callee 1, local-receiver 4)
- `linear_to_srgb_u8` (function, line 37) calls 0 linked, 4 skipped (local-receiver 4)
- `compute_mip_level_count` (function, line 49) calls 0 linked, 2 skipped (local-receiver 2)
- `generate_rgba_mip_chain` (function, line 61) calls 5 linked, 44 skipped (local-receiver 44)
- `compute_mip_level_count_matches_webgpu_dimensions` (function, line 180)
- `srgb_mipmap_chain_preserves_linear_energy_on_checkerboard` (function, line 190) calls 1 linked, 1 skipped (local-receiver 1)
- `normal_map_mipmap_chain_renormalizes_vectors_and_handles_npot` (function, line 213) calls 1 linked, 6 skipped (local-receiver 6)
