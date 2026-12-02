# Tessel Technical Blueprint

## 1. Tujuan Arsitektur
Membangun aplikasi desktop native lintas platform (**Linux, Windows, macOS**) dalam **100% Rust** yang mampu menangani editing **Pixel, Voxel, Low-Poly, dan Karakter** pada 60+ FPS, mengekspor aset produksi (`.glb` dan format lainnya), serta dapat dikendalikan secara langsung oleh pengguna, **Direct AI**, maupun agent eksternal melalui **MCP (Model Context Protocol)**.

---

## 2. Stack Teknologi (Pure Rust)

| Lapisan | Teknologi / Crate | Peran |
| --- | --- | --- |
| Graphics / GPU | `wgpu` | Render pipeline lintas platform (Vulkan / Metal / DX12) |
| Windowing & Input | `winit` | Window management, DPI scaling, keyboard/mouse/tablet events |
| Desktop UI | `egui` + `egui-wgpu` + `egui-winit` | UI studio modern, ringan, terintegrasi langsung di atas `wgpu` |
| Math & Geometry | `glam` | Vektor, matriks, quaternion berbasis SIMD |
| Async & Networking | `tokio`, `reqwest`, `serde`, `serde_json` | Background tasks, Direct AI HTTP streaming, MCP transport |
| Export 3D / 2D | `gltf-json`, `image`, `gif`, `dot_vox` | Serialisasi `.glb`/`.gltf`, `.obj`, `.stl`, `.vox`, `.png`, `.gif` |
| File Native Dialog | `rfd` | Dialog open/save file native per OS |
| Project Format | `.tessel` (ZIP/Zstd + JSON + binary chunks) | Penyimpanan project terpadu yang cepat dan versionable |

---

## 3. Struktur Cargo Workspace (SRP & Anchoring Object Type)

