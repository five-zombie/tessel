# v1.5 Plan — Live Viewport Skinning, Morph Deformation & Low-Poly Studio Parity

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 102/102 PASS, live posed PUBG visual verified, `knl-view` synced)

## Checklist
- [x] **1. Live Viewport Linear Blend Skinning & Morph Deformation (`tessel-core` + `tessel-render`)**:
  - Tambah `AutoSkinSolver::skin_matrices(&self, rig: &CharacterRig) -> Vec<Mat4>` dan `deform_point_normal(...)` di `tessel-core::character::skin` + unit test.
  - Terapkan deformasi *morph targets* (`rig.morph_weights`) dan *Linear Blend Skinning* (manual `skin_weights` override + rigid `bindings` + smooth `AutoSkinSolver`) pada `ViewportRenderer::sync_scene` untuk render live GUI maupun `viewport_screenshot`.
- [x] **2. Low-Poly & Humanoid Studio UI Parity (`tessel-app`)**:
  - Tambahkan aksi `Subdivide Face`, `Mirror Mesh X`, `Apply Xform`, `Project UVs` di Toolbar Low-Poly serta `Humanoid 19` di Toolbar Character.
- [x] **3. Verifikasi End-to-End & Uji Visual Pose PUBG**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**102 passed, 0 failed**).
  - Uji visual live `viewport_screenshot` karakter PUBG 1:1 (rest pose simetris penuh via `mesh_apply_transform` + `mesh_mirror`, close-up helm Altyn, serta live combat stance skinning aktif) + `knl-view sources sync`.
