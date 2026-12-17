# Roast: Character & Scene Timeline — GUI, MCP & Potential Gaps (`v1`)

Audit fokus domain **Character** dan **Timeline** pada `tessel-core`, `tessel-app`, dan `tessel-ai` per `2026-12-14`.

---

## Ringkasan Klasifikasi

| ID | Area | Ringkasan | Severity | Class |
| --- | --- | --- | --- | --- |
| `CH-01` | Core / GUI / MCP | Animasi non-rig (`NodeTransformTrack`, `VisibilityTrack`, `scene_create_clip`) dipaksa menumpang di `CharacterRig` dan tool `character_anim` | `P1` | `DEBT` |
| `CH-02` | GUI (`tessel-app`) | `VoxelVolume` masuk daftar skinning target & mendapat checkbox `"Skinned by Rig"`, padahal `AutoSkinSolver` hanya untuk `LowPolyMesh` | `P2` | `BUG` |
| `CH-03` | GUI (`tessel-app`) | Fitur Character yang sudah ada di core/MCP belum punya UI di GUI (`generate_gait_clip`, `generate_action_clip`, `apply_anatomical_limits`, `evaluate_balance`, `create_bone_grid`, `stick_gizmo_pose`) | `P2` | `CEILING` |
| `CH-04` | Core / GUI / MCP | `retarget_clip_from_mixamo` (`MIXAMO_TO_TESSEL_MAP`) sudah ada di `tessel-core`, tetapi 0 pemanggil di `tessel-app` maupun `tessel-ai` | `P2` | `DEBT` |
| `CH-05` | GUI (`tessel-app`) | Timeline masih berupa 1 baris scrubber `54px` + scroll drawer `130px`, belum menjadi multi-track Scene Timeline / Dope Sheet / NLE ala video editor | `P2` | `CEILING` |
| `CH-06` | GUI (`tessel-app`) | Tidak ada IK handle drag langsung di viewport, 3D onion skinning, motion trail, multi-character rig UI, maupun Mirror/Smooth/Normalize pada Weight Paint | `P2` | `CEILING` |
| `CH-07` | GUI (`tessel-app`) | Tombol `+` Outliner di `AppMode::Character` membuat `LowPolyMesh` Cube / `VoxelVolume` mentah alih-alih aksi rig/bone/socket | `P3` | `DEBT` |

---

## Detail Temuan

### 1. `CH-01` — Scene Animation Dipaksa Menumpang di `CharacterRig`
- **Severity**: `P1`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/ui/timeline.rs:2060-2104`
  - `crates/tessel-ai/src/tools/grouped.rs:434-437`
- **Temuan**:
  `NodeTransformTrack`, `VisibilityTrack`, `MorphWeightTrack`, dan `AnimationEventKey` disimpan di dalam `CharacterRig.animations`. Di GUI, tombol `+ Scene Clip (No Rig)` tetap memanggil `Command::AddAnimationClip` yang menginisialisasi `CharacterRig::default()`. Di MCP, `scene_create_clip`, `set_node_keyframe`, `set_visibility_keyframe`, dan `set_morph_weight` ditempatkan di `character_anim` (`ToolMode::Character`), sehingga animasi scene non-karakter terikat ke domain Character.

### 2. `CH-02` — `VoxelVolume` Ditampilkan sebagai Target `Skinned by Rig`
- **Severity**: `P2`
- **Class**: `BUG`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector.rs:1284-1287, 3459-3475`
- **Temuan**:
  Daftar target rig dan checkbox `"Skinned by Rig"` (`should_skin_node`) menerima `NodeKind::VoxelVolume | NodeKind::LowPolyMesh`, padahal skinning vertex (`AutoSkinSolver`) hanya berlaku untuk `LowPolyMesh` (untuk `VoxelVolume` hanya relevan rigid *bind* ke bone).

### 3. `CH-03` — Fitur Core/MCP Character Belum Terekspos di GUI
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-core/src/character/mod.rs:16-30`
  - `crates/tessel-ai/src/translator/character_m5.rs:1-65`
  - `crates/tessel-app/src/ui/inspector_s5.rs`
  - `crates/tessel-app/src/ui/toolbar.rs:936-1035`
- **Temuan**:
  Fitur yang sudah tersedia di `tessel-core` & `tessel-ai` namun memiliki **0 pemanggil** di `crates/tessel-app/`:
  - `generate_gait_clip` & `generate_action_clip` (`jump`, `side_hop`, `power_slide`, `kinetic_strike`, `landing_roll`, `vault_mantle`)
  - `apply_anatomical_limits_to_rig` (`humanoid` / `quadruped` / `avian`) & `evaluate_balance` (CoM + Support Polygon)
  - `create_bone_grid` (generator grid tulang kain/rambut)
  - `apply_stick_gizmo_pose`

### 4. `CH-04` — `retarget_clip_from_mixamo` Tidak Terhubung ke GUI Maupun MCP
- **Severity**: `P2`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-core/src/character/constraints.rs` (`retarget_clip_from_mixamo`, `MIXAMO_TO_TESSEL_MAP`)
- **Temuan**:
  Fungsi retargeting Mixamo sudah diimplementasikan dan di-export di `tessel-core/src/character/mod.rs:22-24`, tetapi belum memiliki pemanggil sama sekali di `tessel-app` maupun `tessel-ai`.

### 5. `CH-05` — Timeline Belum Berbentuk Multi-Track Scene Timeline (NLE / Dope Sheet)
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-app/src/ui/timeline.rs:29-36, 787-806, 1625-1720`
- **Temuan**:
  `show_timeline_canvas` hanya merender 1 baris scrubber `54px` untuk `selected_bone`. Track multi-domain (`NodeTransform`, `Visibility`, `ParentSwitch`, `Events`, `Layers`) disembunyikan dalam scroll drawer `130px` berbasis form tab. Belum ada:
  - Multi-track rows per bone/node/camera/event dengan keyframe yang bisa di-select, geser, & copy-paste;
  - Visual clip blocks ala video editor / NLA (drag, trim, loop, blend `Override`/`Additive`);
  - Mini curve editor untuk `CubicBezier` (saat ini hanya 4 angka `x1, y1, x2, y2`).

### 6. `CH-06` — Keterbatasan Ergonomi Posing, Weight Paint, & Multi-Rig di GUI
- **Severity**: `P2`
- **Class**: `CEILING`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector_s5.rs:101-119`
  - `crates/tessel-app/src/ui/toolbar.rs:936-1035`
- **Temuan**:
  - 2-Bone IK dan Chain IK di GUI masih berbasis input angka `[x, y, z]`, belum mendukung drag handle IK + pole vector langsung di viewport 3D.
  - Belum ada 3D onion skinning (ghost pose), motion trail, Pose Mirror/Preset quick-bar di toolbar Character, UI *Mirror X / Smooth / Normalize* untuk Weight Paint, maupun manajemen multi-karakter (`append` + `prefix` + `offset`) di GUI.

### 7. `CH-07` — Outliner `+` di Mode Character Membuat Mesh/Voxel Mentah
- **Severity**: `P3`
- **Class**: `DEBT`
- **Lokasi**:
  - `crates/tessel-app/src/ui/inspector.rs:2285-2291, 2359-2372`
- **Temuan**:
  Tombol `+` Outliner pada `AppMode::Character` mengeksekusi `CreatePrimitiveMesh` Cube (atau `CreateVoxelVolume`), bukan aksi yang relevan dengan hierarki rig/bone/socket.
