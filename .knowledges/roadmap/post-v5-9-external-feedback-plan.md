# Post-v5.9 External Feedback Roadmap & Plan (`1.txt`–`9.txt`)

**Status:** `DONE` (`A1–A4, B1, B2: DONE`; sisa `B3–D3` telah dipecah menjadi 12 tini-plan terisolasi di bawah)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Routing per Fase**:
> - **`A1` & `A4`**: Cukup **`hydrogen`** (`crates_touched: 1` di `tessel-app`, `contract_change: false`, `complexity: low/medium`, `risk: low`).
> - **`A2`, `A3`, `B1`, `B2`, `B3`, `C1–C3`, `D1–D3`**: Wajib **`neon`** (`crates_touched >= 2` atau `contract_change: true`, mengubah kontrak `Command`/MCP/WGSL/glTF 2.0, atau melibatkan algoritma geometri/shader/concurrency berisiko tinggi).

---

## 1. Sumber Temuan & Pemisahan Kasus

Roadmap ini menyusun rencana implementasi dari masukan teknis pada `.knowledges/external-tester-audit/1.txt`–`9.txt` (terpisah dari roadmap audit QA eksternal [`external-tester-audit-plan.md`](./external-tester-audit-plan.md)), dengan memisahkan **2 kasus yang berbeda**:

1. **Kasus 1 (`Track A`) — Desktop Thermal, Idle Loop & 4K/3D Bandwidth (`1.txt`–`2.txt`)**: Masalah konsumsi CPU/GPU/RAM & panas pada laptop iGPU/Wayland saat *idle*, *4K Pixel editing*, dan *3D viewport rendering*.
2. **Kasus 2 (`Track B`, `Track C`, `Track D`) — Produksi Diorama *Wall Maria & Colossal Titan* via MCP & Engine Handoff (`3.txt`–`9.txt`)**: Hambatan nyata selama membangun scene skala besar via MCP serta *handoff* `.glb` ke Blender / Godot / Unreal / Three.js.

> **Item yang Sudah Selesai di Plan Lain (Tidak Diduplikasi)**:
> Mode-gated pixel upload & LUT compositing (`pixel-4k-zoom-rle-perf-plan.md`), `tessel batch` headless CLI (`v4.6`), serta `ReferenceImagePlane`, `MeshInstances`, `ModifierStack` GUI, `EnvironmentSettings`/`LightingSettings`, dan `ExportOptions` (`post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md` `S2–S4`).

---

## 2. Matriks Roadmap, Model & Effort

| Track / Fase | Kasus & Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **A1** (Kasus 1) | Audit & Verifikasi Idle Loop (`ControlFlow::Wait`, `PresentMode::Fifo`, no busy-wait) | 1 (`app`) | `false` | **`hydrogen`** | **`low`** | `DONE` |
| **A2** (Kasus 1) | 4K Pixel Dirty-Rect (`256×256`) Upload, GPU Compositing & Tile-Diff Undo | 3 (`core`, `render`, `app`) | `false` | **`neon`** | **`high`** | `DONE` |
| **A3** (Kasus 1) | 3D Draft/Solid Mode Toggle, Per-Chunk Dirty Rebuild & Shadow Map Caching | 3 (`core`, `render`, `app`) | `true` | **`neon`** | **`high`** | `DONE` |
| **A4** (Kasus 1) | MCP GUI Redraw Debounce (`500–1000ms` + Immediate Flush saat Screenshot/Preview) | 1 (`app`) | `false` | **`hydrogen`** | **`medium`** | `DONE` |
| **B1** (Kasus 2) | Quick-Win MCP Schema & Payload (`select_node` null, `batch` compact/dry_run, `inspect` filter, UV clamp) | 2 (`core`, `ai`) | `true` | **`neon`** | **`medium`** | `DONE` |
| **B2** (Kasus 2) | Live Framebuffer Screenshot + Grid 2×2, Spatial Raycast/Overlap, `node_name`, Camera Framing/Bookmarks, Checkpoints & Toolsets | 4 (`core`, `render`, `ai`, `app`) | `true` | **`neon`** | **`high`** | `DONE` |
| **B3** (Kasus 2) | Cloudflare-Safe HTTP Timeout (`<75s`), `TIMEOUT` JSON-RPC Error, Screenshot Quality/Format/Chunking & SSE Progress | 3 (`render`, `ai`, `app`) | `true` | **`neon`** | **`high`** | `SPLIT` → [`post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md`](./post-v5-9-mcp-timeout-sse-and-chunked-screenshot-plan.md) |
| **C1** (Kasus 2) | Procedural Sky / IBL, Hemisphere Light, Multi-Light (Point/Spot) & Real-time SSAO | 4 (`core`, `render`, `ai`, `app`) + WGSL | `true` | **`neon`** | **`xhigh`** | `SPLIT` → [`ibl-hemisphere-and-multi-light`](./post-v5-9-ibl-hemisphere-and-multi-light-plan.md), [`realtime-ssao`](./post-v5-9-realtime-ssao-plan.md) |
| **C2** (Kasus 2) | Fresnel Dissolve, Wrap/SSS, Color Grading, Vignette/DoF, Reflection/Aniso, Decals & Static Batching | 3 (`core`, `render`, `ai`) + WGSL | `true` | **`neon`** | **`xhigh`** | `SPLIT` → [`soft-shadows-sss-dissolve`](./post-v5-9-soft-shadows-sss-and-dissolve-plan.md), [`post-process-grading-dof-reflections`](./post-v5-9-post-process-grading-dof-and-reflections-plan.md), [`decals-static-batching`](./post-v5-9-decals-and-static-batching-plan.md) |
| **C3** (Kasus 2) | Smart Material Noise/Auto-Normal/Triplanar, Vertical Gradient, Vertex Color Blend, Pattern Fill & Palette Utils | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `SPLIT` → [`smart-materials-gradient-palette-utils`](./post-v5-9-smart-materials-gradient-and-palette-utils-plan.md) |
| **D1** (Kasus 2) | Modeling Ergonomics (`curve_tube` `radii`, Array/Scatter/Sweep, Loop Cut, Noise Displace, Spatial Face Filter, Auto-Smooth) | 3 (`core`, `render`, `ai`) | `true` | **`neon`** | **`high`** | `SPLIT` → [`procedural-modeling-array-scatter-sweep`](./post-v5-9-procedural-modeling-array-scatter-sweep-plan.md), [`mesh-topology-modifiers-spatial-edit`](./post-v5-9-mesh-topology-modifiers-and-spatial-edit-plan.md) |
| **D2** (Kasus 2) | CSG Boolean, Sculpt Brushes, Voxel Organic Remesh, Billboard Cards, Bridge/Mirror-X, Polycount Guard & Auto-Unwrap UV | 2 (`core`, `ai`) | `true` | **`neon`** | **`xhigh`** | `SPLIT` → [`csg-sculpt-remesh-billboards`](./post-v5-9-csg-sculpt-remesh-and-billboards-plan.md), [`auto-unwrap-gi-bake-polyguard`](./post-v5-9-auto-unwrap-gi-bake-and-polyguard-plan.md) |
| **D3** (Kasus 2) | Game-Engine `.glb` Handoff & Prefabs (Auto-LOD, Texture Atlas, Instancing/Material Names, Local Prefab, Import Normalize, Budget Report) | 3 (`core`, `io`, `ai`) | `true` | **`neon`** | **`high`** | `SPLIT` → [`glb-handoff-lods-atlas-prefabs`](./post-v5-9-glb-handoff-lods-atlas-and-prefabs-plan.md) |

