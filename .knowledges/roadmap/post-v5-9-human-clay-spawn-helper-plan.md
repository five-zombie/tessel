# Roadmap Plan — Spawn Character Helper Solid 3D Human Clay Proxy

**Status:** `DONE` (2026-12-13) — Seluruh `HC1`–`HC4` selesai (`tessel-render/src/human_clay.rs`, `structural_clay.wgsl`, `mesh_pass.rs`, `viewport.rs`, `overlay_pass.rs`, `tessel-app/src/ui/view_renderer_bar.rs`, `app.rs`); lolos `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace` (`32/32` `gpu_smoke`).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 2
contract_change: false
complexity: medium
risk: low
required_model: neon
```

> **Alasan Routing (`neon`):** Menyentuh `2` crate (`tessel-render` untuk generator mesh humanoid *matte clay* & draw pass via `structural_clay.wgsl` / `MeshPass`, serta `tessel-app` untuk kontrol opsi tampilan di `view_renderer_bar.rs` / `app.rs`), sehingga memenuhi syarat `crates_touched >= 2` pada `plan-model-routing-v1`.

---

## 1. Masalah & Tujuan

- **Masalah:** *Spawn Character Helper* pada mode *View Renderer* (`Walkthrough`) saat ini hanya digambar sebagai **wireframe garis kapsul** oleh `push_walkthrough_capsule` (`crates/tessel-render/src/overlay_pass.rs`), sehingga kurang merepresentasikan proporsi tubuh manusia sebenarnya (skala pintu, tangga, meja, jarak pandang mata) dibandingkan *mannequin / human clay* solid.
- **Tujuan:** Mengupgrade *Spawn Character Helper* menjadi **Solid 3D Human Clay Proxy** (kepala, leher, torso, pinggul, lengan atas/bawah, paha/betis/kaki) yang dirender dengan shader *matte clay* (`structural_clay.wgsl`), terskala proporsional terhadap `height` & `radius`, menghadap sesuai `yaw`, serta tetap mempertahankan umpan balik status fisik (`grounded` vs `airborne` vs `blocked_by_wall`) tanpa mengotori `SceneState` proyek.

---

## 2. Spesifikasi Desain & Rencana Eksekusi

| Sub-Task | Crate & File | Perubahan |
| :--- | :--- | :--- |
| **HC1. Generator Mesh Humanoid Clay Prosedural** | `tessel-render` (`mesh_pass.rs` / helper khusus) | Buat generator geometri statis *unit-height* (`1.0m`) berbahan primitif low-poly *matte clay* (kepala, torso, pelvis, 2 lengan, 2 kaki, + indikator arah pandang di dada/kepala) yang menghasilkan `StructuralVertex` (24-byte posisi + normal) bersih tanpa tekstur. |
| **HC2. Transform & Status Shading di Render Pass** | `tessel-render` (`mesh_pass.rs`, `viewport.rs`, `overlay_pass.rs`) | Render mesh Human Clay melalui pipeline `structural_clay.wgsl` memakai matriks transform dari `WalkthroughCapsuleOverlay` (`feet_position`, `yaw`, skala tinggi `height` & lebar proporsional `radius`) saat `View Renderer` aktif. Beri warna clay netral saat `grounded`, kuning lembut saat melayang, dan merah lembut saat `blocked_by_wall`; pertahankan *wireframe* kapsul tipis opsional bila dibutuhkan untuk debug tabrakan. |
| **HC3. Toggle Tampilan Helper di View Renderer Bar** | `tessel-app` (`ui/view_renderer_bar.rs`, `app.rs`) | Sediakan opsi ringkas pada *View Renderer Bar* (default: **Human Clay**, opsional **Wireframe Capsule** untuk debug kolisi) agar desainer bisa memvalidasi skala ruang dengan siluet manusia solid maupun batas kapsul fisik. |
| **HC4. Unit Test, GPU Smoke & Quality Gate** | `tessel-render`, `tessel-app` | Tambah unit test proporsi bounding box (`min.y == 0.0`, `max.y == height`, orientasi `yaw`) serta uji render *headless* `gpu_smoke` untuk memastikan `structural_clay.wgsl` menggambar Human Clay tanpa error. Verifikasi `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace`. |
