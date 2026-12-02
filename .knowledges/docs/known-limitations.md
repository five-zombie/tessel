# Known Limitations & Scope Boundaries (Pasca-v5.9)

Dokumen ini mencatat batasan teknis aktual, status kematangan perhitungan fisika/bayangan/animasi, serta batasan lingkup yang disengaja (*by design* / YAGNI) pada **Tessel** setelah milestone `v1.0`–`v5.9`, Post-v5.3 Phase A–C, Post-v5.4 Phase F–I, dan Post-v5.9 Phase J–M selesai.

---

## 1. Status Kematangan Fisika, Bayangan, Animasi & Grounding (Audit 2026-11-25)

| Aspek | Status | Ringkasan Teknis |
| --- | --- | --- |
| **Titik Jatuh Bayangan** | Sudah mature (v5.0) | Real directional depth shadow map `2048×2048` (`shadow_depth.wgsl`, `mesh_pass.rs`) dengan *normal-offset bias*, 3×3 PCF, `cast_shadow`/`receive_shadow` per mesh, serta paritas live & headless/turntable. |
| **Animasi (Kinematik)** | Sudah mature (v5.1 / glTF 2.0) | Multi-track (`BoneChannel` SLERP, morph, visibility, parent-switch, node TRS), 5 preset + *Cubic Bezier* (`CUBICSPLINE`), 2-bone analytic IK & multi-bone CCD IK (`solve_chain_ik`), *stepped FPS* & bake, clip layer bake, sub-frame floor clamp, dan surface-raycast grounding v2. |
| **Fisika Dinamis Animasi** | Belum ada (0% runtime / *by design* out of scope) | Tidak ada solver gravitasi, rigid-body, ragdoll, atau collision response runtime. Deformasi sekunder deterministik (Bone Grid multi-chain cloth `character_create_bone_grid`/`character_bake_cloth_wind`, Proxy Cage `mesh_proxy_cage_deform`, Morph Targets penuh `mesh_morph_*`, & VAT `mesh_bake_vat`) tersedia di `v5.4`. |
| **Grounding — Terrain** | Sudah mature (v4.9) | Local-start raycast `-Y` (`step_up_clearance`), multi-surface (`LowPolyMesh` + `VoxelVolume`), footprint multi-ray, two-bone leg IK, foot normal alignment, dan sub-frame clip bake (`rig.rs`). |
| **Grounding — Lengkungan** | Sudah mature (v4.9) | Mendukung *overhang*/jembatan/gua (local-start raycast) serta rotasi *ankle/foot normal alignment* hingga ±45°. |
| **Grounding — Bebatuan** | Sudah mature (v4.9) | Mendukung multi-node `surface_node_ids`, footprint multi-ray (tumit+ujung kaki), dan rotasi normal facet batu. |
| **Grounding — Lain-lain** | Cukup mature (v4.9) | Mendukung multi-objek bertumpuk, `VoxelVolume`, *pelvis tilt*, serta `contact_chains` kustom untuk rig non-humanoid (4 kaki/roda). |
| **Visual NPR / Ink-Wash (*Sumi-e*)** | Sudah mature (v5.2–v5.3) | Fondasi glTF (`COLOR_0`, `AlphaMode::Opaque`/`Mask`/`Blend`, `KHR_materials_unlit`, smooth outline normals, topology validator, UV dilation) + viewport preview `Pbr`/`NprSumie`/`SilhouetteCheck`/`LuminanceValueCheck`, inverted-hull outline (`outline_hull.wgsl`), dark Fresnel, triplanar washi grain, depth ink-fade, & Orthographic/Telephoto camera. |

---

## 2. Batasan Teknis Saat Ini (Rendering, Animasi & Grounding)

