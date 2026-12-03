<div align="center">

# TESSEL

**AI-First 2D & 3D Asset Studio in Pure Rust**  
Create **Pixel**, **Voxel**, **Low-Poly**, and **Rigged Character Animations** — preview in **PBR** or **NPR / *Sumi-e*** — and export **`.glb`** with engine scale presets.

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-orange.svg)](./LICENSE)
[![Built with Rust](https://img.shields.io/badge/Pure%20Rust-wgpu%20%7C%20egui%20%7C%20winit-DEA584.svg)](https://www.rust-lang.org/)
[![MCP Tools](https://img.shields.io/badge/MCP%20Tools-210%20Verified-4C8BF5.svg)](#quick-start)
[![Platforms](https://img.shields.io/badge/Platforms-Linux%20%7C%20Windows%20%7C%20macOS-2EA043.svg)](#download--install)

[**Download Latest Release**](https://github.com/five-zombie/tessel/releases/latest) • [**Showcase Gallery**](#-showcase-gallery-included-examples) • [**Available Features**](#-available-features) • [**Quick Start**](#-quick-start)

</div>

---

## 🎨 Showcase Gallery (Included Examples)

The assets below are included in the repo and **bundled directly in the Welcome screen** — click any example on launch to explore, animate, or export as your own copy.

<table>
  <tr>
    <td align="center" width="50%">
      <img src="examples/pixel-ronin-fox/ronin_fox_256.gif" width="260" alt="Ronin Fox 256x256 Pixel Art" /><br/>
      <strong>Ronin Fox — Pixel Mode</strong><br/>
      <sub>256×256 • 3 layers • 4-frame idle @ 8 FPS • GIF &amp; sprite sheet</sub><br/>
      <a href="examples/pixel-ronin-fox/ronin_fox_256.tessel">.tessel</a> •
      <a href="examples/pixel-ronin-fox/ronin_fox_256_sheet.png">sprite sheet</a>
    </td>
    <td align="center" width="50%">
      <img src="examples/voxel-ramen-tortoise/kame_yatai_hero.png" width="260" alt="Kame-Yatai Voxel Tortoise" /><br/>
      <strong>Kame-Yatai — Voxel Mode</strong><br/>
      <sub>19,166 voxels • Greedy Meshing + AO • Real Shadows • 360° turntable</sub><br/>
      <a href="examples/voxel-ramen-tortoise/kame_yatai_turntable.gif">360° gif</a> •
      <a href="examples/voxel-ramen-tortoise/kame_yatai_voxel.tessel">.tessel</a> •
      <a href="examples/voxel-ramen-tortoise/kame_yatai_voxel.vox">.vox</a> •
      <a href="examples/voxel-ramen-tortoise/kame_yatai_voxel.glb">.glb</a>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="examples/lowpoly-sky-shrine/sky_shrine_turntable.gif" width="260" alt="Floating Torii Sky-Shrine Low-Poly" /><br/>
      <strong>Floating Torii Sky-Shrine — Low-Poly</strong><br/>
      <sub>Terrain + Loft + Lathe + Curve Tube + Smart Material AO</sub><br/>
      <a href="examples/lowpoly-sky-shrine/sky_shrine_lowpoly.tessel">.tessel</a> •
      <a href="examples/lowpoly-sky-shrine/sky_shrine_lowpoly.glb">.glb</a>
    </td>
    <td align="center" width="50%">
      <img src="examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu_action.gif" width="260" alt="Ronin Iaijutsu Character Animation" /><br/>
      <strong>Ronin Iaijutsu — Character Animation</strong><br/>
      <sub>19-bone rig • CubicBezier + 12 FPS stepped • Grounding v2 • Slash VFX</sub><br/>
      <a href="examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu.tessel">.tessel</a> •
      <a href="examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu.glb">.glb</a>
    </td>
  </tr>
</table>

### Dual Viewport Rendering: PBR Studio & Native NPR / *Sumi-e* Ink-Wash

<table>
  <tr>
    <td align="center" width="25%">
      <img src="examples/lowpoly-sky-shrine/sky_shrine_pbr.png" width="180" alt="Sky-Shrine PBR" /><br/>
      <sub>Sky-Shrine (PBR)</sub>
    </td>
    <td align="center" width="25%">
      <img src="examples/lowpoly-sky-shrine/sky_shrine_npr_sumie.png" width="180" alt="Sky-Shrine NPR Sumi-e" /><br/>
      <sub>Sky-Shrine (NPR Sumi-e)</sub>
    </td>
    <td align="center" width="25%">
      <img src="examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu_pbr.png" width="180" alt="Ronin Iaijutsu PBR" /><br/>
      <sub>Iaijutsu (PBR + Shadows)</sub>
    </td>
    <td align="center" width="25%">
      <img src="examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu_npr_sumie.png" width="180" alt="Ronin Iaijutsu NPR Sumi-e" /><br/>
      <sub>Iaijutsu (NPR Sumi-e)</sub>
    </td>
  </tr>
</table>

---

> ### 🤖 AI-First & MCP-First Architecture
> - **MCP is the primary workflow:** Tessel is built **AI-first**, where objects, terrains, rigs, materials, and animations are created primarily via **MCP (Model Context Protocol)**. Because development prioritizes MCP capabilities first, some tools may not yet be exposed directly in the GUI or may still be maturing in the UI — while **MCP can already execute them end-to-end**.
> - **MCP (Verified First-Tier) vs. Embedded Direct AI (Experimental):** Using Tessel's **embedded Direct AI** prompting panel without an external AI agent CLI (such as **Codex CLI**, **Claude CLI**, or **AGY CLI**) may not yet be mature as it has not been thoroughly tested. **MCP is the verified first-tier path**, primarily tested and validated with **Gemini Neon** and **Muse Spark 1.3**.

---

## 📦 Download & Install

Grab the prebuilt native installer or portable binary for your OS from [**GitHub Releases**](https://github.com/five-zombie/tessel/releases/latest):

| Platform | Packages Available | GPU Backend (`wgpu`) |
| --- | --- | --- |
| **Linux (`x86_64`)** | `.deb` (Debian / Ubuntu / Mint), `.rpm` (Fedora / RHEL / openSUSE), `.tar.gz` | Vulkan / OpenGL / Software fallback |
| **Windows (`x86_64`)** | `.exe` standalone, `.zip` portable | DirectX 12 / Vulkan / WARP |
| **macOS (Universal)** | `.dmg` (`Tessel.app`, Apple Silicon + Intel), `.tar.gz` | Metal |

Every release includes `SHA256SUMS.txt` checksums.

---

## ✨ Available Features

- **MCP-First Studio Engine (210 Verified Tools)**:
  - Deterministic Command Bus exposed via `stdio`, live GUI HTTP (`127.0.0.1` with bearer-token auth, `Origin` validation, bounded worker pool, & `/health` latency telemetry), and headless `tessel batch` CLI runner with atomic batching, full Undo/Redo, and rotating file logs (`tracing-appender`).
- **4 Integrated Creative Modes**:
  - **Pixel**: Up to `512×512` multi-layer 2D sprite & texture studio with frame-by-frame animation, onion skinning, flood fill, X/Y symmetry, `.png` / `.gif` / sprite sheet export, and **Pixel → Voxel** conversion.
  - **Voxel**: Sparse chunked 3D voxel engine with **Greedy Meshing**, per-vertex Ambient Occlusion, 3D DDA raycast picking, X/Y/Z symmetry, `.vox` import/export, and **Voxel → Low-Poly** conversion.
  - **Low-Poly, Sculpting & Texturing**: Procedural **terrain generator** (`mesh_create_terrain`), `loft`, `lathe`, `curve_tube`, `extruded_polygon`, **Procedural Ribbon**, primitives, **Organic Sculpting Brush** (Smooth, Inflate, Grab, Crease + X-mirror), **non-destructive `MeshModifier` stack** (Mirror, Bevel, Solidify, Decimate), **Morph Targets**, **Proxy Cage** deformation, **Vertex Animation Textures (VAT)**, **Auto-UV + manual UV seam editor + texel-density normalizer**, CPU map baking (**AO, Curvature, Thickness**), **Smart Material Lite**, non-destructive paint layers, seam-crossing 3D brush, ORM packing, `CollisionHull` metadata, `mesh_preflight` QA gate, and extended texture decoding (`PNG`, `JPEG`, `TGA`, `TIFF`, `EXR`).
  - **Character & Kinematic Animation v2**: 19-bone humanoid, **Bone Grid** cloth rigs, & multi-rig skeletons with bone limits/X-mirror, auto-skinning + per-node bone masks & interactive **Weight Painting brush**, **Stick Gizmo**, analytic **two-bone IK**, multi-bone **CCD chain IK**, IK/FK blend & Look-At/CopyTransform constraints, **Reverse Foot Roll**, `BoneGroup`, `RigSocket`, Mixamo retargeting, **Pose Library**, **Animation Events**, `BoneColliderMeta`, multi-track animation (`BoneChannel` SLERP, `CubicBezier` / `CUBICSPLINE`, `MorphWeightTrack`, `VisibilityTrack` `STEP`, `ParentSwitchTrack`, `NodeTransformTrack`), **12 FPS *stepped* playback & bake**, multi-layer clip & Spring/Jiggle baking, and **Surface-Raycast Grounding v2**.
- **Real-Time Shadows, Look-Dev & NPR / *Sumi-e* Pipeline**:
  - **2048×2048 Directional Shadow Map** with *normal-offset bias*, 3×3 PCF, per-mesh `cast_shadow`/`receive_shadow`, **Look-Dev HDRI/IBL presets**, **Sky/HDRI IBL & Hemisphere Light**, **multi-light Point / Spot / Rim nodes** (up to 16 active per frame), GPU buffer pooling, and optional **4× MSAA** viewport targets.
  - **NPR / *Sumi-e* Foundation & Preview**: `COLOR_0` vertex colors, `AlphaMode::Opaque`/`Mask`/`Blend`, `KHR_materials_unlit`, baked smooth outline normals, `mesh_validate_topology`, automatic UV gutter dilation, `outline_hull.wgsl` inverted-hull outlines, **MatCap**, **Face SDF Shadow Map**, and **Multi-Level Hatching Ramp** slots, 3-band ink ramp, dark Fresnel rim, triplanar *washi* paper grain, depth ink-fade, Orthographic/Telephoto camera modes, and `silhouette_check` / `luminance_value_check` modes.
- **Studio UX, Viewport Gizmos & Project Isolation**:
  - **Select vs. Place** tool separation with raycast wireframe ghost placement, **Move** gizmo, and a **Floating Circular Rotate Gizmo** (semi-transparent white fill on press, bottom-right `Free` / `X` / `Y` / `Z` pills, `Shift` 15° snap, and real-time angle ruler).
  - **New Project** mode selector (**Pixel**, **Voxel**, **Low-Poly**), **Save / Save As...** (`Ctrl/Cmd+S` / `Ctrl/Cmd+Shift+S`), and clean project isolation when switching between `Pixel`, `Voxel`, and `Low-Poly` (while `Voxel ↔ Character` and `Low-Poly ↔ Character` stay in-project for rigging & animation).
- **Built-In Welcome Showcase & Export**:
  - **Welcome to Tessel** launcher ships with all 4 embedded `.tessel` examples (with live thumbnails) that always open as safe untitled copies.
  - Export to **`.glb`** (engine scale presets for Godot 4, Unity, Unreal Engine, Three.js, 3D Print), `.obj`, `.stl`, `.vox`, `.png`, `.gif`, 3D animated turntable `.gif`, and atomic `.tessel` archives — with an OS-native default output directory (`<home_dir>/tessel-project`) and folder browser.

---

## 🗺️ Next Features

- **Multi-Agent MCP Collaboration** *(Pending — Separate Premium Edition)*: Coordinated multi-agent scene authoring workflows.
- **Remote Web Adapter** *(Pending — Separate Premium Plugin)*: Plug-and-play SSE & WebSocket/CBOR transport adapter for remote studio sessions.
- **Ecosystem & Workflow Polish**: Expanded engine export presets, starter templates, and continued GUI ergonomics.

---

## 🚀 Quick Start

### Run Desktop Studio from Source
```bash
cargo run --release -p tessel-app
```

- `1` / `2` / `3` / `4`: Switch between Pixel, Voxel, Low-Poly, and Character modes (new project across `1`/`2`/`3`; in-project rigging with `4`)
- `Ctrl/Cmd + N`: New Project (Pixel / Voxel / Low-Poly)
- `Ctrl/Cmd + K`: Open Command Palette
- `Ctrl/Cmd + E`: Open Export Dialog (`.glb` & multi-format)
- `Ctrl/Cmd + S` / `Ctrl/Cmd + Shift + S` / `Ctrl/Cmd + O`: Save / Save As / Open `.tessel` project
- `Ctrl/Cmd + Z` / `Ctrl/Cmd + Y`: Undo / Redo

### Connect an AI Agent via MCP
- **Live GUI HTTP MCP**: Click the `MCP` pill in the top toolbar to start the local server (`http://127.0.0.1:<port>/mcp`) and copy the bearer-token JSON config directly into **Codex CLI**, **Claude CLI**, or **AGY CLI**.
- **Headless `stdio` MCP Server**:
  ```bash
  cargo run --release -p tessel-app -- mcp --export-dir ./exports
  ```

### Verify Build & Tests
```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## 🗂️ Workspace Structure

```text
tessel/
├── assets/shaders/         # WGSL shaders (grid, ground_shadow, shadow_depth, mesh_3d, outline_hull, pixel_2d, overlay)
├── examples/               # Bundled Pixel, Voxel, Low-Poly, and Character Animation showcases
└── crates/
    ├── tessel-core/        # Headless domain engine, meshing, baking, rigging, IK, grounding & Command/Undo Bus
    ├── tessel-io/          # .glb, .obj, .stl, .vox, .png, .gif & atomic .tessel project I/O
    ├── tessel-render/      # wgpu 2D/3D PBR + NPR Sumi-e viewport, real shadow maps & overlay pipeline
    ├── tessel-ai/          # Direct AI client, 164-tool MCP Server (stdio + local HTTP) & headless renderer
    └── tessel-app/         # Desktop GUI (winit + egui), Welcome showcase & CLI entrypoint
```

---

## 🧠 AI Model Notes

- This project is built and primarily verified via MCP with **Gemini Neon** and **Muse Spark 1.3**.
- For generating **Low-Poly** assets via MCP, **Gemini Neon** delivers better results overall. **Muse Spark 1.3** works well for inanimate objects and props (such as backpacks or hard-surface items), but is not recommended for living/organic subjects such as animals or human characters.

---

## Third-Party Notices

- **Phosphor Icons** (toolbar & UI glyphs, via the `egui-phosphor` crate) — Copyright Helena Zhang and Tobias Fried, [MIT License](https://github.com/phosphor-icons/home/blob/main/LICENSE). Glyph names and codepoints © their authors.

---

## License

Copyright 2026 **The Five Zombie Org**

Licensed under the [Apache License, Version 2.0](./LICENSE).
