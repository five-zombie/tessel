# Tidak Ada Pemisahan Tool Select vs Placing Object & Belum Ada Gizmo Rotasi

Severity: P2
Class: DEBT

Tanggal: 2026-11-27.
Laporan dari user:
1. Tidak ada pemisahan tool yang jelas antara **Selecting Object** (untuk move, rotate, dll) dan **Placing Object** — membuat alur mengatur objek di viewport 3D terasa sulit dan tumpang tindih.
2. **Rotasi** objek lewat viewport gizmo juga belum ada.

Lokasi kode:
- Toolbar mode & tools: [toolbar.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/toolbar.rs#L136-L253)
- Input gizmo & klik viewport 3D: [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L149-L360), [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L514-L632), [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L693-L708)
- Render gizmo 3D: [overlay_pass.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/overlay_pass.rs#L345-L354)
- Picking gizmo 3D: [camera.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L216-L239)

---

## 1. Ringkasan

Saat ini workflow manipulasi objek di viewport 3D belum memisahkan tool **Select / Transform** dengan **Place / Create**, dan viewport gizmo baru mendukung **Move (translasi X/Y/Z)** saja. Akibatnya user kesulitan membedakan kapan klik di viewport berarti *memilih/menggeser/memutar objek* vs *menempatkan/mengedit konten*, serta harus mengatur rotasi objek secara manual lewat input angka di panel Inspector.

---

## 2. Bukti Kode

1. **Tidak Ada Tool Terpisah untuk Select vs Placing Object:**
   - **Voxel Mode ([toolbar.rs:136-152](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/toolbar.rs#L136-L152))**: `VoxelTool::ALL` hanya berisi `Place`, `Erase`, `Paint`, `BoxFill`, dan `Eyedropper`. Tidak ada tool `Select` untuk memilih/menggeser/memutar node tanpa memicu aksi edit voxel ([viewport.rs:178-181](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L178-L181)).
   - **Low-Poly Mode ([toolbar.rs:191-214](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/toolbar.rs#L191-L214))**: Tombol `SHAPE` (`Cube`, `Plane`, `Cylinder`, `Cone`, `Sphere`, `Torus`, `Capsule`) langsung men-spawn objek ke scene (bukan *placing tool* berbasis raycast posisi kursor di viewport). Sementara mode *Select* di viewport hanya aktif secara implisit saat `lowpoly_paint_mode == false` dan `sculpt_mode == false` ([viewport.rs:191-193](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L191-L193)).
   - **Viewport HUD Toggle ([viewport.rs:693-708](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L693-L708))**: Tombol `Select Mode` vs `Handfree Mode` hanya mengatur `!free_view` (mengaktifkan/menonaktifkan *primary-button orbit*), bukan memisahkan tool **Select/Transform** dari **Place**.

2. **Rotasi Gizmo Belum Ada:**
   - **Overlay Pass ([overlay_pass.rs:345-354](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/overlay_pass.rs#L345-L354))**: Untuk `scene.selected_node`, renderer hanya memanggil `push_move_gizmo(&mut lines, world_origin, active_gizmo_axis)`.
   - **Picking ([camera.rs:216-239](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs#L216-L239))**: Hanya tersedia `pick_move_gizmo`.
   - **Input Drag ([viewport.rs:514-632](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs#L514-L632))**: `GizmoDragState` dan `handle_gizmo_drag_input` hanya menghitung delta sumbu lurus dan memodifikasi `preview_tx.translation` melalui `Command::SetNodeTransform`. Belum ada ring gizmo rotasi (X/Y/Z) maupun transform mode switcher (`Move` / `Rotate` / `Scale`).

---

## 3. Dampak

- User rawan salah klik antara menempatkan/mengedit objek dan memilih objek untuk ditransformasikan.
- Penempatan objek baru (*placing*) tidak bisa diarahkan langsung ke titik target di permukaan/grid viewport.
- Rotasi objek di viewport 3D tidak dapat dilakukan secara visual/interaktif menggunakan gizmo.

---

## 4. Rekomendasi Perbaikan (Status: FIXED — 2026-11-27, Plan O1 & O2)

1. **Pisahkan Tool `Select` vs `Place` di Toolbar / State:**
   - Tambahkan state tool transformasi eksplisit (mis. `TransformTool::SelectMove`, `TransformTool::Rotate`, `TransformTool::Scale`) yang terpisah dari aksi **Place / Spawn** (seperti `VoxelTool::Place` atau *interactive primitive placement* di atas grid/permukaan).
   - Pastikan saat tool `Select`/`Move`/`Rotate` aktif, klik di viewport memilih node atau men-drag gizmo tanpa memicu *voxel place* atau *paint/sculpt*.
2. **Tambahkan Rotate Gizmo (dan Switcher Move/Rotate):**
   - Tambahkan `push_rotate_gizmo` (ring X/Y/Z di sekitar `world_origin`) di [overlay_pass.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/overlay_pass.rs) dan `pick_rotate_gizmo` di [camera.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-render/src/camera.rs).
   - Perluas `GizmoDragState` / `handle_gizmo_drag_input` di [viewport.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/viewport.rs) untuk memutar `preview_tx.rotation` (quaternion) di sekitar sumbu lokal/dunia dan menyimpannya lewat `Command::SetNodeTransform` agar mendukung Undo/Redo.
3. **Interactive Placing Object:**
   - Sediakan preview ghost + raycast ke grid `y = 0` atau permukaan mesh saat mode *Placing* aktif sebelum klik untuk menempatkan objek.

> **Kalibrasi 2026-11-27 (`post-v5-9-floating-rotate-gizmo-plan.md`):** Gizmo rotasi 3-ring wireframe (`push_rotate_gizmo` / `pick_rotate_gizmo`) digantikan oleh **Floating Circular Trackball Disc** *screen-space* di [rotate_gizmo.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/rotate_gizmo.rs) dengan fill putih semi-transparan saat di-press, 4 child floating pills (`Free`/`X`/`Y`/`Z`), dan angle ruler di kanan bawah viewport.
