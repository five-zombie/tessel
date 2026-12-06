# Tessel Implementation Plan

Rencana pengembangan dibagi menjadi 7 fase berurutan. Setiap fase menghasilkan aplikasi yang dapat dijalankan (*runnable vertical slice*) dan diuji melalui unit test di `tessel-core` / `tessel-io`.

---

## Phase 0 — Workspace & Render Foundation
**Status**: `DONE` (Checkpoint 0 — `cargo fmt`, `clippy`, `test` 5/5 PASS, `knl-view` synced)
**Target**: Kerangka Cargo workspace berjalan di Linux/Windows/macOS dengan window studio `egui` + viewport `wgpu` 3D/2D kosong yang mulus.

- [x] Inisialisasi Cargo workspace (`tessel-core`, `tessel-render`, `tessel-app` sesuai YAGNI; `tessel-io` & `tessel-ai` ditambahkan di fasenya).
- [x] Implementasi `SceneState`, `Palette`, `Command` bus, dan `HistoryStack` (Undo/Redo + Transaction) di `tessel-core`.
- [x] Setup `winit` + `wgpu` + `egui-wgpu` di `tessel-app` dengan tema *Tactile Precision Studio*, top mode switcher, dan orbit/pan/zoom camera di viewport tengah.
- [x] Implementasi infinite ground grid + X/Z axis di `tessel-render`.

**Exit Criteria**: Aplikasi terbuka < 1 detik, viewport 60 FPS, orbit camera mulus, `cargo test` hijau.

---

## Phase 1 — Pixel Mode & Palette Engine
**Status**: `DONE` (Checkpoint 1 — `cargo fmt`, `clippy`, `test` 9/9 PASS, `knl-view` synced)
**Target**: Editor 2D Pixel Art lengkap dengan layer dan animasi frame dasar.

- [x] Data model `PixelCanvas`, `PixelLayer`, `Frame`, dan command pixel (`DrawPixels`, `AddPixelLayer`, `SetPixelLayerVisible`, `AddPixelFrame`, `SetActivePixelFrame`) di `tessel-core`.
- [x] Tool 2D: Pencil, Eraser, Fill, Line, Rect, Eyedropper, Symmetry (X/Y).
- [x] Renderer 2D crisp pixel + grid overlay + onion-skinning di `tessel-render`.
- [x] Panel Palette, Pixel Layers & Timeline frame ringan di `tessel-app`.
- [x] Export 2D dasar (`.png`, sprite sheet + metadata JSON, `.gif`) di `tessel-io`.

**Exit Criteria**: Pengguna dapat menggambar sprite animasi multi-layer, undo/redo mulus, dan export ke `.png`/`.gif`.

---

## Phase 2 — Voxel Mode & Greedy Meshing
**Status**: `DONE` (Checkpoint 2 — `cargo fmt`, `clippy`, `test` 14/14 PASS, `knl-view` synced)
**Target**: Editor Voxel 3D performa tinggi dengan konversi dari Pixel Mode.

- [x] Sparse chunk `VoxelVolume` (`16x16x16`) + algoritma **Greedy Meshing** + per-vertex Ambient Occlusion di `tessel-core`.
- [x] CPU DDA raycast picking untuk klik/drag voxel presisi di `tessel-core` & `tessel-render`.
- [x] Tool Voxel: Place, Erase, Paint, Box Fill, Eyedropper, Mirror Symmetry (X/Y/Z).
- [x] Fitur konversi **Pixel → Voxel** (extrude depth + warna otomatis).
- [x] Import/Export `.vox` (MagicaVoxel) di `tessel-io`.

**Exit Criteria**: Editing 100k+ voxel berjalan di 60 FPS, konversi Pixel → Voxel akurat, dan file `.vox` dapat dibuka/disimpan.

---

## Phase 3 — Low-Poly Mode & Character Rigging
**Status**: `DONE` (Checkpoint 3 — `cargo fmt`, `clippy`, `test` 18/18 PASS, `knl-view` synced)
**Target**: Editing mesh low-poly sederhana dan modul perakitan + pose karakter.

- [x] Data model `LowPolyMesh` + operasi dasar (`CreatePrimitiveMesh`, `ExtrudeMeshFace`, flat triangulation).
- [x] Konversi **Voxel → Low-Poly** (greedy mesh optimization + vertex welding + flat normals).
- [x] Render Low-Poly & bone-posed mesh di `tessel-render`.
- [x] `CharacterRig`: template skeleton humanoid/biped (7 bone), part-to-bone binding, pose controls, dan keyframe animasi starter (*Idle*, *Walk*) dengan SLERP playback.

**Exit Criteria**: Karakter voxel/low-poly dapat di-rig, digerakkan posenya, dan diputar animasinya di viewport.

---

## Phase 4 — Production Export Pipeline (`.glb` & Multi-Format)
**Status**: `DONE` (Checkpoint 4 — `cargo fmt`, `clippy`, `test` 22/22 PASS, `knl-view` synced)
**Target**: Export 3D siap pakai untuk Godot, Unity, Unreal, Three.js, dan 3D Printing.

