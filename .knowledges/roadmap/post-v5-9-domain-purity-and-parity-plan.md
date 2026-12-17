# Post-v5.9 Domain Purity, Tier Enforcement & GUI-MCP Parity Plan

**Status:** `DONE` (`DP1–DP6: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`DP1`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-ai`, `tessel-render`, `tessel-app`], `contract_change: true`, `complexity: medium`, `risk: low` — perbaikan bug `P1` dari roast: `method`/`mode` & schema `voxel`, `voxel_import` palette+volume, `hover_voxel` transform, serta guard tier `guards.rs` & `Scene Budget` GUI).
> - **`DP2`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: medium`, `risk: low` — penegakan 4 tier Poly di GUI, isolasi cross-feature `LowPoly` vs `LowMidPoly`..`MidHighPoly`, pembersihan bocoran rig di Poly, & UI kontrol modifier/decimate).
> - **`DP3`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-app`, `tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — ergonomi sculpting Voxel GUI [drag stroke, `BoxFill` + symmetry, shortcuts, Inspector Voxel, remesh params, pixel-to-voxel depth] + perluasan tool MCP `voxel`).
> - **`DP4`**: Wajib **`neon`** (`crates_touched: 4` [`tessel-core`, `tessel-render`, `tessel-io`, `tessel-app`], `contract_change: true`, `complexity: high`, `risk: high` — pemisahan Rig/Animation Voxel [default rigid segment + frame-swap] vs Poly [tier-based skinning/morphs], serta re-homing operasi volumetrik SDF dari domain Poly).
> - **`DP5`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-app`, `tessel-ai`], `contract_change: true`, `complexity: high`, `risk: high` — pemisahan `SceneAnimation` dari `CharacterRig`, GUI parity fitur Character/Mixamo, IK viewport drag, dan upgrade `timeline.rs` menjadi multi-track **Scene Timeline / Dope Sheet / NLE**).
> - **`DP6`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-app`, `tessel-ai`], `contract_change: false`, `complexity: low`, `risk: low` — kelengkapan schema `grouped.rs` `mesh_create`/`mesh_edit`, unit tests, `gpu_smoke`, & quality gates).

---

## 1. Sumber Audit (Roasted)

Plan ini disusun langsung dari 4 artefak audit di `.knowledges/roasted/`:
1. [voxel-domain-gui-mcp-gaps_v1.md](../roasted/voxel-domain-gui-mcp-gaps_v1.md) (`VX-01`..`VX-08`)
2. [poly-tiers-gui-mcp-gaps_v1.md](../roasted/poly-tiers-gui-mcp-gaps_v1.md) (`PL-01`..`PL-08`)
3. [character-timeline-gui-mcp-gaps_v1.md](../roasted/character-timeline-gui-mcp-gaps_v1.md) (`CH-01`..`CH-07`)
4. [rig-animation-voxel-vs-poly-parity_v1.md](../roasted/rig-animation-voxel-vs-poly-parity_v1.md) (`RV-01`..`RV-04`)

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **DP1** | **P1 Bug & Guard Parity**: `VX-01`, `VX-02`, `VX-03`, `PL-02`, `PL-03` | 3 (`ai`, `render`, `app`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **DP2** | **Poly 4-Tier GUI Enforcement & Purity**: `PL-01`, `PL-05`, `PL-07` | 1 (`app`) | `false` | `medium` | `low` | **`hydrogen`** | Medium | `DONE` |
| **DP3** | **Voxel GUI Ergonomics & MCP Tools**: `VX-04`..`VX-08` | 3 (`core`, `app`, `ai`) | `true` | `medium` | `low` | **`neon`** | High | `DONE` |
| **DP4** | **Rig Voxel vs Poly Separation & SDF Re-homing**: `PL-06`, `RV-01`..`RV-04` | 4 (`core`, `render`, `io`, `app`) | `true` | `high` | `high` | **`neon`** | High | `DONE` |
| **DP5** | **Character Parity & Scene Timeline NLE**: `CH-01`, `CH-03`..`CH-07` | 5 (`core`, `render`, `io`, `ai`, `app`) | `true` | `high` | `high` | **`neon`** | High | `DONE` |
| **DP6** | **Grouped Schema Polish & Workspace Quality Gates**: `PL-04`, `PL-08` | 3 (`core`, `app`, `ai`) | `false` | `low` | `low` | **`neon`** | Low | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase DP1 — P1 Bug Fixes & Guard Parity (`neon`) — `DONE`
- **Status:** `DONE` (verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: `760/760` passed, `36/36` `gpu_smoke`).
- **Targets:** `VX-01`, `VX-02`, `VX-03`, `PL-02`, `PL-03`.
1. **`crates/tessel-ai/src/translator/voxel.rs` & `tools/grouped.rs`**:
   - Terima `method` sebagai alias `mode` pada `voxel_convert_to_lowpoly`; lengkapi skema grouped `voxel` (`hollow`, `center` bertipe `integer`, `smooth_strength`, `preserve_volume`, `smooth_shading`, `auto_smooth_angle_deg`, `max_triangles`, `sharp_features`, `qef_threshold`).
   - Perbaiki `voxel_import` agar menggunakan `Command::ImportVoxelVolume` (tanpa terpotong `MAX_BATCH_VOXELS`) dan menerapkan palette `.vox` ke scene.
2. **`crates/tessel-render/src/overlay_pass.rs`**:
   - Kalikan `hover_voxel` box lines dengan `scene.node_world_matrix(active_voxel_node)` agar overlay tetap akurat saat `VoxelVolume` ditransformasi.
3. **`crates/tessel-ai/src/translator/guards.rs` & `crates/tessel-app/src/ui/inspector.rs`, `toolbar.rs`**:
   - Perluas `validate_poly_tier_tool_limits` agar mengecek `max_triangles_per_mesh()` pada seluruh tool pembuat/pengganda poligon (`mesh_subdivide_face`, `mesh_boolean`, `mesh_bridge`, `mesh_bevel`, `mesh_extrude_face`, `mesh_create_terrain/lathe/loft/sweep/curve_tube`, `mesh_array_*`, `mesh_solidify_shell`, `mesh_fracture_voronoi`, `mesh_displace_noise`).
   - Hubungkan `show_scene_budget_section` (`inspector.rs`) dan `ToolbarAction::Smooth` (`toolbar.rs`) ke `scene.single_asset_type_file().max_triangles_per_mesh()` alih-alih hardcoded `50_000` / `None`.

### Fase DP2 — Poly 4-Tier GUI Enforcement & Purity (`hydrogen`)
- **Status:** `DONE` (verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: `762/762` passed, `36/36` `gpu_smoke`, `knl-view sources sync`).
- **Targets:** `PL-01`, `PL-05`, `PL-07`.
1. **`crates/tessel-app/src/ui/toolbar.rs`, `inspector.rs`, `inspector_s4.rs`**:
   - Terapkan gating `GroupTypeFile`: nonaktifkan `Sculpt`, `Smooth`, dan `Subdiv Face` pada tier `LowPoly` (`allows_dense_sculpt_or_smooth_subdivide() == false`), batasi level `Smooth` sesuai `max_smooth_subdivide_levels()`, dan bedakan opsi shading/map baking antara `LowPoly` vs `LowMidPoly`..`MidHighPoly`.
   - Tambahkan kontrol ratio untuk `Decimate`, UI untuk fitur Poly yang sudah ada di core (`Solidify`, `Displace Noise`, `Nonlinear Deform`, `Set Origin`, `Array`), serta opsi pindah/downgrade tier di `studio_panel.rs` jika jumlah segitiga memenuhi cap target.
2. **`crates/tessel-app/src/input.rs`, `timeline.rs`, `inspector.rs`**:
   - Isolasi playback rig (`Space`, `Left/Right`, `Home`), *Character Timeline*, dan `show_node_transform_quick_key` dari `AppMode::LowPoly` agar tidak membocorkan kontrol animasi karakter ke editor mesh.

### Fase DP3 — Voxel GUI Ergonomics, Inspector & MCP Tools (`neon`) — `DONE`
- **Status:** `DONE` (verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: `768/768` passed, `36/36` `gpu_smoke`, `knl-view sources sync`; 16 grouped domain tools / 267 legacy tools including 17 `voxel` actions).
- **Targets:** `VX-04`, `VX-05`, `VX-06`, `VX-07`, `VX-08`.
1. **`crates/tessel-app/src/ui/viewport.rs`, `toolbar.rs`, `inspector.rs`, `input.rs`, `shortcuts_dialog.rs`**:
   - Tambahkan continuous drag stroke untuk `Place`, `Erase`, dan `Paint`; jadikan `BoxFill` mendukung drag-to-box / ukuran X-Y-Z + `hollow` + `voxel_symmetry` + preview ghost volume.
   - Tambahkan section Inspector khusus Voxel (`voxel_count`, `chunk_count`, bounds min/max, peringatan batas `> 256` untuk `.vox` & `> 513` untuk greedy mesh), keyboard shortcuts untuk `VoxelTool` & mirror `X/Y/Z`, kontrol `sharp_features` / `qef_threshold` remesh, serta input `depth` (`1..=32`) pada `ConvertPixelToVoxel`.
   - Pisahkan kontrol rig/timeline dan opsi konversi Low-Poly keluar dari area sculpting inti `AppMode::Voxel`.
2. **`crates/tessel-core/src/voxel/` & `crates/tessel-ai/src/tools/`, `translator/voxel.rs`**:
   - Tambahkan tool/action Voxel: `read_voxels` / `sample_slice`, `fill_cylinder`, `draw_line` (3D Bresenham), `flood_fill`, `replace_color`, `hollow`, `mirror_volume`, `rotate_90`, dan `export` `.vox` langsung (`node_id`-scoped).

### Fase DP4 — Rig Voxel vs Poly Separation & Volumetric Re-homing (`neon`) — `DONE`
- **Status:** `DONE` (verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: `774/774` passed, `36/36` `gpu_smoke`, `cargo tree -p tessel-core --depth 1` headless, `knl-view sources sync`; 16 grouped domain tools / 271 legacy tools).
- **Targets:** `PL-06`, `RV-01`, `RV-02`, `RV-03`, `RV-04`.
1. **`crates/tessel-core/src/character/`, `tessel-render/src/viewport.rs`, `tessel-app/src/ui/inspector.rs`**:
   - Jadikan *Rigid Segment Binding* (`bind_node`) sebagai default untuk `VoxelVolume` pada `CharacterRig` (matikan smooth auto-skinning default pada voxel agar blok kubus tidak terdistorsi; jadikan opt-in eksplisit).
   - Tambahkan fitur khas Voxel Rig: *Per-Region Bone Assignment / Auto-Split* dan pondasi *Voxel Frame-Swap / Flipbook*.
   - Sesuaikan `Skinned by Rig` & daftar target rig di GUI agar membedakan target `LowPolyMesh` vs rigid `VoxelVolume`, serta bedakan kapabilitas Weight Paint (`Mirror X`, `Smooth`, `Normalize`) & Morph Targets per tier Poly.
2. **`crates/tessel-core/` & `crates/tessel-ai/`**:
   - Re-home atau kelompokkan ulang operasi volumetrik SDF (`MeshBridgeMode::VoxelRemesh`, `sdf_cutout`) dan simulasi (`simulate_rope_whip`) agar batas domain Poly vs Voxel/Physics bersih.

### Fase DP5 — Character GUI Parity & Multi-Track Scene Timeline NLE (`neon`) — `DONE`
- **Status:** `DONE` (verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`: `778/778` passed, `36/36` `gpu_smoke`, `cargo tree -p tessel-core --depth 1` headless, `knl-view sources sync`; 17 grouped domain tools / 285 legacy tools including dedicated `scene_anim` domain tool and `character_anim::retarget_mixamo`).
- **Targets:** `CH-01`, `CH-03`, `CH-04`, `CH-05`, `CH-06`, `CH-07`.
1. **`crates/tessel-core/src/scene/` & `tessel-ai/`**:
   - Pisahkan `SceneClip` (`NodeTransformTrack`, `VisibilityTrack`, `CameraTrack`, `Events`) ke level `SceneState` (independen dari `CharacterRig`) dan pisahkan tool `scene_anim` dari `character_anim`.
