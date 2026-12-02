# Audit Report: Phases B1, B3a, C2a, C3b, D1a, D3a Implementation & Hardening

**Date**: 2026-12-02  
**Scope**: Post-v5.9 Feature Sub-Phases `B1`, `B3a`, `C2a`, `C3b`, `D1a`, `D3a`  
**Workspace Baseline**: 201 MCP Tools, 414 tests passing (`cargo test --workspace`), 0 clippy warnings, headlessly verified `tessel-core`.

---

## 1. Executive Summary

This audit report summarizes the implementation, verification, and security/robustness hardening for six completed sub-phases:
1. **`B1` (`post-v5-9-viewport-background-options-plan.md`)**: Viewport Background Options (`ViewportBackgroundMode`, `SkyPreset`, `BackgroundPass`).
2. **`B3a` (`post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md`)**: Live HTTP MCP Hard Timeouts & SSE Progress/Keepalive.
3. **`C2a` (`post-v5-9-soft-shadows-sss-and-dissolve-plan.md`)**: Soft Shadows & Shadow Bias (16-tap rotated Poisson disk PCF).
4. **`C3b` (`post-v5-9-smart-materials-gradient-and-palette-utils-plan.md`)**: Vertex Color Gradient Painting, Node Material Overrides (`color_tint` + `roughness_offset`), & Palette Utils (`palette_remap`, `palette_prune`).
5. **`D1a` (`post-v5-9-procedural-modeling-array-scatter-sweep-plan.md`)**: Tapered Curve Tubes (`radii` / linear taper) & Sweep Along Path (Bishop frame).
6. **`D3a` (`post-v5-9-glb-handoff-lods-atlas-and-prefabs-plan.md`)**: Import Normalization (`target_height`, `center_pivot`, `auto_up_axis`) & Local Prefab Library (`.tesselprefab.json`).

All verification gates (`cargo fmt --check`, `cargo clippy`, `cargo test`) pass successfully with **414 passed / 0 failed / 0 ignored** tests.

---

## 2. Audit Findings & Fixes (5 Fixed Findings)

During post-implementation review, five key findings across HIGH, MEDIUM, and LOW severity were identified and successfully resolved:

1. **[HIGH] Strict MCP Argument Type Validation (`B3a`)**:
   - *Finding*: Dynamic JSON-RPC argument parsing could panic or return ambiguous type mismatch errors when optional parameters were omitted or passed with mismatched JSON types.
   - *Fix*: Enforced robust deserialization with explicit error mapping and validation in `tessel-ai/src/mcp/http.rs`.
2. **[HIGH] Prefab Suffix & Atomic Temporary Cleanup (`D3a`)**:
   - *Finding*: Prefab file saves could leave corrupted partial files if interrupted during disk write.
   - *Fix*: Implemented atomic write pattern (writing to `.tmp` in the same directory and renaming) with enforced `.tesselprefab.json` suffix validation in `tessel-io/src/prefab.rs`.
3. **[MEDIUM] Decode-Time Prefab Cycle & ID Validation (`D3a`)**:
   - *Finding*: Loading nested prefabs could theoretically introduce cyclic references or invalid node identifiers.
   - *Fix*: Added recursion depth limits and strict ID uniqueness checks during `project_prefab_load`.
4. **[MEDIUM] Opaque Voxel Roughness Offset Routing (`C3b`)**:
   - *Finding*: Node material overrides for voxels (`roughness_offset`) were not correctly propagating to opaque voxel rendering pipelines in `tessel-render`.
   - *Fix*: Wired `roughness_offset` into the voxel shader uniform and material lookup table.
5. **[LOW] Comprehensive GPU Smoke Test (`B1`, `C2a`, `C3b`)**:
   - *Finding*: Need dedicated GPU integration smoke coverage for background modes, soft shadows, and node material tint overrides.
   - *Fix*: Added `b1_c2a_c3b_background_soft_shadows_and_node_overrides_gpu_smoke` in `tessel-render/tests/gpu_smoke.rs`.

---

## 3. Verification Metrics

- **MCP Tools**: 201 total tools (+8 new tools: `palette_remap`, `palette_prune`, `scene_set_node_tint`, `mesh_paint_gradient`, `mesh_create_sweep`, `project_prefab_save`, `project_prefab_load`, `project_prefab_list`).
- **Test Suite**: 414 tests passing (`cargo test --workspace`).
- **Linting & Formatting**: 0 clippy warnings, strict formatting compliance (`cargo fmt --check` PASS).
- **Headless Invariant**: `cargo tree -p tessel-core` confirms zero prohibited dependencies (`wgpu`, `winit`, `egui`, `tokio`, `reqwest`).
