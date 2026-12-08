# Tessel Knowledge Base

**Tessel** adalah aplikasi desktop lintas platform (Linux, Windows, macOS) berbasis **Rust** untuk membuat aset **Pixel, Voxel, Low-Poly, dan Karakter** dengan antarmuka studio modern yang sederhana, pipeline export **`.glb`** (dan format 2D/3D lainnya), serta integrasi **Direct AI** dan **MCP (Model Context Protocol)**.

## Struktur Dokumentasi

- **`docs/`** — Dokumen fondasi proyek:
  - `prd.md`: Master Product Requirements Document (visi, ruang lingkup, kebutuhan fungsional & non-fungsional).
  - `blueprint.md`: Arsitektur teknis Pure Rust (`wgpu`, `winit`, `egui`, `tokio`), struktur Cargo workspace, dan aliran data.
  - `conventions.md`: Sistem koordinat 3D/2D (glTF 2.0 right-handed Y-up) dan aturan coding Rust.
  - `file-format-spec.md`: Spesifikasi arsip project `.tessel`, versioning, atomic save, dan crash recovery.
  - `testing-strategy.md`: Strategi unit test, validasi `.glb`, keamanan MCP, dan target benchmark `criterion`.
  - `error-and-logging.md`: Taksonomi error `thiserror` per crate, panic hook, dan local logging.
  - `config-and-mcp-setup.md`: Lokasi config lintas OS, penyimpanan API key OS Keyring, dan panduan koneksi MCP.
  - `release-engineering.md`: Matriks dukungan OS/GPU (`wgpu`), CI packaging, dan checklist QA v5.9 (terverifikasi Linux/Vulkan/Godot).
  - `known-limitations.md`: Status kematangan pasca-`v5.9`, batasan teknis tersisa, dan batasan lingkup (*out of scope*).
  - `plan-model-routing-rule.md`: Executable rule penentuan model (`Neon` vs `Hydrogen`) dan schema attachment untuk dokumen plan.
