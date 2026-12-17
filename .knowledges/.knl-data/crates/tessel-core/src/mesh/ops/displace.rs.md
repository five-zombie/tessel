# crates/tessel-core/src/mesh/ops/displace.rs

- imports: 6 exact, 0 lazy (4 specifiers unresolved)
- `DisplaceNoiseKind` (enum, line 13)
- `DisplaceNoiseKind.parse` (method, line 20) calls 0 linked, 5 skipped (local-receiver 3, external-callee 2)
- `DisplaceNoiseKind.as_str` (method, line 28)
- `DisplaceDirection` (enum, line 39)
- `DisplaceDirection.parse` (method, line 52) calls 0 linked, 8 skipped (local-receiver 3, external-callee 5)
- `DisplaceDirection.as_str` (method, line 63)
- `DisplaceNoiseParams` (struct, line 76)
- `DisplaceNoiseParams.default` (method, line 98)
- `hash_grid_3d` (function, line 129) calls 0 linked, 5 skipped (local-receiver 5)
- `fade` (function, line 141)
- `lerp` (function, line 146)
- `grad_dot` (function, line 151) calls 1 linked, 0 skipped
- `perlin_noise_3d` (function, line 157) calls 18 linked, 4 skipped (local-receiver 4)
- `eval_fbm_3d` (function, line 190) calls 2 linked, 3 skipped (local-receiver 3)
- `displace_mesh_noise` (function, line 223) calls 11 linked, 42 skipped (local-receiver 33, external-callee 9)
- `displace_noise_perlin_and_simplex_are_deterministic_and_bounded` (function, line 367) calls 4 linked, 9 skipped (local-receiver 9)
