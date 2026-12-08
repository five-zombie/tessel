# crates/tessel-core/src/scene/scatter.rs

- imports: 7 exact, 0 lazy (7 specifiers unresolved)
- `ScatterRegion` (enum, line 17)
- `ScatterParams` (struct, line 28)
- `ScatterParams.validate` (method, line 51) calls 4 linked, 16 skipped (local-receiver 15, external-callee 1)
- `ScatterResult` (struct, line 97)
- `SplitMix64` (struct, line 104)
- `SplitMix64.new` (method, line 107) calls 0 linked, 1 skipped (external-callee 1)
- `SplitMix64.next_u64` (method, line 111) calls 0 linked, 3 skipped (local-receiver 3)
- `SplitMix64.next_f32` (method, line 120) calls 1 linked, 0 skipped
- `SplitMix64.next_signed` (method, line 126) calls 1 linked, 0 skipped
- `CurveSampler` (struct, line 131)
- `CurveSampler<'a>.new` (method, line 138) calls 0 linked, 6 skipped (local-receiver 6)
- `CurveSampler<'a>.sample` (method, line 153) calls 0 linked, 15 skipped (local-receiver 15)
- `generate_scatter_transforms` (function, line 179) calls 4 linked, 74 skipped (local-receiver 53, external-callee 19, ambiguous-callee 2)
- `scatter_disc_enforces_min_spacing_scale_jitter_and_determinism` (function, line 359) calls 4 linked, 13 skipped (local-receiver 10, external-callee 3)
- `scatter_along_curve_places_within_width_and_snaps_to_surface` (function, line 406) calls 4 linked, 14 skipped (local-receiver 12, external-callee 2)
