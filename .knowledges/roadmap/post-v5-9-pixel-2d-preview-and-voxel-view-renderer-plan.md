# Post-v5.9 Dedicated 2D Pixel Preview & Voxel-Native View Renderer Plan

**Status:** `DONE` (`PV1–PV4: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: medium
risk: low
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`PV1`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: medium`, `risk: low` — jendela/panel **2D Pixel Preview** khusus `AppMode::Pixel` standalone lengkap dengan skala `1:1`/`2x`/`4x`/`Fit`, animasi *loop*, *3×3 tiled wrap*, & background swatch).
> - **`PV2`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-render`, `tessel-app`], `contract_change: false`, `complexity: medium`, `risk: low` — generator mesh **Voxel Character Proxy** berbasis blok kubus voxel di `tessel-render` sebagai `WalkthroughHelperVisual::VoxelCharacter`, menggantikan `HumanClay` saat di mode Voxel).
> - **`PV3`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-app`], `contract_change: false`, `complexity: low`, `risk: low` — penyesuaian `View Renderer` khusus `AppMode::Voxel` [kontrol look-dev/lighting voxel + auto-pilih `VoxelCharacter`], serta isolasi `TesselStudio` tetap unified).
> - **`PV4`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-render`, `tessel-app`], `contract_change: false`, `complexity: low`, `risk: low` — unit test 2D Pixel Preview, proporsi & *voxel-block* geometry test, serta `gpu_smoke` untuk `VoxelCharacter`).

---

## 1. Latar Belakang & Tujuan

1. **Khusus 2D (`AppMode::Pixel` Standalone):**
   - Pixel art dinilai di ruang **2D ortografis** (`1:1`, animasi *loop*, *seamless tile*), bukan lewat 3D *walkthrough* / *Human Clay*.
   - **Solusi:** Di `AppMode::Pixel` standalone, tombol preview membuka **2D Pixel Preview** khusus (bukan 3D `View Renderer`). Di `TesselStudio` (gabungan Pixel + Voxel + Poly dalam ruang 3D), `View Renderer` tetap unified agar sprite/billboard pixel bisa dicek proporsinya di scene 3D.
2. **Khusus Voxel (`AppMode::Voxel` Standalone):**
   - Voxel tetap membutuhkan `View Renderer` untuk evaluasi pencahayaan, bayangan, material (*glass*/*emissive*), dan skala bangunan/environment, namun karakter helper-nya tidak cocok memakai *Human Clay* yang halus.
   - **Solusi:** `View Renderer` di `AppMode::Voxel` memakai mode khusus **Voxel View Renderer** dan **Spawn Character Helper** otomatis menggunakan **Voxel Character Proxy** (tersusun dari blok kubus voxel bertepi tegas, bukan *Human Clay*).

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **PV1** | **2D Pixel Preview** khusus `AppMode::Pixel` standalone (`1:1`/`2x`/`4x`/`Fit`, animasi loop, `3×3` tile wrap, background swatch) | 1 (`app`) | `false` | `medium` | `low` | **`hydrogen`** | Medium | `DONE` |
| **PV2** | **Voxel Character Proxy** (`WalkthroughHelperVisual::VoxelCharacter`) berbasis blok kubus voxel di `tessel-render` & `tessel-app` | 2 (`render`, `app`) | `false` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **PV3** | **Voxel View Renderer Mode** (`view_renderer_bar.rs`, `top_bar.rs`, `app.rs`): auto-pilih `VoxelCharacter` di `AppMode::Voxel` & opsi look-dev voxel | 1 (`app`) | `false` | `low` | `low` | **`hydrogen`** | Low | `DONE` |
| **PV4** | Unit tests (`pixel_preview`, `voxel_character` bounds/faces, mode gating) & `gpu_smoke` headless | 2 (`render`, `app`) | `false` | `low` | `low` | **`neon`** | Low | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase PV1 — Dedicated 2D Pixel Preview (DONE)
- *Implemented in:* `crates/tessel-app/src/ui/pixel_preview.rs`, `crates/tessel-app/src/ui/top_bar.rs`, `crates/tessel-app/src/ui/command_palette.rs`, `crates/tessel-app/src/app.rs`, `crates/tessel-app/src/ui/mod.rs`.
1. **`crates/tessel-app/src/ui/pixel_preview.rs` (baru, SRP)**:
   - Buat floating/docked preview panel khusus 2D (*read-only*, tanpa mutasi `SceneState`) yang merender komposit `PixelCanvas` aktif ke tekstur `egui::TextureHandle` (nearest-neighbor filtering agar piksel tetap tajam).
   - Kontrol ringkas:
     - **Zoom Preset**: `1:1`, `2x`, `4x`, `Fit`.
     - **Animation Playback**: Play/Pause + FPS sesuai `PixelCanvas`, menampilkan frame aktif secara *live*.
     - **Tile Wrap**: Toggle `1×1` vs `3×3` (*seamless tileset check*).
     - **Backdrop**: `Checkerboard` / `Dark` / `Light`.
2. **`crates/tessel-app/src/ui/top_bar.rs`, `command_palette.rs`, & `app.rs`**:
   - Saat `!scene.is_studio_workspace() && scene.active_mode == AppMode::Pixel`, tombol di top bar menampilkan **`2D Preview`** dan membuka/menutup `PixelPreviewState` (tidak masuk ke 3D `ViewRendererState`).
   - Di `TesselStudio`, tombol tetap **`View Renderer`** (unified 3D walkthrough).

### Fase PV2 — Voxel Character Proxy (DONE)
- *Implemented in:* `crates/tessel-render/src/voxel_character.rs`, `crates/tessel-render/src/human_clay.rs`, `crates/tessel-render/src/mesh_pass.rs`, `crates/tessel-render/src/overlay_pass.rs`, `crates/tessel-render/src/viewport.rs`, `crates/tessel-render/src/lib.rs`, `crates/tessel-app/src/ui/view_renderer_bar.rs`.
1. **`crates/tessel-render/src/voxel_character.rs` (baru, SRP) & `human_clay.rs`**:
   - Tambah varian `WalkthroughHelperVisual::VoxelCharacter` (label `"Voxel Char"`).
   - Buat generator statis *unit-height* (`y in [0.0, 1.0]`, menghadap `-Z`) yang membangun karakter humanoid dari **blok-blok kubus voxel** (*crisp flat-shaded voxel cubes*: kepala kubus + visor/mata indikator arah pandang, torso blok, pelvis, 2 lengan artikulasi, 2 tungkai artikulasi) menggunakan `StructuralVertex` dan `part_ranges` yang kompatibel dengan `MeshPass` (`structural_clay.wgsl`).
   - Pertahankan warna status fisik (`grounded` netral, `airborne` kuning lembut, `blocked_by_wall` merah lembut) dan animasi ayun lengan/kaki saat berjalan.
2. **`crates/tessel-render/src/mesh_pass.rs`, `overlay_pass.rs`, `viewport.rs`, `lib.rs`**:
   - Upload & render buffer `VoxelCharacterMesh` ketika `WalkthroughCapsuleOverlay.visual == WalkthroughHelperVisual::VoxelCharacter`.

### Fase PV3 — Voxel View Renderer Mode (DONE)
- *Implemented in:* `crates/tessel-app/src/app.rs`, `crates/tessel-app/src/ui/view_renderer_bar.rs`.
1. **`crates/tessel-app/src/app.rs` & `ui/view_renderer_bar.rs`**:
   - Saat masuk `View Renderer` dari `AppMode::Voxel` (standalone), otomatis set `walkthrough_helper_visual = WalkthroughHelperVisual::VoxelCharacter` (toggle yang tersedia di bar: **`Voxel Char`** ↔ **`Capsule Wire`**, tanpa menampilkan `Human Clay`).
   - Di `AppMode::LowPoly` / `Character` / `TesselStudio`, default tetap `HumanClay` (opsi `Human Clay` / `Voxel Char` / `Capsule Wire` dapat dipilih di `TesselStudio`).
   - Sesuaikan judul & kontrol ringkas `view_renderer_bar.rs` agar di `AppMode::Voxel` menonjolkan kontrol look-dev/lighting cepat (Sun azimuth/elevation & shadow preview) selain *Walkthrough* skala ruang.

### Fase PV4 — Unit Test, GPU Smoke & Quality Gates (`neon`, `DONE`)
- *Implemented in:* `crates/tessel-render/src/voxel_character.rs`, `crates/tessel-render/tests/gpu_smoke.rs`, `crates/tessel-app/src/ui/pixel_preview.rs`, `crates/tessel-app/src/ui/view_renderer_bar.rs`, `crates/tessel-app/src/app.rs`.
1. **`crates/tessel-render/src/voxel_character.rs` & `crates/tessel-render/tests/gpu_smoke.rs`**:
   - Added unit test `pv4_voxel_character_box_face_counts_proportions_and_world_transform_scale` verifying unit height (`[0.0, 1.0]`), bounding box proportions, and facing direction.
   - Added GPU smoke test `smoke_pv4_voxel_character_view_renderer_proxy` rendering `WalkthroughHelperVisual::VoxelCharacter` in headless wgpu context.
2. **`crates/tessel-app/src/ui/pixel_preview.rs`, `crates/tessel-app/src/ui/view_renderer_bar.rs`, & `crates/tessel-app/src/app.rs`**:
   - Added unit tests: `pv4_pixel_preview_backdrops_and_zero_dim_safety`, `pv4_voxel_standalone_bar_visual_toggle_and_look_dev_controls`, `pv4_pixel_standalone_toggles_2d_preview_not_3d_view_renderer`, and `pv4_voxel_standalone_view_renderer_auto_selects_voxel_character`.
3. **Quality Gates Verified**:
   - `cargo fmt --check`: PASS
   - `cargo clippy --workspace --all-targets -- -D warnings`: PASS
   - `cargo test --workspace`: PASS (747 passed, 0 failed, 0 ignored).
   - `cargo tree -p tessel-core --depth 1`: PASS (`glam`, `serde`, `thiserror` only).
   - `knl-view sources sync`: PASS.
