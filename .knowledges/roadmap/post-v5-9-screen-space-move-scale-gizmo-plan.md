# Roadmap Plan — Screen-Space Constant Move & Scale Gizmo

**Status:** `DONE` (`G1–G6: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: low
risk: low
required_model: neon
```

> **Alasan Routing (`neon`):** Menyentuh `2` crate (`tessel-render` untuk kalkulasi skala gizmo berbasis kamera, rebuild garis `OverlayPass`, serta render `push_move_gizmo`/`push_scale_gizmo`; dan `tessel-app` untuk sinkronisasi *planar handles* & *ray picking* di `ui/viewport.rs`), sehingga memenuhi syarat `crates_touched >= 2` pada `plan-model-routing-v1`.

---

## 1. Masalah & Tujuan

- **Masalah:**
  1. Pada objek berukuran 100x lebih besar (misalnya `100m+`) dan kamera menjauh mengikuti skala objek, alat bantu Move Gizmo (`X`, `Y`, `Z` beserta *planar handles*) di tengah objek tidak terlihat dan sulit diklik. Pipeline `OverlayPass` sebenarnya sudah memakai `depth_stencil: None` (tidak tertutup oleh body mesh objek), namun ukuran gizmo masih dikunci konstan di *world-space* (`GIZMO_AXIS_LEN = 0.85` meter di `crates/tessel-render/src/overlay_pass.rs`, `GIZMO_PLANE_MIN = 0.20` & `GIZMO_PLANE_MAX = 0.44` di `crates/tessel-render/src/camera.rs`), dan `OverlayPass::update_lines` di `crates/tessel-render/src/viewport.rs` belum memicu rebuild saat jarak/zoom kamera berubah.
  2. Ketika memilih **Group item** (`MainGroup` / `ChildGroup`), posisi gizmo saat ini selalu memakai origin lokal node (`node_world_matrix(selected_id).transform_point3(Vec3::ZERO)`). Jika node Group berada di `[0, 0, 0]` sedangkan *child*-nya berada jauh (misalnya di `[50, 0, 50]`), gizmo muncul jauh dari objek-objek di dalam group tersebut.
  3. **Sun / Key Light** dan **SceneLight (`Spot` / `Rim`)** belum semudah **Showcase Camera** untuk digeser: Showcase Camera memiliki 2 handle (`Position` & `Target`) yang masing-masing menempelkan **3D Move Gizmo (X, Y, Z)**, sedangkan Sun baru berupa 1 titik *screen-space drag* (`azimuth`/`elevation` tanpa handle *Target* & tanpa gizmo X/Y/Z), dan `Spot`/`Rim` `SceneLight` belum memiliki handle **Ujung/Tujuan Cahaya** yang bisa diklik dan digeser dengan 3D Move Gizmo.
- **Tujuan:**
  1. Menjaga ukuran visual dan area *picking* Move & Scale Gizmo tetap konstan di *screen-space* pada semua skala objek (baik `1m` maupun `100m+`) dan pada mode kamera *Perspective* maupun *Orthographic*.
  2. Menempatkan anchor gizmo untuk node **Group** di pusat *world bounds* anak-anaknya (`selected_node_world_bounds`) bila group memiliki *child*, sementara delta transformasi tetap diterapkan ke node Group agar seluruh *child* bergerak bersama secara konsisten.
  3. Memberikan paritas interaksi **Origin & Target 3D Move Gizmo** untuk **Sun / Key Light** dan **Spot/Rim `SceneLight`** setara dengan `ShowcaseCameraHandle::Position` & `Target`.

---

## 2. Spesifikasi Desain & Rencana Eksekusi

| Sub-Task | Crate & File | Perubahan |
| :--- | :--- | :--- |
| **G1. Helper `gizmo_world_axis_len` (Perspective & Ortho)** | `tessel-render` (`camera.rs`, `lib.rs`) | Tambah satu helper `gizmo_world_axis_len(camera: &OrbitCamera, world_origin: Vec3) -> f32` yang menghitung panjang sumbu *world-space* agar ukuran di layar konstan (berbasis jarak ke `world_origin` + `fov_y_radians` pada *Perspective*, atau tinggi viewport pada *Orthographic*, dengan *clamp* minimum yang aman). |
| **G2. Skala Dinamis di `OverlayPass` & Invalidasi Cache Kamera** | `tessel-render` (`overlay_pass.rs`, `viewport.rs`) | Terima `camera: &OrbitCamera` di `OverlayPass::update_lines`, skalakan `push_move_gizmo` (panjang sumbu, panah, dan *planar handles* `XY`/`XZ`/`YZ`) serta `push_scale_gizmo` (panjang sumbu & kotak ujung) memakai `gizmo_world_axis_len`, dan perbarui kondisi rebuild di `viewport.rs` saat jarak/zoom kamera berubah. |
| **G3. Sinkronisasi Overlay & Ray Picking di Viewport UI** | `tessel-app` (`ui/viewport.rs`) | Ganti konstanta `GIZMO_AXIS_LEN`, `GIZMO_PLANE_MIN`, `GIZMO_PLANE_MAX`, dan toleransi `hit_radius` statis pada `draw_move_plane_handles_overlay`, `pick_move_gizmo`, `pick_scale_handle_screen`, `pick_oriented_scale_shaft`, `scale_screen_drag_basis`, serta `draw_scale_gizmo_overlay` agar seluruhnya memakai `gizmo_world_axis_len(camera, world_origin)`. |
| **G4. Anchor Gizmo di Pusat Bounds untuk Group Item** | `tessel-render` (`overlay_pass.rs`), `tessel-app` (`ui/viewport.rs`) | Untuk node `Group` yang memiliki *child*, arahkan `active_gizmo_world_origin` dan origin gizmo di `OverlayPass::update_lines` ke pusat *world bounds* seluruh *child* (menggunakan `selected_node_world_bounds` / agregasi AABB anak), sedangkan mutasi `Command::SetNodeTransform` tetap diterapkan pada node Group tersebut agar seluruh *child* ikut bergerak tanpa merusak offset lokalnya. |
| **G5. Light Origin & Target 3D Move Gizmo Parity (Sun & Spot/Rim)** | `tessel-render` (`overlay_pass.rs`), `tessel-app` (`ui/viewport.rs`) | Tambah handle `Origin` & `Target` beserta **3D Move Gizmo (X, Y, Z + planar squares)** untuk **Sun / Key Light** (menghitung `azimuth`/`elevation` dari vektor `Origin - Target` dan commit via `Command::SetLightDirection`) serta handle **Ujung/Tujuan Cahaya** (`Target`) untuk **Spot/Rim `SceneLight`** (memperbarui arah/rotasi cahaya dari posisi target dan commit via `Command::SetNodeTransform` / `Command::SetSceneLight`), setara dengan `ShowcaseCameraHandle::Position` & `Target`. |
| **G6. Unit Test & Quality Gate** | `tessel-render`, `tessel-app` | Tambah unit test untuk `gizmo_world_axis_len` pada skala `1x` vs `100x` (*Perspective* & *Orthographic*), `pick_move_gizmo` pada jarak `100m+`, anchor gizmo Group di pusat *child bounds*, serta drag `Origin`/`Target` Sun & Spot/Rim Light. Verifikasi `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace`. |

---

## 3. Status Penyelesaian & Verifikasi (`G1–G6: DONE`)

- **Laporan Audit**: [`../roasted/phase-g-screen-space-gizmo-audit_v1.md`](../roasted/phase-g-screen-space-gizmo-audit_v1.md)
- **Quality Gates**:
  - `cargo fmt --check`: **PASS**
  - `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
  - `cargo test --workspace`: **PASS** (**677/677** tests passing, including **32/32** `gpu_smoke`)