1. **Bayangan Direksional Nyata (`shadow_depth.wgsl`, `mesh_pass.rs`)** → *Selesai di [`futures/v5-0-real-shadow-map-plan.md`](../futures/v5-0-real-shadow-map-plan.md)*
   - Depth shadow map `2048×2048` dengan *normal-offset bias*, 3×3 PCF, kontrol per-mesh `cast_shadow`/`receive_shadow`, serta dukungan terrain miring & self-shadowing telah selesai di v5.0 (berjalan di live viewport, `viewport_screenshot`, dan `viewport_render_turntable_gif`).
2. **Kinematik Animasi v2 (`nano.rs`, `ik.rs`, `anim.rs`, `gltf.rs`)** → *Selesai di [`futures/v5-1-kinematic-animation-v2-plan.md`](../futures/v5-1-kinematic-animation-v2-plan.md)*
   - `KeyframeInterpolation::CubicBezier` + ekspor glTF 2.0 `CUBICSPLINE`, solver CCD rantai multi-tulang `solve_chain_ik` (`character_solve_chain_ik`), serta `AnimationClip::stepped_fps` + `bake_stepped` (`character_set_clip_stepped_fps`) telah selesai di v5.1.
3. **Surface-Raycast Grounding (`crates/tessel-core/src/character/rig.rs`)** → *Selesai di [`futures/v4-9-grounding-v2-plan.md`](../futures/v4-9-grounding-v2-plan.md)*
   - Overhang/jembatan/gua (`step_up_clearance`), multi-surface `LowPolyMesh` + `VoxelVolume` (`surface_node_ids`), footprint multi-ray (tumit + ujung kaki), *foot/ankle normal alignment* (`align_foot_normal`), *pelvis tilt*, dan `contact_chains` kustom telah selesai di v4.9.
4. **Pipeline Data & Preview NPR / Ink-Wash (*Sumi-e*) (`mesh/npr.rs`, `gltf.rs`, `mesh_3d.wgsl`, `outline_hull.wgsl`, `mesh_pass.rs`)** → *Selesai di [`futures/v5-2-npr-data-and-gltf-foundation-plan.md`](../futures/v5-2-npr-data-and-gltf-foundation-plan.md) & [`futures/v5-3-npr-sumie-viewport-preview-plan.md`](../futures/v5-3-npr-sumie-viewport-preview-plan.md)*
   - Data authoring & glTF 2.0 (`COLOR_0`, `AlphaMode::Mask`/`Blend`, `KHR_materials_unlit`, smooth outline normals, `crease_edges`, `validate_mesh_topology`, UV gutter dilation) serta viewport preview (`NprSumie`, `SilhouetteCheck`, `LuminanceValueCheck`, inverted-hull outline, dark Fresnel, triplanar washi grain, depth ink-fade, Orthographic/Telephoto camera) telah selesai di v5.2–v5.3.
   - **Catatan glTF 2.0:** Efek shader NPR bersifat *renderer-specific* di viewport; ekspor `.glb` standar membawa tekstur *baked*, `COLOR_0`, `alphaMode`, serta `KHR_materials_unlit`, sehingga shader NPR tetap direplikasi di game engine tujuan.
   - **Catatan Hierarki Grup >16 Level:** `Command::SetNodeParent` membatasi kedalaman hierarki pada 16 hop (`CoreError::OutOfBounds`), dan `SceneState::compute_node_world_matrix` / `has_group_ancestor` membatasi traversal ancestor pada 16 hop; sedangkan `export_glb_bytes` mengekspor seluruh rantai `NodeKind::Group` yang sudah ada ke `.glb` tanpa pemotongan.

---

## 3. Batasan Lingkup yang Disengaja (Out of Scope — Asset Studio / glTF 2.0 Purity)

Fitur-fitur runtime game engine berikut **sengaja tidak dimasukkan** ke `tessel-core` agar arsitektur tetap ringan, deterministik, dan 100% kompatibel dengan standar ekspor **glTF 2.0** (Godot, Unity, Unreal, Three.js):

