# Roadmap Plan — Post-v5.9 Large-Scene Camera/Sun Navigation & Shortcut Keys Modal

**Status:** `DONE` (2026-11-28) — Seluruh Phase Q–R (**Q1** oleh `neon`, **Q2/Q3/R1/R2** oleh `hydrogen`) telah selesai diimplementasikan, diaudit (`audit.md` + raw adversarial audit), diperbaiki, dan diverifikasi (`327 passed, 0 failed`).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: medium
risk: high
required_model: neon
```

> **Catatan Routing:** Secara keseluruhan plan memiliki `required_model: neon` karena Sub-Plan **Q1** menyentuh `tessel-render` + `tessel-app` dengan risiko presisi depth/shadow/fog. Namun sebagian besar sub-plan UI lokal (`Q2`, `Q3`, `R1`, `R2`) cukup dikerjakan oleh **`hydrogen`** (lihat tabel per fase di bawah).

---

## 1. Konteks Baseline & Audit Terbuka

- **Baseline saat ini:** `v5.9` (`v1.0`–`v5.9`, Phase A–C, Phase F–I, Phase J–M, Phase N–P, Floating Rotate Gizmo, Rig Connector/Groups/Rig I/O, Cinematic HDR, & Pixel 4K/Zoom-Out/RLE: **DONE**).
- **Status `roasted/`:** Seluruh laporan lama (`full-workspace-audit_v1..v3`, `viewport-gadget-drag-pov_v1`, `mode-switch-canvas-dialog_v1`, `object-select-place-rotate-gizmo_v1`, `pixel-4k-live-findings_v1`, `qwen-mcp-friction_v1`, `gltf-morphed-order-assert_v1`, dll.) sudah **CLOSED / FIXED**.
- **Temuan `roasted/` yang diselesaikan oleh plan ini (kini `CLOSED / FIXED`):**
  - [`roasted/large-object-sun-camera-distance_v1.md`](../roasted/large-object-sun-camera-distance_v1.md) — `P2 BUG` (`CLOSED / FIXED`, 2026-11-28):
    1. Gizmo **Sun** terkunci pada radius `(camera.distance * 0.36).clamp(2.2, 5.5)` sehingga tenggelam di dalam objek besar.
    2. Gizmo **Camera (`showcase_camera`)** terkunci di `distance = 4.2` tanpa kontrol jarak pada drag gizmo.
    3. `OrbitCamera` memiliki batas statis `MAX_DISTANCE = 120.0` dan `far = 200.0`.
    4. **Pan 3D (`camera.pan`)** tersembunyi di `Shift + drag`, sehingga objek di luar center terasa tidak bisa digeser ke kiri/kanan/atas/bawah.
    5. Belum ada **tombol/menu Shortcut Keys** dengan modal daftar lengkap seluruh shortcut key.
- **Tetap Di Luar Cakupan (*By Design* / Pending Premium per [`docs/known-limitations.md`](../docs/known-limitations.md) §3):**
  - Runtime Particle/Trail VFX & Runtime Physics/Ragdoll (*out of scope — glTF 2.0 purity*).
  - Batas kedalaman grup 16-hop pada `SetNodeParent` (*by design*).
  - Produk premium terpisah: [`multi-agent-premium-plan.md`](../futures/multi-agent-premium-plan.md) & [`remote-web-adapter-premium-plan.md`](../futures/remote-web-adapter-premium-plan.md) (`PENDING`).

---

## 2. Fase Eksekusi & Routing Model (`plan-model-routing-v1`)

Aturan deterministik: `IF crates_touched >= 2 OR contract_change == true OR complexity == "high" OR risk == "high" THEN neon ELSE hydrogen`.

### Phase Q — Large-Scene Camera & Sun Gizmo Distance

| Sub-Plan | Cakupan Teknis & Lokasi | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **Q1. Perluas Batas `OrbitCamera` & Depth/Shadow Parity** | Naikkan `MAX_CAMERA_DISTANCE = 1000.0`, tambahkan `set_distance` & `effective_clip_planes()` (`Depth32Float` `far/near <= 4000`, perspective & ortho) di `crates/tessel-render/src/camera.rs`, perbaiki texel-scaled shadow bias + NPR/PBR fog (`mesh_pass.rs`), grid Nyquist/low-pitch (`grid.wgsl`), `outline_hull.wgsl`, `glass_3d.wgsl`, `ground_shadow.wgsl`, voxel DDA AABB slab-entry (`voxel/ops.rs`), & paritas `tessel-app`/`tessel-ai` | 2 (`tessel-render`, `tessel-app`) | `false` | `medium` | `high` | **`neon`** — **`DONE` (2026-11-28)** |
| **Q2. Sun Gizmo Adaptive Radius** | Hitung radius bounding scene aktif (`scene_world_bounds` + cache per `scene_uid`/`revision`/animasi) di `crates/tessel-app/src/ui/viewport.rs` dan skalakan `sun_gizmo_radius` secara adaptif (hapus batas keras `5.5`) agar ikon Sun selalu berada di luar objek besar | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-28)** |
| **Q3. Kontrol Jarak `showcase_camera` di Gizmo** | Tambahkan kontrol dolly jarak (`distance`) via `Ctrl/Cmd + Drag` & `Scroll` pada `SceneGadgetDrag::Camera` di `crates/tessel-app/src/ui/viewport.rs` (plus rollback `Esc`) | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-28)** |

### Phase R — 3D Pan Ergonomics & Shortcut Keys Modal

| Sub-Plan | Cakupan Teknis & Lokasi | `crates_touched` | `contract_change` | `complexity` | `risk` | `required_model` |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **R1. Ergonomi Pan 3D & Focus Selected (`F`)** | Tambah `MMB Drag` pan langsung, tombol HUD **Pan View** (`StudioState::pan_view`), shortcut `F` (*Focus Selected/Scene*) & `Shift+F` (*Reset Camera*) di `viewport.rs`, `input.rs`, `command_palette.rs`, & `status_bar.rs` | 1 (`tessel-app`) | `false` | `medium` | `low` | **`hydrogen`** — **`DONE` (2026-11-28)** |
| **R2. Menu & Modal Daftar Semua Shortcut Key** | Tambah 1 tombol **Shortcut Keys (?)** (`ToolIcon::Keyboard`) di `top_bar.rs`, shortcut `?`, dan modal daftar lengkap seluruh shortcut di `crates/tessel-app/src/ui/shortcuts_dialog.rs` | 1 (`tessel-app`) | `false` | `low` | `low` | **`hydrogen`** — **`DONE` (2026-11-28)** |

---

## 3. Penugasan Eksekusi Model (`Model Assignment`)

- **Model `neon` (Ditugaskan ke Phase Q1):**
  - Mengerjakan **Q1** (`crates/tessel-render/src/camera.rs`, `crates/tessel-app/`): memperluas/membuat adaptif `MAX_DISTANCE` dan `far` pada `OrbitCamera` serta memverifikasi tidak ada regresi pada depth buffer, grid, fog, maupun directional shadow map.
  - Wajib dijalankan oleh **`neon`** sesuai `plan-model-routing-v1` (`crates_touched = 2`, `risk = high`).
- **Model `hydrogen` (Ditugaskan ke Phase Q2, Q3, R1, R2):**
  - Mengerjakan **Q2** (`sun_gizmo_radius` adaptif), **Q3** (kontrol jarak `showcase_camera` di gizmo), **R1** (ergonomi Pan 3D + *Focus Selected* `F`), dan **R2** (menu & modal daftar seluruh shortcut key).
  - Seluruhnya terisolasi pada 1 crate (`tessel-app`), `contract_change = false`, `risk = low`, sehingga optimal dieksekusi oleh **`hydrogen`** setelah `Q1` selesai.

## 4. Urutan Eksekusi yang Disarankan

1. **Jalankan `Q1` terlebih dahulu dengan `neon`** — karena perubahan `MAX_DISTANCE` / `far` di `tessel-render` memengaruhi proyeksi viewport, shadow pass, dan fog.
2. **Lanjutkan `Q2`, `Q3`, `R1`, dan `R2` dengan `hydrogen`** — seluruhnya terisolasi di `tessel-app` (`viewport.rs`, `top_bar.rs`, `input.rs`, modal UI) tanpa mengubah `Command` bus, format `.tessel`, atau skema MCP.
