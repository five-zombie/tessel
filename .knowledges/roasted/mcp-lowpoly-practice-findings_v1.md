# Audit Praktik Pembuatan Low-Poly via MCP — 7 Temuan Kelemahan (2026-11-26)

Severity: P1
Class: BUG

Tanggal: 2026-11-26. Sumber: laporan praktik langsung pembuatan aset low-poly karakter (`fivezombie.png`, animasi `Loncat` / `Dance`, logo angka 5) melalui permukaan MCP Tessel (`138` tools). Seluruh 7 klaim telah diverifikasi ulang terhadap kode sumber workspace sesuai [audit.md](/home/natadana/rahman-project/tessel/audit.md) (§0–§4).

---

## 1. Scope

- **Inspected**:
  - `crates/tessel-core/src/mesh/ops.rs` (`create_extruded_polygon`)
  - `crates/tessel-ai/src/tools.rs` (`mesh_create_loft`, `character_apply_biped_rig`, `character_list_bones`, daftar 138 tools)
  - `crates/tessel-ai/src/translator.rs` (`character_apply_biped_rig`, `character_list_bones`, `scene_inspect`)
  - `crates/tessel-io/src/gltf.rs` (pemetaan interpolasi sampler animasi glTF 2.0)
- **Skills relevan**: `business-logic-and-input-validation`, `api-contracts-and-integrations`, `architecture-and-config-hygiene`.
- **Out of scope**: implementasi perbaikan kode (dokumen ini murni catatan audit/roast).

---

## 2. Evidence Ledger

| # | Temuan Praktik | Bukti Kode (`file:line`) | Status | Dampak & Pemetaan Roadmap |
|---|---|---|---|---|
| 1 | **Bug triangulasi poligon cekung (concave) pada `mesh_create_extruded_polygon`** | `crates/tessel-core/src/mesh/ops.rs:839-842` mendorong tutup depan/belakang sebagai N-gon mentah (`Face::new((0..n).collect(), ...)`); triangulasi saat render/ekspor memakai fan triangulation naif dari vertex 0 sehingga menimbulkan jaring diagonal menutup area cekung (mis. angka `5` 18 titik). | `VERIFIED_IN_SCOPE` | **BUG (P1)** — Bentuk cekung (logo, huruf, emblem) tidak bisa langsung di-extrude; butuh ear-clipping 2D di `create_extruded_polygon`. |
| 2 | **Parameter `include_default_clips: false` pada `character_apply_biped_rig` diabaikan saat `append=false`** | `crates/tessel-ai/src/translator.rs:4881-4926` hanya membaca `include_default_clips` di dalam cabang `append == true` (sesuai deskripsi sempit di `tools.rs:1359`). Saat panggilan awal (`append=false`), `ApplyHumanoidRig`/`ApplyBipedRig` tetap membuat Clip 0 (`Idle`) dan Clip 1 (`Walk`), menggeser clip baru ke `clip_index: 2`. | `VERIFIED_IN_SCOPE` | **BUG (P1)** — Agen harus menghapus `Idle`/`Walk` manual lewat `character_remove_clip`. |
| 3 | **Deformasi pinching auto-skinning sudut ekstrem (`>110°`) & tanpa auto edge-loop sendi** | `AutoSkinSolver` (`crates/tessel-core/src/character/skin.rs`) memakai Linear Blend Skinning (LBS) berbasis jarak tanpa Dual-Quaternion Skinning (DQS), tanpa corrective PSD blendshape, dan tanpa subdivisi edge-loop otomatis di dekat sendi pada primitif panjang. | `VERIFIED_IN_SCOPE` | **CEILING / DEBT (P2)** — Sudah dipetakan ke Phase D: DQS (`v5.6`), Corrective PSD (`v5.7`), dan Edge Loops Sendi (`v5.8`). |
| 4 | **Skema `tools/list` besar (~80 KB, 138 tools) & deskripsi/output kurang eksplisit** | `tools.rs` mengekspor 138 tool sekaligus; `mesh_create_loft` (`tools.rs:598-608`) tidak menyertakan contoh `description` bentuk `[[[x,y,z], ...], ...]` pada `sections`; `character_list_bones` (`translator.rs:6358-6369`) hanya mengembalikan `"rest_position"` lokal tanpa `"world_rest_position"` maupun label ruang koordinat. | `VERIFIED_IN_SCOPE` | **DEBT (P2)** — Memboroskan context window & memicu error trial-and-error pada agen. |
| 5 | **Interpolasi easing (`ease_in_out`/`ease_in`/`ease_out`) pada ekspor `.glb` turun ke `LINEAR`** | `crates/tessel-io/src/gltf.rs:635-652` & `:1086-1096` hanya memetakan `KeyframeInterpolation::CubicBezier { .. }` ke `"CUBICSPLINE"` dan `Step` ke `"STEP"`; varian `EaseIn`, `EaseOut`, dan `EaseInOut` jatuh ke cabang `else { "LINEAR" }`. | `VERIFIED_IN_SCOPE` | **BUG (P1)** — Kurva easing hilang di file `.glb` hasil ekspor (turun menjadi `LINEAR`). |
| 6 | **Direktori sandbox export terkunci & tidak diumumkan sebelum export** | `project_save`, `project_export`, dan `viewport_render_turntable_gif` terkunci pada `allowed_export_dir` internal (`/home/natadana/rahman-project/tessel/exports/`), namun path tersebut tidak diumumkan di respons `initialize` atau `scene_inspect` (baru muncul di `output_path` setelah pemanggilan). | `VERIFIED_IN_SCOPE` | **DEBT (P2)** — Agen tidak mengetahui lokasi output sebelum ekspor selesai. |
| 7 | **Tidak ada tool referensi gambar (image plane 3D / ekstraksi siluet-palet PNG)** | Dari 138 tool di `crates/tessel-ai/src/tools.rs`, belum ada tool untuk memasang reference image plane di viewport 3D atau mengekstrak siluet/palet otomatis dari PNG (`fivezombie.png`). | `VERIFIED_IN_SCOPE` | **CEILING (P3)** — Penerjemahan 2D → 3D 100% bergantung pada estimasi koordinat manual agen. |

---

## 3. Rekomendasi Prioritas Penanganan

1. **Quick-Win Bug Fixes (P1 — segera)**:
   - Implementasikan **2D ear-clipping triangulation** pada tutup depan/belakang `create_extruded_polygon` (`tessel-core/src/mesh/ops.rs`).
   - Hormati `include_default_clips: false` juga pada cabang non-append `character_apply_biped_rig` (`tessel-ai/src/translator.rs` + `tools.rs`).
   - Petakan `EaseIn`, `EaseOut`, dan `EaseInOut` ke tangent kubik `CUBICSPLINE` saat ekspor glTF 2.0 (`tessel-io/src/gltf.rs`).
2. **MCP Ergonomics & Schema Clarity (P2)**:
   - Tambahkan contoh eksplisit pada `mesh_create_loft.sections`, tambahkan `world_rest_position` + label `local_rest_position` pada `character_list_bones`, dan tampilkan `export_dir` pada `scene_inspect` / `initialize`.
   - Evaluasi pengelompokan / lazy schema atau ringkasan kompak untuk menekan payload `tools/list` (~80 KB).
3. **Roadmap Milestone Phase D (`v5.6`–`v5.8`) & Futures**:
   - Pinching sudut ekstrem & edge-loop sendi ditangani melalui DQS (`v5.6`), Corrective PSD (`v5.7`), dan Edge Loops Sendi (`v5.8`).
   - Reference image plane / PNG silhouette-palette helper dicatat sebagai kandidat fitur masa depan.