- **`roadmap/`** — Rencana implementasi bertahap:
  - `plan.md`: Rencana eksekusi milestone Phase 0–7 (v1.0 Foundation).
  - `tini-plan.md`: Status baseline workspace terkini (`v5.9`, **232 MCP tools** / **227 Direct AI**, `v1.0`–`v5.9` + Post-v5.3 Phase A–C + Post-v5.4 Phase F–I + Post-v5.9 Phase J–R + Dynamic Settings Parity `S1–S5` + Completed Sub-Phases **B1–B4, B3a, C2a, C3b, D1a, D3a–D3b: DONE** + **Phase W (`W1–W4`): DONE** + **Audit v5 Remediation (`X1–X6d: DONE`)** + **IBL/Hemisphere & Multi-Light (`C1a–C1b`): DONE** + **Real-Time SSAO (`C1c`: DONE)** + **Soft Shadows, Wrap/SSS & Dissolve (`C2a–C2b`): DONE** + **Post-Process Grading, DoF & Reflections (`C2c–C2d`): DONE** + **Projected Decals & Static Batching (`C2e–C2f`: DONE)** + **Smart Materials, Gradient & Palette Utils (`C3a–C3b`: DONE)** + **Curve Radii, Array & Scatter (`D1a–D1b`: DONE)** + **Mesh Topology, Modifiers & Spatial Edit (`D1c–D1d`: DONE)** + **CSG Boolean, Bridge/Stitch, Sculpt, Polycount Guard, Auto-Unwrap UV & Single-Bounce GI Bake (`D2a–D2d`: DONE)** + **GLB Handoff, Auto-LOD, Texture Atlas & Prefab Library (`D3a–D3b`: DONE)** + **Tessel & Tessel Studio Modular Format (`MF1a–MF6`: DONE)** + **Studio Organizer (`SO1`: DONE, commit `95478d8`)** + **Human-Friendly GUI Ergonomics (`UX1–UX4`: DONE, commits `5620672`, `491abb6`, `df7c000`, `ff1b1a4`)** + **Audit Remaining Closure (`AR1: DONE`, `AR2–AR5: PENDING`)**, **657/657 tests passing**, **32/32 `gpu_smoke`**).
  - `post-v5-3-roadmap-plan.md`: Roadmap terpadu pasca-`v5.3` (`DONE`).
  - `post-v5-4-hardening-and-stabilization-plan.md`: Roadmap pasca-`v5.4` (`DONE`).
  - `post-v5-9-audit-and-polish-plan.md`: Roadmap pasca-`v5.9` (`DONE`).
  - `post-v5-9-floating-rotate-gizmo-plan.md`: Roadmap pasca-`v5.9` (`DONE`).
  - `post-v5-9-rig-connector-groups-and-rig-io-plan.md`: Roadmap pasca-`v5.9` (`DONE`).
  - `post-v5-9-cinematic-hdr-rendering-plan.md`: Roadmap pasca-`v5.9` (`DONE`).
  - `post-v5-9-large-scene-nav-and-shortcuts-plan.md`: Roadmap pasca-`v5.9` (`DONE`).
  - `post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md`: Roadmap pasca-`v5.9` (`DONE` — `S1–S5: DONE`, commit `b4d3ff5`).
  - `external-tester-audit-plan.md`: Roadmap & Plan **External Tester Audit** (`DONE` — T1–T4 selesai, 405/405 tests passing, 9/9 `verify_t3.py` passing, merujuk ke `roasted/phases-t4-a2-a3-b1-b2-audit_v1.md`).
  - `post-v5-9-external-feedback-plan.md`: Indeks **External Feedback (`1.txt`–`9.txt`)** (`DONE` — `A1–A4, B1, B2: DONE`; `B3–D3` dipecah ke 12 tini-plan).
  - `post-v5-9-mcp-workspaces-plan.md`: Roadmap & Plan **MCP Workspaces** (`DONE` — `W1–W4` selesai & diaudit di `roasted/phase-w-mcp-workspaces-audit_v1.md`, 428/428 tests passing).
  - `post-v5-9-audit-v5-remediation-plan.md`: Roadmap & Plan **Full Workspace Audit v5 Remediation** (`DONE` — `X1–X6d: DONE`, diaudit di `roasted/phases-x1-x2-audit_v1.md`, `roasted/phase-x3-audit_v1.md`, `roasted/phases-x4-b2-audit_v1.md`, `roasted/phase-x5a-audit_v1.md`, dan `roasted/phases-x5b-x5c-x6-audit_v1.md`, `452/452` tests passing) hasil kalibrasi `roasted/full-workspace-audit_v5.md` pasca-Phase W.
  - `post-v5-9-viewport-background-options-plan.md`: Roadmap & Plan **Viewport Background Options** (`DONE` — `B1–B4: DONE`, diaudit di `roasted/phases-x4-b2-audit_v1.md`, `roasted/phase-b3-viewport-bg-audit_v1.md`, dan `roasted/phase-b4-viewport-bg-audit_v1.md`, `452/452` tests passing).
  - `post-v5-9-camera-walk-tool-plan.md`: Roadmap & Plan **Camera Walk Tool** (`DONE`).
  - `post-v5-9-tesselstudio-modular-format-plan.md`: **Roadmap & Plan Tessel & Tessel Studio** — Pemisahan GUI `New → Tessel` vs `New → Tessel Studio`, Modular `.tessel` & `.tesselstudio`, `type_file`, Two-Tier `tessel_change`, *Bounded Pan*, `View Renderer` Walkthrough & Optimisasi (`O1`–`O7`, `A1`–`A8`, `B1`–`B8`) (`DONE` — `MF1a–MF6: DONE`, commit `30a1cbb`, `0` `hydrogen` + `0` `neon` tersisa dari `5` `hydrogen` + `9` `neon`; Wave 1, Wave 2, Wave 3 (`MF4a–MF4c`), & Wave 4 (`MF5a–MF6`) selesai; antrean `C1c–D3b` dapat dilanjutkan bila diminta).
  - **Tini-Plans Pecahan External Feedback**:
    - `post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md` (`DONE` — `B3a–B3b: DONE`)
    - `post-v5-9-ibl-hemisphere-and-multi-light-plan.md` (`C1a: DONE; C1b: DONE`)
    - `post-v5-9-realtime-ssao-plan.md` (`C1c: DONE`, commit `ee9c76c`)
    - `post-v5-9-soft-shadows-sss-and-dissolve-plan.md` (`C2a–C2b: DONE`, commit `0e9cb7e`)
    - `post-v5-9-post-process-grading-dof-and-reflections-plan.md` (`C2c–C2d: DONE`, commit `354388d`)
    - `post-v5-9-decals-and-static-batching-plan.md` (`C2e–C2f: DONE`, commit `47cc0f7`)
    - `post-v5-9-smart-materials-gradient-and-palette-utils-plan.md` (`C3a–C3b: DONE`, commit `123a419`)
    - `post-v5-9-procedural-modeling-array-scatter-sweep-plan.md` (`D1a–D1b: DONE`, commit `ca13c6c` for `D1b`)
    - `post-v5-9-mesh-topology-modifiers-and-spatial-edit-plan.md` (`D1c–D1d: DONE`, commit `ca13c6c`)
    - `post-v5-9-csg-sculpt-remesh-and-billboards-plan.md` (`D2a–D2b: DONE`, commit `b49a4a6`)
    - `post-v5-9-auto-unwrap-gi-bake-and-polyguard-plan.md` (`D2c: DONE`, commit `3f3edb8`; `D2d: DONE`, commit `2a1720d`)
    - `post-v5-9-glb-handoff-lods-atlas-and-prefabs-plan.md` (`D3a–D3b: DONE`, commit `f2ea645`)
  - `post-v5-9-studio-organizer-and-strict-group-import-plan.md`: **TesselStudio Strict Group Import & Right-Sidebar Scene Organizer** (`PARTIAL` — `SO1: DONE` [commit `95478d8`], `SO2–SO3: PENDING` (`hydrogen`): invarian wajib `MainGroup -> ChildGroup -> Object` untuk import `.tessel`/`.obj`/`.glb` di `TesselStudio`, pelebaran sidebar kanan, checkbox `[ ]` per `Main Group`/`Child Group`, elipsis `...` + hover tooltip, serta *hide* & *delete*).
  - `post-v5-9-human-friendly-gui-ergonomics-plan.md`: **Human-Friendly GUI Editing, Viewport Gizmos & Poly Edit Mode** (`DONE` — `UX1–UX4: DONE` [commits `5620672`, `491abb6`, `df7c000`, `ff1b1a4`]: koeksistensi kamera & gizmo + planar handles + sumbu kamera bisa digeser, gizmo 3D `SceneLight` + Sun aktif di *Render Preview*, `Object Mode` vs `Edit Mode (Vertex/Edge/Face)`, serta interactive drag `Extrude`/`Inset`/`Bevel`/`Loop Cut` & paritas edit/sculpt/UV/remesh).
  - `post-v5-9-studio-ui-layout-and-view-menu-plan.md`: **Studio UI Layout, View Menu Checkboxes & Panel Ergonomics** (`PENDING` — `UL1–UL4: hydrogen`: menu bar `File | Edit | View | Help` dengan sub-menu checkbox panel/overlay + workspace presets, sidebar kiri slim/collapsible, sidebar kanan berbasis tab modular, serta Viewport HUD minimalis & toggleable).
  - `post-v5-9-audit-remaining-closure-and-enhancements-plan.md`: **Audit Remaining Closure & Enhancements** (`IN_PROGRESS` — `AR1: DONE` [`hydrogen`, audit formal `au-001`–`au-003` & `au-005`–`au-028` & `knl-view sources sync` sinkron, **657/657 tests passing**], `AR2–AR5: PENDING` [`neon`]).
