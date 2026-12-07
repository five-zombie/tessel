# crates/tessel-core/src/mesh/preset.rs

- imports: 1 exact, 0 lazy (4 specifiers unresolved)
- `PbrMaterialPreset` (enum, line 11)
- `PbrMaterialPreset.parse` (method, line 30) calls 0 linked, 8 skipped (local-receiver 3, external-callee 5)
- `PbrMaterialPreset.as_str` (method, line 42)
- `PbrMaterialPreset.label` (method, line 53)
- `PbrMaterialPreset.base_color` (method, line 64) calls 5 linked, 0 skipped
- `PbrMaterialPreset.recommended_noise_kind` (method, line 75)
- `PbrMaterialPreset.recommended_bump_strength` (method, line 86)
- `PbrMaterialPreset.to_palette_entry` (method, line 97) calls 3 linked, 5 skipped (local-receiver 5)
- `PbrMaterialPreset.apply_to_palette_entry` (method, line 137) calls 1 linked, 0 skipped
- `PbrMaterialPreset.apply_to_mesh_material` (method, line 150) calls 1 linked, 0 skipped
- `PbrMaterialPreset.to_mesh_material` (method, line 163) calls 2 linked, 0 skipped
- `pbr_presets_roundtrip_parse_and_physical_bounds` (function, line 175) calls 0 linked, 5 skipped (local-receiver 5)