---

## 3. Rincian Eksekusi per Kasus

### Kasus 1 — Desktop Thermal, Idle Loop & 4K/3D Bandwidth (`Track A`)
- **A1 (`hydrogen`)**: Verifikasi `winit` memakai `ControlFlow::Wait` saat idle, `PresentMode::Fifo` untuk editor viewport, dan nol `try_recv()` busy-loop di listener MCP/thread komunikasi; ukur baseline idle dengan `htop -H` / `intel_gpu_top`. (`DONE`)
- **A2 (`neon`)**: Implementasi *dirty-rect / tile `256×256` upload* untuk `PixelCanvas` 4K (`write_texture` parsial), *compositing* layer di GPU atau dibatasi *dirty rect*, dan *tile-diff* pada `UndoDelta` agar tidak meng-clone 33 MB per goresan. (`DONE`)
- **A3 (`neon`)**: Tambah **Draft/Solid Mode** di viewport 3D (bypass HDR/bloom/glass/shadow berat saat modeling), pecah *dirty rebuild* per objek/chunk, *cache* `shadow_map` saat hanya kamera yang bergerak, serta *cache* hasil render viewport yang tidak aktif. (`DONE`)
- **A4 (`hydrogen`)**: Pisahkan eksekusi mutasi `SceneState` dari `sync_scene` GPU/`request_redraw()` pada Live HTTP MCP menggunakan *debounce* (`500ms–1000ms` setelah mutasi terakhir, opsional *max-wait* `1–2s` + toggle di GUI), dengan *immediate flush* wajib saat `viewport_screenshot` atau `tessel://viewport/preview` dipanggil. (`DONE`)

### Kasus 2 — Produksi Diorama *Wall Maria & Colossal Titan* via MCP & Engine Handoff (`Track B`, `Track C`, `Track D`)
- **B1 (`neon`)**: `DONE` — Clamp UV `[0.0, 1.0]` pada `mesh_fill_smart_material`; izinkan `["integer", "null"]` pada `scene_select_node` + sembunyikan kotak seleksi saat preview; tambah `continue_on_error`, `compact: true`, `dry_run: true`, & *warning otomatis* (*z-fighting*, skala negatif, keluar bounds) di `scene_batch`; `recursive: true` di `scene_delete_node`; serta `parent_id`/`summary_only`/`include_palette: false` + `world_bounds` di `scene_inspect`.
- **B2 (`neon`)**: `DONE` — *Live framebuffer readback* + fallback `0.5x` pada `viewport_screenshot` dan tambah `viewport_screenshot_grid` (2×2); info *framing* frustum kamera di `camera_get`/`camera_set_pose` + *Camera Bookmark Switching*; dukung `node_name`/glob, `space: "local"` + `delta_*`, `scene_raycast`/`scene_snap_to_surface`/`scene_ground_node`/`scene_align_to_node`/`scene_check_overlaps`, `project_checkpoint`/`project_restore`, `scene_diff`, serta *mode-scoped toolsets* (terverifikasi pada `phases-t4-a2-a3-b1-b2-audit_v1.md`).
- **B3–D3 (`SPLIT`)**: Seluruh sisa rincian `B3–D3` dipindahkan ke 12 tini-plan yang tercantum di tabel matriks di atas agar setiap unit kerja tetap ringkas, bebas tumpang tindih dengan fitur `Sky` di [`post-v5-9-viewport-background-options-plan.md`](./post-v5-9-viewport-background-options-plan.md), dan terisolasi per domain.

---

## 4. Verification Gates (Wajib Lulus di Akhir Setiap Track)

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (termasuk unit test & GPU smoke test baru)
4. `cargo tree -p tessel-core` (verifikasi *headless invariant*)
5. `knl-view sources sync`