- **`futures/`** — Milestone pasca-v1.0 (`v1.1`–`v5.9` selesai).
- **`roasted/`** — Artefak audit teknis, evaluasi studio, penutupan gap MCP, termasuk laporan audit implementasi & performa terbaru [`roasted/phase-mf1c-audit_v1.md`](./roasted/phase-mf1c-audit_v1.md) (`MF1c` `CLOSED`), [`roasted/phases-mf1a-mf1b-audit_v1.md`](./roasted/phases-mf1a-mf1b-audit_v1.md) (`MF1a–MF1b` `CLOSED`), [`roasted/gui-tessel-vs-tesselstudio-workspace-and-poly-tiers_v1.md`](./roasted/gui-tessel-vs-tesselstudio-workspace-and-poly-tiers_v1.md) (`CLOSED / FIXED` di `MF5d`), [`roasted/deep-crate-and-pipeline-optimizations_v1.md`](./roasted/deep-crate-and-pipeline-optimizations_v1.md) (`B1`–`B8`, `CLOSED / FIXED` di `MF1b`–`MF6`), [`roasted/full-sources-structural-optimizations_v1.md`](./roasted/full-sources-structural-optimizations_v1.md) (`A1`–`A8`, `CLOSED / FIXED` di `MF1a`–`MF4b`), [`roasted/runtime-gpu-and-spatial-optimizations_v1.md`](./roasted/runtime-gpu-and-spatial-optimizations_v1.md) (`O1`–`O7`, `CLOSED / FIXED` di `MF1a`–`MF4c`), [`roasted/unbounded-pan-and-bottom-right-camera-helpers_v1.md`](./roasted/unbounded-pan-and-bottom-right-camera-helpers_v1.md) (`CLOSED / FIXED` di `MF5a`), [`roasted/modular-studio-format-and-per-ref-render_v1.md`](./roasted/modular-studio-format-and-per-ref-render_v1.md) (`CLOSED / FIXED` di `MF1c`–`MF6`), [`roasted/mcp-tunnel-connecting-latency_v1.md`](./roasted/mcp-tunnel-connecting-latency_v1.md) (`CLOSED / FIXED` di `MF4b`–`MF6`), [`roasted/phase-c1b-multi-light-audit_v1.md`](./roasted/phase-c1b-multi-light-audit_v1.md), [`roasted/phase-c1a-ibl-hemisphere-audit_v1.md`](./roasted/phase-c1a-ibl-hemisphere-audit_v1.md), [`roasted/phase-b4-viewport-bg-audit_v1.md`](./roasted/phase-b4-viewport-bg-audit_v1.md), [`roasted/phases-x4-b2-audit_v1.md`](./roasted/phases-x4-b2-audit_v1.md), [`roasted/phase-x5a-audit_v1.md`](./roasted/phase-x5a-audit_v1.md), [`roasted/phase-b3-viewport-bg-audit_v1.md`](./roasted/phase-b3-viewport-bg-audit_v1.md), [`roasted/phases-x5b-x5c-x6-audit_v1.md`](./roasted/phases-x5b-x5c-x6-audit_v1.md), [`roasted/phase-x3-audit_v1.md`](./roasted/phase-x3-audit_v1.md), [`roasted/phases-x1-x2-audit_v1.md`](./roasted/phases-x1-x2-audit_v1.md), [`roasted/phase-w-mcp-workspaces-audit_v1.md`](./roasted/phase-w-mcp-workspaces-audit_v1.md), [`roasted/phases-t4-a2-a3-b1-b2-audit_v1.md`](./roasted/phases-t4-a2-a3-b1-b2-audit_v1.md), dan [`roasted/phases-b1-b3a-c2a-c3b-d1a-d3a-audit_v1.md`](./roasted/phases-b1-b3a-c2a-c3b-d1a-d3a-audit_v1.md).
- **`features/`** — Spesifikasi detail & rencana implementasi per domain fitur.
- **`design/`** — Design system & referensi visual UI (**Tactile Precision Studio**).
