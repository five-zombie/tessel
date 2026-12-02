# Roadmap & Plan

Indeks rencana pengembangan bertahap untuk **Tessel**:

- [`plan.md`](./plan.md) — Milestone engineering dari Phase 0 (Fondasi Workspace) hingga Phase 7 (v1.0 Foundation).
- [`tini-plan.md`](./tini-plan.md) — Status baseline workspace terkini (`v5.9`, 174 MCP tools, `v1.0`–`v5.9` + Post-v5.3 Phase A–C + Post-v5.4 Phase F–I + Post-v5.9 Phase J–R + Dynamic Settings Parity **S1** selesai; **S2–S5** `PENDING`).
- [`post-v5-3-roadmap-plan.md`](./post-v5-3-roadmap-plan.md) — Roadmap terpadu pasca-`v5.3` (`DONE` — Phase A–C & `v5.4` selesai; sisa `E3`/`E4`/`E6`–`E8` & `v5.5`–`v5.9` diselesaikan melalui `post-v5-4-hardening-and-stabilization-plan.md`).
- [`post-v5-4-hardening-and-stabilization-plan.md`](./post-v5-4-hardening-and-stabilization-plan.md) — Roadmap pasca-`v5.4` (`DONE` — Phase F–I selesai) hasil sintesis seluruh audit, limitasi, dan sisa item `PROPOSED`, dengan evaluasi routing `plan-model-routing-v1`.
- [`post-v5-9-audit-and-polish-plan.md`](./post-v5-9-audit-and-polish-plan.md) — Roadmap pasca-`v5.9` (`DONE` — Phase J–M selesai) hasil sintesis sisa temuan audit (`full-workspace-audit_v3.md`) dan limitasi opsional (`known-limitations.md`), dengan evaluasi routing `plan-model-routing-v1`.
- [`post-v5-9-ux-and-ergonomics-plan.md`](./post-v5-9-ux-and-ergonomics-plan.md) — Roadmap pasca-`v5.9` (`DONE` — Phase N–P selesai: Studio UX, POV Gizmo, Mode Switch Dialog, Select/Place/Rotate Gizmo, New Project & Save/Save As, serta sisa ergonomi MCP), dengan evaluasi routing `plan-model-routing-v1`.
- [`post-v5-9-floating-rotate-gizmo-plan.md`](./post-v5-9-floating-rotate-gizmo-plan.md) — Roadmap pasca-`v5.9` (`DONE`, `required_model: neon`): penggantian 3-ring wireframe rotate gizmo menjadi **Floating Circular Trackball Disc** (fill putih semi-transparan saat di-press), **4 child floating pills** (`Free`/`X`/`Y`/`Z`), dan **angle ruler** di kanan bawah viewport.
- [`post-v5-9-rig-connector-groups-and-rig-io-plan.md`](./post-v5-9-rig-connector-groups-and-rig-io-plan.md) — Roadmap pasca-`v5.9` (`DONE`, `required_model: neon`): **Character Rig Target Connector** (`unrigged_nodes` / `should_skin_node` lintas viewport & glTF), **Outliner Group Hierarchy** (`CreateGroupNode` / `SetNodeParent` tree UI), serta **Custom Rig Builder + Standalone Rig Export/Import** (`.tesselrig.json` & `.glb` skeleton).
- [`post-v5-9-cinematic-hdr-rendering-plan.md`](./post-v5-9-cinematic-hdr-rendering-plan.md) — Roadmap pasca-`v5.9` (`DONE`, `required_model: neon`): **Cinematic HDR Rendering Pipeline** (`Rgba16Float` offscreen HDR, Palette Material LUT `256×1`, Dual-Kawase Bloom, Glass Refraction + Fresnel + Back-to-Front Sorting, Forward Distance & Height Fog, ACES Filmic, serta dampak & kontrol penuh pada Voxel, Low-Poly, glTF 2.0, MCP, dan GUI).
- [`post-v5-9-large-scene-nav-and-shortcuts-plan.md`](./post-v5-9-large-scene-nav-and-shortcuts-plan.md) — Roadmap pasca-`v5.9` (`DONE` — `Q1: neon`, `Q2/Q3/R1/R2: hydrogen`): **Large-Scene Camera/Sun Navigation & Shortcut Keys Modal** (batas jarak `OrbitCamera` adaptif `1000m`, radius Sun adaptif, jarak `showcase_camera`, ergonomi Pan 3D + Focus `F`, dan modal daftar semua shortcut key).
- [`post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md`](./post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md) — Roadmap pasca-`v5.9` (`IN_PROGRESS` — `S1–S4: DONE`, `S5: PENDING` (`neon`)): **Dynamic Settings, Hardcode Removal & GUI↔MCP 1:1 Parity** (penutupan audit v4, panel GUI untuk fitur `SceneState`/MCP, environment/lighting/grid/Sumi-e dinamis, mesh/export options, dan character/IK/cloth GUI).
- [`external-tester-audit-plan.md`](./external-tester-audit-plan.md) — Roadmap & Plan **External Tester Audit** (`PENDING` — `T1–T3: hydrogen`, `T4: neon`: penyiapan *tester kit* & *clean-machine packaging*, audit *black-box* GUI lintas 4 mode & *crash recovery*, audit klien MCP eksternal & interop `.glb` lintas engine, serta *triage* & *remediation* lintas crate).
- [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) — Indeks **External Feedback (`1.txt`–`9.txt`)** (`DONE` — `A1–A4, B1, B2: DONE`; sisa `B3–D3` dipecah ke 12 tini-plan di bawah).
- [`post-v5-9-mcp-workspaces-plan.md`](./post-v5-9-mcp-workspaces-plan.md) — Roadmap & Plan **MCP Workspaces** (`PENDING` — `W1, W3a: hydrogen`; `W2, W3b, W4: neon`).
- [`post-v5-9-viewport-background-options-plan.md`](./post-v5-9-viewport-background-options-plan.md) — Roadmap & Plan **Viewport Background Options** (`PENDING` — `B1, B2, B4: neon`, `B3: hydrogen`).
- [`post-v5-9-camera-walk-tool-plan.md`](./post-v5-9-camera-walk-tool-plan.md) — Roadmap & Plan **Camera Walk Tool** (`PENDING` — `CW1–CW2: hydrogen`).
- **Tini-Plans Pecahan External Feedback (`B3–D3`, `PENDING`)**:
  - [`post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md`](./post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md) (`B3a–B3b: neon`)
  - [`post-v5-9-ibl-hemisphere-and-multi-light-plan.md`](./post-v5-9-ibl-hemisphere-and-multi-light-plan.md) (`C1a–C1b: neon`)
  - [`post-v5-9-realtime-ssao-plan.md`](./post-v5-9-realtime-ssao-plan.md) (`C1c: neon`)
  - [`post-v5-9-soft-shadows-sss-and-dissolve-plan.md`](./post-v5-9-soft-shadows-sss-and-dissolve-plan.md) (`C2a–C2b: neon`)
  - [`post-v5-9-post-process-grading-dof-and-reflections-plan.md`](./post-v5-9-post-process-grading-dof-and-reflections-plan.md) (`C2c–C2d: neon`)
  - [`post-v5-9-decals-and-static-batching-plan.md`](./post-v5-9-decals-and-static-batching-plan.md) (`C2e–C2f: neon`)
  - [`post-v5-9-smart-materials-gradient-and-palette-utils-plan.md`](./post-v5-9-smart-materials-gradient-and-palette-utils-plan.md) (`C3a–C3b: neon`)
  - [`post-v5-9-procedural-modeling-array-scatter-sweep-plan.md`](./post-v5-9-procedural-modeling-array-scatter-sweep-plan.md) (`D1a–D1b: neon`)
  - [`post-v5-9-mesh-topology-modifiers-and-spatial-edit-plan.md`](./post-v5-9-mesh-topology-modifiers-and-spatial-edit-plan.md) (`D1c–D1d: neon`)
  - [`post-v5-9-csg-sculpt-remesh-and-billboards-plan.md`](./post-v5-9-csg-sculpt-remesh-and-billboards-plan.md) (`D2a–D2b: neon`)
  - [`post-v5-9-auto-unwrap-gi-bake-and-polyguard-plan.md`](./post-v5-9-auto-unwrap-gi-bake-and-polyguard-plan.md) (`D2c–D2d: neon`)
  - [`post-v5-9-glb-handoff-lods-atlas-and-prefabs-plan.md`](./post-v5-9-glb-handoff-lods-atlas-and-prefabs-plan.md) (`D3a–D3b: neon`)