- [x] Builder `.glb` / glTF 2.0 binary (mesh, embedded 256×1 nearest palette texture, accessor min/max, 4-byte aligned JSON/BIN chunks) di `tessel-io` + validasi parse-back `gltf`.
- [x] Exporter `.obj` dan `.stl` (binary).
- [x] Export Preset Modal (Godot 4, Unity, Unreal, Three.js, 3D Print) dengan auto-scale & path sandbox guard.
- [x] Format penyimpanan native `.tessel` (ZIP + versioned manifest) + atomic save.

**Exit Criteria**: File `.glb` hasil export terbuka sempurna beserta warna & animasi di Godot, Blender, dan Three.js viewer.

---

## Phase 5 — Direct AI & MCP Server
**Status**: `DONE` (Checkpoint 5 — `cargo fmt`, `clippy`, `test` 24/24 PASS, `knl-view` synced)
**Target**: Kontrol penuh aplikasi melalui prompt AI bawaan dan agent AI eksternal via MCP.

- [x] `tessel-ai` provider client (OpenAI, Gemini, Claude, Ollama) dengan compact scene summary & error surfacing nyata.
- [x] Panel Direct AI di `tessel-app` dengan Empty/Loading/Error states dan tombol Cancel.
- [x] **MCP Server** (`stdio` via `tessel mcp --export-dir <dir>`) yang mengekspos resources & tools manipulasi (`scene_set_mode`, `voxel_fill_box`, `voxel_fill_ellipsoid`, `voxel_convert_to_lowpoly`, `mesh_create_primitive`, `character_apply_biped_rig`, `project_export`, `history_undo/redo`).
- [x] Validasi schema ketat & bounds/batch/path-traversal guard dengan kode error terstruktur.

**Exit Criteria**: Pengguna dapat membuat karakter voxel lewat Direct AI, dan agent eksternal (seperti Claude Desktop / IDE agent) dapat memodifikasi scene serta men-trigger export `.glb` lewat MCP secara live.

---

## Phase 6 — Polish, Performance & Cross-Platform Packaging
**Status**: `DONE` (Checkpoint 6 — `cargo fmt`, `clippy`, `test` 25/25 PASS, `knl-view` synced)
**Target**: Siap rilis publik v1.0 di Linux, Windows, dan macOS.

- [x] Stress test performa greedy meshing `32×32×32` & optimasi state rendering via `StudioState`.
- [x] Command Palette (`Ctrl/Cmd + K`), shortcut kontekstual, dan starter templates (Biped Voxel Character, 32×32 Sprite, Low-Poly Primitives).
- [x] CI/CD build & packaging otomatis lintas platform (`.github/workflows/ci-release.yml`: Linux, Windows, macOS).

---

## Phase 7 — Semi-Realistic Indie 3D Studio, PBR, Smooth Skinning & Complete MCP Toolset
**Status**: `DONE` (Checkpoint 7 — `cargo fmt`, `clippy`, `test` 54/54 PASS, `knl-view` synced)
**Target**: Kualitas visual mendekati studio 3D semi-realistis / indie dan orkestrasi MCP tanpa hambatan untuk AI agent eksternal.

- [x] **Pilar #1 — PBR Material & Tangent-Space Normal Map**: Per-mesh `MeshMaterial { metallic, roughness, emissive }`, live specular/emissive/normal-map di `mesh_3d.wgsl`, `.obj` (`vt`) & `.glb` (`TEXCOORD_0`) UV preservation, dan export `normalTexture` + PBR factors ke `.glb`.
- [x] **Pilar #2 — 3D Texture Painting (`Mir X`) & Sculpting**: Auto-UV 3×2 box-atlas projection, `PaintMeshTexture` dengan X-mirror symmetry (`Mir X`), custom `.png`/`.jpg` texture & normal map loader, `TranslateMeshFace`, `InsetMeshFace`, `ExtrudeMeshFace`, `BevelMesh` (Doo-Sabin edge/corner chamfer), Catmull-Clark `SmoothSubdivideMesh`, Shade Smooth, serta 7 primitif (`Cube`, `Plane`, `Cylinder`, `Cone`, `Sphere`, `Torus`, `Capsule`).
- [x] **Pilar #3 — Auto-Weight Smooth Skinning (`.glb`)**: `AutoSkinSolver` (`JOINTS_0` / `WEIGHTS_0` 4-bone normalized weights + `inverseBindMatrices` + `skins` glTF 2.0) dan custom keyframe animation editor (`AddAnimationClip`, `SetAnimationKeyframe`).
- [x] **Pilar #4 — Soft Studio Ground Shadow & Live MCP**: `ShadowPass` (`ground_shadow.wgsl`) di mode Render Preview, Live HTTP MCP server (`127.0.0.1:7790/mcp`) dengan token persisten yang dapat dirotasi, 24 MCP tools (`scene_inspect`, `palette_set_color`, `scene_set_node_transform`, `mesh_inspect`, `mesh_inset_face`, `mesh_extrude_face`, `mesh_bevel`, dll.), dan 5 MCP skills (`prompts/list`).
