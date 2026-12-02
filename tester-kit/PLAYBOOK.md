# Tessel External Tester Playbook & Scope Guard

This playbook defines the structured black-box verification matrix for **Tessel (v5.9 baseline)**.

---

## 1. Scope Guard (Known Limitations — Do NOT File as Bugs)

Before testing, review these **intentional by-design boundaries** (`.knowledges/docs/known-limitations.md`):

1. **No Runtime Game-Engine Physics / Ragdoll / Collision**: No gravity solver, jiggle/spring runtime, or collision response. Deterministic secondary deformation (Bone Grid cloth, Proxy Cage, Morph Targets, VAT) is supported instead.
2. **No Runtime Particle / Trail VFX Emitters**: Use `mesh_create_ribbon` + `mesh_bake_vat`, or rigid mesh + `STEP` visibility keyframes.
3. **Group Hierarchy Cap (16 Hops)**: `SetNodeParent` and world-matrix traversal cap group depth at **16 hops** (`OUT_OF_BOUNDS` beyond 16).
4. **NPR *Sumi-e* Viewport vs `.glb` Export**: Viewport shaders (triplanar washi grain, ink rim, depth fade) are renderer-specific; `.glb` exports carry baked textures, `COLOR_0`, `alphaMode`, and `KHR_materials_unlit`.
5. **Embedded Direct AI vs MCP**: MCP (`stdio` / HTTP `/mcp`) is the verified first-tier AI workflow; embedded Direct AI panel without an external agent CLI is experimental.
6. **GUI↔MCP Parity (`S1–S5`)**: Dynamic settings (`S1–S5`) are implemented; if a specialized authoring parameter is only in MCP, check `tools/list` before reporting.

---

## 2. GUI Studio & Cross-Mode Matrix (T2)

### 2.1 Startup, GPU & Display
- [ ] **Cold Start & Footprint**: Launch `tessel` on a clean machine; verify startup `< 1s` and idle RAM `< 150 MB`.
- [ ] **Hardware GPU vs Software Fallback**: Verify hardware adapter (`Vulkan`/`DX12`/`Metal`). If software fallback (`lavapipe`/WARP) is forced, verify non-blocking warning banner appears without crashing.
- [ ] **HiDPI & Layout**: Test `100%` and `200%` display scaling (and multi-monitor move if available); verify crisp `egui` text/icons and **resizable right sidebar**.

### 2.2 Pixel 4K Mode
- [ ] Open `samples/golden_pixel_4k.tessel` (or resize canvas to `4096×4096`).
- [ ] Verify 2D zoom-out range `0.01..=64.0` and **Auto-Fit (`F`)**.
- [ ] Verify canvas resize (`W`/`H`), multi-layer paint, and save/reload roundtrip (`schema_version = 2` compact RLE).

### 2.3 Voxel & Low-Poly Modes
- [ ] Switch modes via **Mode Switch Dialog** (and open `../examples/voxel-ramen-tortoise/kame_yatai_voxel.tessel` / `../examples/lowpoly-sky-shrine/sky_shrine_lowpoly.tessel`).
- [ ] Toggle **Select** vs **Place** tools; verify **Floating Circular Rotate Gizmo** (`Free`/`X`/`Y`/`Z` pills + angle ruler).
- [ ] Test **Large-Scene Navigation**: Pan 3D, Focus (`F`), and **Shortcut Keys Modal (`?`)**.

### 2.4 Character Rig & Animation
- [ ] Open `../examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu.tessel`.
- [ ] Verify **Rig Target Connector**, **Outliner Group Hierarchy** (up to 16 hops), and **Custom Rig Builder** (import/export `samples/golden_rig_humanoid.tesselrig.json`).
- [ ] Verify **Timeline scrubbing** and **Turntable GIF** export.

### 2.5 Atomic Save & Crash Recovery
- [ ] Open/create a project, make edits, wait ~6 seconds (for debounced autosave `AUTOSAVE_DEBOUNCE = 5s`), then force-kill (`kill -9 <pid>` / Task Manager End Task).
- [ ] Relaunch Tessel; verify Quick Start offers **Recover Session** and restores edits cleanly without corrupting any saved `.tessel` file.

---

## 3. External MCP, Headless CLI & `.glb` Interop Matrix (T3)

### 3.1 External MCP Client (`stdio` & HTTP `/mcp`)
- [ ] **`stdio` Mode**: Connect Claude Desktop / MCP Inspector via `tessel mcp --export-dir /tmp/tessel_exports`.
  - Verify `initialize`, `tools/list` (193 tools), `resources/list` (4 resources), `prompts/list` (6 prompt skills).
- [ ] **HTTP `/mcp` Mode**: Enable **MCP Local Server** in `Settings → AI & MCP`.
  - Verify loopback-only bind (`127.0.0.1`), bearer token auth (`401` without/wrong token), `Origin` header validation, and live viewport updates on tool calls.
- [ ] **Headless CLI**: Run `tessel batch --open <in.tessel> --script <ops.json> --export-dir <dir> --export <out.glb> --preset godot4`.

### 3.2 Cross-Engine glTF 2.0 / `.glb` Interop
- [ ] Export assets covering:
  - **PBR + HDR**: `KHR_materials_emissive_strength`, `KHR_materials_transmission`, `KHR_materials_ior`.
  - **NPR *Sumi-e***: `COLOR_0`, `KHR_materials_unlit`, `alphaMode`.
  - **Animation**: `CUBICSPLINE` interpolation + `STEP` visibility tracks.
  - **Standalone Rig**: `.tesselrig.json` export/re-import roundtrip.
- [ ] Validate `.glb` outputs in **Godot 4**, **Blender**, and **Three.js / glTF Validator**.

### 3.3 Security & Boundary Probes
- [ ] **Path Traversal**: `project_export` with `filename: "../../etc/passwd"` → must reject with `EXPORT_PATH_DENIED`.
- [ ] **Voxel Bounds**: Coordinate outside `±256` → must reject with `OUT_OF_BOUNDS`.
- [ ] **Batch Limit**: `> 50_000` voxel operations in one batch → must reject with `BATCH_LIMIT_EXCEEDED`.
- [ ] **Pixel 4K Decode Guard**: `.tessel` archive exceeding `256M` decoded pixels → must fail closed without OOM.
