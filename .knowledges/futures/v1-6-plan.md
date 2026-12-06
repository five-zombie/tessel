# v1.6 Plan — Production Humanoid Skinning & Starter Animations

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 103/103 PASS, visual posed PUBG verified, `knl-view` synced)

## Checklist
- [x] **1. Perbaikan `AutoSkinSolver` (`tessel-core::character::skin`)**:
  - Perbaiki panjang kapsul leaf bone (`LeftHand`/`RightHand`/`LeftFoot`/`RightFoot`) agar mengikuti arah tulang proporsional (`0.15 * scale`, tidak jatuh ke `y = 0.0`).
  - Isolasi lateral kiri/kanan (`±X`) + pemangkasan noise weight `< 2%` sebelum normalisasi untuk mencegah kebocoran weight antar ekstremitas kiri dan kanan.
- [x] **2. Animasi Bawaan 19-Bone (`tessel-core::character::anim` & `rig.rs`)**:
  - Tambahkan `AnimationClip::humanoid_idle()` dan `AnimationClip::humanoid_walk()` pada `CharacterRig::humanoid_template()`.
- [x] **3. MCP Skinning Diagnostics (`character_inspect_weights` di `tessel-ai`)**:
  - Tambah tool untuk memeriksa distribusi bone weight & rigid binding pada titik 3D / node.
- [x] **4. Verifikasi Workspace & Uji Visual Pose PUBG**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**103 passed, 0 failed**).
  - Verifikasi visual pose *Combat Stance* PUBG tanpa distorsi holster/sepatu (`RightBoot` = `RightFoot 1.0`) + `knl-view sources sync`.