```text
tessel/
├── Cargo.toml                      # Workspace root (shared deps, release profile)
├── GEMINI.md                       # Project rules (SRP, KISS, YAGNI)
├── AGENTS.md                       # KNL-View graph rules
├── .knowledges/                    # PRD, Blueprint, Plan, Design System
├── assets/
│   ├── fonts/                      # Bundled fonts (Space Grotesk, tabular mono)
│   ├── shaders/                    # WGSL shaders (grid, pixel_2d, mesh_3d, overlay)
│   └── templates/                  # Built-in starter kit (.tessel & palettes)
└── crates/
    ├── tessel-core/                # Headless domain engine (ZERO wgpu/egui/tokio)
    │   └── src/
    │       ├── lib.rs              # Public anchor re-exports
    │       ├── error.rs            # CoreError (thiserror)
    │       ├── scene/              # Root Anchor: nano.rs (NodeId, AppMode), state.rs (SceneState)
    │       ├── palette/            # Palette Anchor: nano.rs, entry.rs, store.rs
    │       ├── command/            # Single Command Bus: bus.rs, history.rs (Undo/Redo)
    │       ├── pixel/              # [Phase 1] nano.rs, layer.rs, canvas.rs, ops.rs, commands.rs
    │       ├── voxel/              # [Phase 2] nano.rs, chunk.rs, volume.rs, mesher.rs, commands.rs
    │       ├── mesh/               # [Phase 3] nano.rs, face.rs, lowpoly.rs, ops.rs, commands.rs
    │       └── character/          # [Phase 3] nano.rs, bone.rs, rig.rs, anim.rs, commands.rs
    │
    ├── tessel-render/              # Pipeline wgpu (bergantung hanya ke tessel-core)
    │   └── src/
    │       ├── lib.rs
    │       ├── error.rs            # RenderError
    │       ├── camera.rs           # Orbit/Pan/Zoom 3D & 2D camera math
    │       ├── vertex.rs           # #[repr(C)] StudioVertex3D & CameraUniform
    │       ├── grid_pass.rs        # Infinite ground grid pass
    │       ├── viewport.rs         # Offscreen target & render pass orchestrator
    │       ├── geometry_pass.rs    # [Phase 1-3] Pixel 2D & Voxel/Low-Poly 3D pass
    │       └── overlay_pass.rs     # [Phase 2-3] Gizmo, selection, bones, thumbnail pass
    │
    ├── tessel-io/                  # [Phase 1-4] Export/Import (bergantung hanya ke tessel-core)
    │   └── src/
    │       ├── lib.rs              # ExportRequest, ExportPreset, ExportReport
    │       ├── error.rs            # IoError
    │       ├── project.rs          # .tessel save/load (atomic + Zstd)
    │       ├── gltf.rs             # .glb / .gltf builder
    │       ├── mesh_io.rs          # .obj, .stl
    │       ├── vox.rs              # .vox reader/writer
    │       └── sprite.rs           # .png, sprite sheet, .gif
    │
    ├── tessel-ai/                  # [Phase 5] Direct AI & MCP Server (tessel-core + tessel-io)
    │   └── src/
    │       ├── lib.rs              # EngineBridge async channel
    │       ├── error.rs            # AiError
    │       ├── tools.rs            # Single JSON schema tool definitions
    │       ├── translator.rs       # ToolCall -> Command::Transaction + bounds guard
    │       ├── direct/             # OpenAI, Gemini, Anthropic, Ollama clients
    │       └── mcp/                # JSON-RPC router, stdio & local HTTP/SSE
    │
    └── tessel-app/                 # Desktop binary (winit + egui + wgpu)
        └── src/
            ├── main.rs             # Entrypoint, panic hook, logging
            ├── app.rs              # winit ApplicationHandler + frame loop
            ├── input.rs            # Camera & keymap routing (isolasi UI vs Viewport)
            └── ui/                 # Tactile Precision Studio (egui)
                ├── mod.rs
                ├── theme.rs        # Mapping DESIGN.md -> egui::Visuals & Fonts
                ├── top_bar.rs      # Mode switcher, Undo/Redo, MCP indicator
                ├── viewport.rs     # Zero-copy wgpu texture panel
                ├── status_bar.rs   # Contextual shortcut micro-hints
                ├── toolbar.rs      # [Phase 1+] Contextual left toolbar
                ├── inspector.rs    # [Phase 1+] Outliner/Layers, Palette, Direct AI
                └── command_palette.rs
```

### Aturan Batas Dependency (Dependency Boundaries)
- `tessel-core` **tidak boleh** bergantung pada `wgpu`, `egui`, `winit`, atau `tokio`. Semua logika domain harus dapat diuji secara deterministik melalui `cargo test`.
- `tessel-io` hanya bergantung pada `tessel-core`.
- `tessel-render` bergantung pada `tessel-core` (membaca state/dirty flags untuk update GPU buffer).
- `tessel-ai` bergantung pada `tessel-core` dan `tessel-io` (mengirim `Command` dan memicu export).
- `tessel-app` adalah satu-satunya crate yang menyatukan seluruh crate dan mengelola lifecycle window + runtime.

---

## 4. Arsitektur Data & Command Bus (Single Source of Truth)

Semua mutasi scene—baik dari mouse/keyboard UI, Direct AI, maupun MCP Server—**wajib** melewati satu `CommandBus` di `tessel-core`:

```text
[UI / Input]  ──┐
[Direct AI]   ──┼──▶ CommandQueue ──▶ tessel-core::Engine::apply(cmd) ──▶ SceneState + UndoStack
[MCP Server]  ──┘                                                              │
                                                                               ▼
                                                                 DirtyFlags ──▶ tessel-render (wgpu)
```

### Struktur Data Inti (`tessel-core`)
1. **`Project` & `SceneGraph`**:
   - Node hierarkis (`NodeId`, `Transform`, `NodeKind`: `PixelCanvas`, `VoxelVolume`, `LowPolyMesh`, `RigRoot`, `Bone`, `Group`).
   - `Palette`: hingga 256 warna per palet dengan metadata material (`roughness`, `metallic`, `emissive`).