2. **`crates/tessel-app/src/ui/timeline.rs`**:
   - Upgrade dari single-row `54px` scrubber + `130px` drawer menjadi multi-track **Scene Timeline (Dope Sheet + NLE Clip Blocks)**: track per Bone/Node/Visibility/ParentSwitch/Morph/Camera/Event, drag/multi-select keyframe, visual clip blend (`Override`/`Additive`), dan mini curve editor untuk `CubicBezier`.
3. **`crates/tessel-app/src/ui/inspector_s5.rs`, `toolbar.rs`, `viewport.rs`, `tessel-ai/`**:
   - Ekspos ke GUI: `generate_gait_clip`, `generate_action_clip`, `apply_anatomical_limits`, `evaluate_balance`, `create_bone_grid`, `stick_gizmo_pose`, serta `retarget_clip_from_mixamo` (GUI + MCP).
   - Tambahkan viewport IK handle drag, 3D onion skinning, multi-rig management UI, dan perbaiki tombol `+` Outliner pada `AppMode::Character`.

### Fase DP6 — Schema Polish & Workspace Quality Gates (`neon`) — `DONE`
- **Status:** `DONE` (verified: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`: `781/781` passed, `36/36` `gpu_smoke`, `cargo tree -p tessel-core --depth 1` headless, `knl-view sources sync`; 17 grouped domain tools / 285 legacy tools).
- **Targets:** `PL-04`, `PL-08`.
1. **`crates/tessel-ai/src/tools/grouped.rs`, `tools/mod.rs`, `direct/mod.rs`**:
   - Lengkapi parameter spesifik pada `inputSchema` `mesh_edit` & `mesh_create`; tambahkan dukungan tier-aware filtering/annotations untuk Direct AI dan MCP `tools/list`.
2. **Quality Gates**:
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - `knl-view sources sync`