1. **Particle & Trail VFX System (Runtime)**
   - Belum ada emitter partikel/asap/api runtime.
   - **Pola yang didukung:** Gunakan `mesh_create_ribbon` + `mesh_bake_vat` (`v5.4`), atau mesh rigid + `character_set_visibility_keyframe` (ekspor glTF `STEP` scale) dan/atau `character_set_parent_switch_keyframe` (v4.0).
2. **Fisika Dinamis, Simulasi Ragdoll & Collision Runtime**
   - Tidak ada solver gravitasi/balistik otomatis, *spring/jiggle bone* runtime, simulasi *cloth* runtime, *rigid-body*, *ragdoll*, maupun deteksi/respons tabrakan fisik otomatis.
   - **Pola yang didukung:** Deformasi sekunder deterministik (`v5.4`: Bone Grid cloth rig, Proxy Cage, Morph Targets, VAT) serta animasi kinematik menggunakan `character_set_keyframe` (dengan `interpolation`), `character_clamp_clip_to_floor`, dan `character_set_parent_switch_keyframe`.
3. **Multi-Agent MCP Collaboration**
   - Dipisahkan sebagai produk/repositori premium tersendiri (lihat [`futures/multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md)).

---

## 4. Status Checklist Desain NPR / Ink-Wash (*Sumi-e*) (Pasca-v5.3)

Status 19 aspek kritis authoring & preview **NPR / *cel-shading* / *sumi-e*** setelah `v5.0`–`v5.3` selesai:

1. **Normal Patah & Outline Pecah (*Hard-Edge Split*):** **DONE (`v5.2`)** — `proxy_normals` dan `compute_smooth_outline_normals` (rata-rata normal per posisi vertex mengabaikan hard-edge/UV split).
2. ***Outline Blobbing* di Area Detail:** **DONE (`v5.2`–`v5.3`)** — `COLOR_0.r` (`vertex_colors`) untuk bobot outline per vertex & *distance-compensated width* di `outline_hull.wgsl`.
3. ***Shadow Terminator Artifact* & Rim Control:** **DONE (`v5.0`, `v5.3`)** — Real directional shadow map `2048×2048` + *normal-offset bias* + `cast_shadow`/`receive_shadow` (`v5.0`), 3-band ink ramp & *dark Fresnel ink rim* di `mesh_3d.wgsl` (`v5.3`).
4. ***Texture Swimming* & *Shimmering* Kuas/Kertas:** **DONE (`v5.3`)** — *Object-space / triplanar washi paper grain* di `mesh_3d.wgsl` (anti *shower-door effect*).
5. **Transparansi & *Alpha Sorting* Sapuan Tinta:** **DONE (`v5.2`–`v5.3`)** — `AlphaMode::Opaque`/`Mask`/`Blend` dengan pipeline transparan terpisah dan pemetaan 1:1 ke glTF 2.0 `alphaMode`.
6. **Paritas Viewport vs Ekspor `.glb` (glTF 2.0):** **DONE (`v5.2`–`v5.3`)** — Standarisasi `COLOR_0`, `AlphaMode`, `KHR_materials_unlit`, serta toggle `viewport_set_shading_mode` (`pbr` vs `npr_sumie`).
7. ***Stepped Animation* (*On Twos / On Threes*) & *Smear Frames*:** **DONE (`v5.1`)** — `AnimationClip::stepped_fps` + `bake_stepped` (`character_set_clip_stepped_fps`), dipadukan dengan `MorphTarget` + `VisibilityTrack` untuk *smear frame*.
8. ***Tone Mapping* Palet Tinta & Kertas:** **DONE (`v5.3`)** — Preservasi nilai warna palet tinta/kertas tanpa distorsi Filmic/ACES pada mode `npr_sumie`.
9. ***Atmospheric Depth Fog* & *Outline Fade* (Perspektif Udara *Sumi-e*):** **DONE (`v5.3`)** — *Depth ink-fade* ke warna kertas (*Ma*) di `mesh_3d.wgsl`.
10. ***Stylized Specular* / *MatCap*:** **DONE (`v5.3`, `Phase L2`)** — Stepped/stylized specular dan slot tekstur *MatCap* kustom (`matcap_map`, `matcap_strength`, `mesh_set_npr_slot`) aktif di viewport `npr_sumie` dan diekspor ke glTF extras.
11. ***UV Edge Dilation* / *Gutter Padding*:** **DONE (`v4.2`, `v5.2`)** — Dilasi iteratif untuk map baking (`bake_mesh_maps`/`mesh_fill_smart_material`) dan UV gutter dilation otomatis untuk `MeshTexture` hasil lukisan saat ekspor `.glb` (`v5.2`).
12. **Kamera *Telephoto / Orthographic* & *Billboard Brush Cards*:** **DONE (`v5.3`)** — Mode kamera *Orthographic* dan *Telephoto* tersedia di viewport & showcase; tag *billboard* runtime ditangani di game engine tujuan.
13. **Kualitas Topologi Siluet (*Sliver Triangles* & *Non-Manifold Edges*):** **DONE (`v5.2`)** — `validate_mesh_topology` / `mesh_validate_topology` mendeteksi *sliver triangles*, *degenerate normals*, dan *non-manifold edges*.
14. ***Face SDF Shadow Map* & *Light Direction Override*:** **DONE (`Phase L2`)** — Slot tekstur *Face SDF Shadow Map* (`face_sdf_map`) dengan `face_sdf_light_override` aktif di `mesh_3d.wgsl` dan dapat diatur via `mesh_set_npr_slot`.
15. ***Interior Line / Crease Authoring*:** **DONE (`v4.2`, `v5.2`)** — Curvature/AO/Thickness baking (`v4.2`) + `vertex_colors` (`COLOR_0`) dan `crease_edges` / `mesh_set_crease_edges` (`v5.2`).
16. ***Hatching / Ink-Density Ramp* & Konsistensi *Texel Density*:** **DONE (`v5.3`, `Phase L2`, `Phase M1`)** — 3-band ink density ramp, slot *multi-level hatching ramp* (`hatching_ramp_map`, `hatching_scale`), manual UV seam editor (`mesh_set_uv_seams`), & *auto texel-density normalizer* (`mesh_normalize_texel_density`).
17. **Deformasi *Smooth Outline Normal* pada *Skinned Mesh*:** **DONE (`v5.2`–`v5.3`)** — Smooth outline normal terintegrasi dengan pipeline skinning `tessel-render`.
18. ***Value Hierarchy* & *Silhouette Readability*:** **DONE (`v5.3`)** — Mode `silhouette_check` dan `luminance_value_check` tersedia via `viewport_set_shading_mode`.
19. ***Sub-Pixel Outline Shimmering* & *Anti-Aliasing*:** **DONE (`v5.3`, `Phase L1`)** — *Distance-compensated outline* di `outline_hull.wgsl` + **4× MSAA** opsional pada render target viewport 3D (`npr_look.msaa_samples = 4`) dengan resolve pass & paritas screenshot/turntable.

---

## 5. Evaluasi Kesiapan untuk Produksi Game Indie (Baseline v5.9 — 2026-12-02)

- **Workflow AI-First (206 MCP Tools + Godot 4 / Unity / Unreal / Three.js):** **~98% siap produksi** untuk game indie bergaya **Pixel, Voxel, Low-Poly Stylized, dan NPR / *Sumi-e***, setelah diverifikasi penuh pada audit eksternal (`phases-t4-a2-a3-b1-b2-audit_v1.md`) dan audit adversarial Phase W (`roasted/phase-w-mcp-workspaces-audit_v1.md`, **428/428** workspace tests passing).
- **Workflow Manual (GUI-Only tanpa MCP):** **~85% siap** (Phase C1–C2, Phase F1–F4, serta Multi-Tab GUI `TabManager` Phase W selesai: paritas tombol GUI, interactive weight painting brush, idle redraw & surface recovery, non-blocking dialog/capture, debounce undo, per-tab recovery, dan chained `Save & Quit`).

| Lapisan Produksi Game Indie | Kesiapan | Catatan (v5.9) |
| --- | --- | --- |
| **Voxel Assets & Diorama** | **~95%** | Greedy Meshing + AO, DDA picking, `.vox`/`.glb`, real shadow map, 360° turntable, GPU buffer pooling (`I2`). |
| **Pixel Art & Animasi 2D** | **~92%** | Multi-layer hingga `4096×4096 (4K)` (`pixel_resize_canvas`), compact RLE `.tessel` serialization dengan batas DoS + backward-compat, fit-to-viewport 2D camera (`0.01..=64.0`), onion-skin, frame animasi, `.png`/`.gif`/sprite sheet, Pixel → Voxel. |
| **Low-Poly Props, Terrain & Texturing** | **~93%** | `terrain`, `loft`, `lathe`, `curve_tube`, BVH raycast (`I2`), CPU map baking, Smart Material Lite, paint layers, Morph Targets, Proxy Cage, VAT, Procedural Ribbon, `mesh_cleanup`, ORM packing, `CollisionHull` metadata (`v5.8`), non-destructive `MeshModifier` stack, `mesh_preflight` QA gate (`v5.9`), manual UV seam editor & texel-density normalizer (`M1`), serta organic sculpting brush (`M2`). |
| **Character Rigging & Animasi** | **~94%** | 19-bone humanoid + multi-rig, bone masks, bone scale/limits/properties (`v5.5`), IK/FK blend/Look-At/CopyTransform constraints, `BoneGroup`, `RigSocket`, Mixamo mapping (`v5.6`), Reverse Foot Roll, Spring/Jiggle bake, Pose Library, Animation Events, `BoneColliderMeta` (`v5.7`), Grounding v2, Bone Grid cloth rig & Stick Gizmo (`v5.4`). |
| **Lighting, Shadows & NPR / *Sumi-e*** | **~90%** | Real directional shadow map `2048×2048` + 3×3 PCF, `COLOR_0`, `AlphaMode`, `KHR_materials_unlit`, `outline_hull`, triplanar *washi* grain, `silhouette_check`, look-dev IBL/HDRI presets (`scene_set_lookdev`, `v5.9`), perbaikan seam `outline_hull.wgsl` (`I2`), `4× MSAA` opsional (`L1`), serta slot `MatCap`/`Face SDF`/`Hatching Ramp` (`L2`). |
| **AI / MCP Pipeline (`206` tools)** | **~96%** | Hardened HTTP MCP (`Origin` authority, `/health` auth, bounded worker pool, CSPRNG token `0o600`, `H1`), Sandboxed MCP Workspaces (`W1–W4`: blind `ws_<hex>`, `X-Tessel-Workspace-Id` / body `workspace_id`, 5 tool `workspace_*` MCP-only, isolasi session `stdio` & live reload `settings.json`), strict argument validation (`H2`), Direct AI (`201` tools) SSRF/egress guard + Gemini/Anthropic tool-calling parity + true cancel (`H3`), atomic batch, `tessel batch` CLI, uji paritas & determinisme glTF (`J3`), serta `deny.toml` & fuzz smoke (`J4`). |
| **GUI-Only & Embedded Direct AI** | **~85%** | Paritas tombol GUI (`C1`–`C2`), Multi-Tab GUI ala VS Code (`TabManager` maks 16 tab, `TabMcpScope`, per-tab recovery, multi-tab `Save & Quit` chaining, `W3b`), non-blocking file dialog/capture (`F4`), idle redraw & surface recovery (`F1`–`F2`), serta Direct AI shared Tokio runtime & true cancel (`H3`). |