2. **`PixelCanvas`**:
   - Grid 2D berbasis layer (`Vec<PixelLayer>`) dan frame animasi (`Vec<Frame>`), penyimpanan RGBA/palette-indexed.
3. **`VoxelVolume`**:
   - Penyimpanan sparse chunk (`HashMap<IVec3, Chunk16x16x16>`), sehingga mendukung kanvas besar tanpa pemborosan memori.
   - Menghasilkan render mesh lewat **Greedy Meshing** per chunk yang hanya di-rebuild saat chunk ditandai *dirty*.
4. **`LowPolyMesh`**:
   - Indexed mesh (`positions`, `normals`, `uvs`, `colors`, `faces`) dengan adjacency helper untuk operasi `extrude`, `inset`, `bevel`, `merge`, dan `flat_shade`.
5. **`CharacterRig`**:
   - Hierarki `Bone` (rest pose + local transform), skin weights sederhana (rigid binding per part atau linear blend skinning hingga 4 bone/vertex), serta `AnimationClip` berbasis keyframe.
6. **`Command` & `History`**:
   - Setiap `Command` menyimpan delta minimal (*inverse operation*) untuk `undo()` dan `redo()` tanpa menduplikasi seluruh scene.
   - Batching via `Command::Transaction(Vec<Command>)` agar 1 prompt AI atau 1 stroke kuas dapat di-undo dalam satu langkah.

---

## 5. Arsitektur Rendering (`tessel-render`)

Viewport dirender ke offscreen render target (`wgpu::Texture`) dan ditampilkan di panel tengah `egui` secara *zero-copy* melalui texture ID:

1. **Pass 1 — Background & Grid**: Infinite ground grid (3D) atau checkerboard pixel grid (2D).
2. **Pass 2 — Geometry Pass**:
   - **Pixel Shader**: Nearest-neighbor sampling dengan crisp pixel border opsional dan *onion-skin* alpha blending.
   - **Voxel / Low-Poly Shader**: Flat-shaded / stylized PBR (directional key light + hemisphere ambient + subtle rim light + ambient occlusion per vertex untuk voxel).
3. **Pass 3 — Overlay & Gizmo Pass**: Selection outline, transform gizmo (translate/rotate/scale), bone/joint overlay (Character mode), dan cursor preview (brush/voxel ghost).
4. **Picking**: Raycast CPU presisi (DDA ray traversal untuk voxel, BVH/triangle raycast untuk low-poly, grid math untuk pixel) untuk latensi nol tanpa GPU readback stall.

---

## 6. Arsitektur Async, Direct AI & MCP (`tessel-ai`)

- `tokio` runtime berjalan di dedicated background thread agar render loop utama `winit` selalu responsif.
- Komunikasi antara UI thread dan `tessel-ai` menggunakan bounded channel (`crossbeam-channel` / `tokio::sync::mpsc`):
  - `AiRequest` / `McpToolCall` → diterjemahkan menjadi `Command::Transaction(...)` → dikirim ke main thread → dieksekusi di `tessel-core` → hasil/state snapshot dikirim balik.
- **MCP Server**:
  - Mendukung transport **stdio** (untuk integrasi CLI/desktop client seperti Claude Desktop & IDE agent) dan **Streamable HTTP / SSE lokal** (`127.0.0.1:<port>`, opt-in) saat aplikasi GUI sedang terbuka.
  - Dilengkapi token autentikasi lokal untuk endpoint HTTP agar hanya klien terotorisasi di mesin lokal yang dapat mengaksesnya.

---

## 7. Distribusi Lintas Platform
- **Linux**: AppImage & `.deb` (Vulkan via `wgpu`).
- **Windows**: `.msi` / portable `.exe` (DX12 / Vulkan via `wgpu`).
- **macOS**: Universal `.dmg` (Apple Silicon + Intel, Metal via `wgpu`).
- Binary target ukuran kecil (< 25 MB) dengan waktu startup < 1 detik.
