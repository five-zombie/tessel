# v5.9 Plan — Preflight QA, Modifier Stack, Look-Dev & VFX Baking

**Status:** `DONE` (2026-11-27) — Diimplementasikan melalui [`post-v5-4-hardening-and-stabilization-plan.md`](../roadmap/post-v5-4-hardening-and-stabilization-plan.md) Phase `I3` (`mesh/pipeline.rs`, `MeshModifier`, `PreflightReport`, `mesh_add_modifier`, `mesh_preflight`, `scene_set_lookdev`). Melengkapi [`v5-8`](./v5-8-mesh-uv-scale-metadata-instancing-plan.md).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: high
risk: high
required_model: neon
```

## 1. Latar Belakang & Batasan yang Ditutup

Audit kode 2026-11-25 — fondasi tersebar tetapi belum terorkestrasi:

- **Validator ada, gerbang tidak**: `validate_mesh_topology` (v5.2) + `mesh_validate_topology`, laporan texel-density (`mesh/npr.rs`), dan budget bake-ray (`mesh/bake.rs`) sudah ada — tetapi tanpa gerbang pra-ekspor terpadu: budget polycount (peringatan prop kecil > 10.000 tris), flipped normals, zero-area faces, missing UV, tekstur over-resolusi, dan konvensi penamaan node/bone.
- **Semua ops destruktif**: modifier non-destruktif tidak ada; yang non-destruktif baru paint layers (v4.5). Revisi base mesh menghancurkan hasil Mirror/Bevel/Solidify/Decimate.
- **Look-dev seadanya**: `CameraPreset` (Iso/Front/dll) sudah di HUD viewport — tetapi tanpa bookmark kustom dan tanpa HDRI/IBL switching (siang/malam/indoor/sunset) untuk uji respons PBR maupun Sumi-e.
- **VFX setengah jalan**: emissive ada (render + ekspor); tanpa bloom preview. Turntable GIF + sprite-sheet piksel ada; tanpa flipbook baker 3D→2D untuk partikel ringan (lentera, mata, slash).

Penting untuk AI-first: aset lahir dari MCP dalam volume besar, sehingga QA otomatis sebelum ekspor bersifat wajib (`clippy`-nya 3D), bukan opsional.

## 2. Proses & Rencana Implementasi

1. **Preflight Check / Automated QA — `mesh/`, `tessel-io`, MCP**:
   - Satu perintah `mesh_preflight` (GUI + MCP) yang menjalankan semua validator lama + cek baru: budget tris per kategori aset, flipped/zero-area/missing-UV, resolusi tekstur, dan penamaan node/bone — lapor `pass/warn/fail` dan blokir ekspor pada `fail`.
2. **Non-Destructive Modifier Stack — `mesh/` + `command/bus.rs`**:
   - Tumpukan Mirror/Bevel/Solidify/Decimate di atas base mesh; edit base otomatis merambat; tiap modifier toggleable + undoable via Command Bus.
3. **Look-Dev & Lighting — `tessel-render`, `tessel-app/src/ui/viewport.rs`**:
   - **HDRI/IBL Switching**: preset lingkungan (siang, malam, indoor, sunset) untuk uji PBR + Sumi-e; murni preview (ekspor glTF tetap faktor/lampu standar).
   - **Camera Bookmarks**: simpan/panggil sudut tetap (depan, samping, isometrik, close-up) untuk thumbnail & konsistensi antar-aset.
4. **VFX & Baking — `tessel-render`, `tessel-io`, MCP**:
   - **Emissive & Bloom Preview**: pratinjau akurat efek menyala sebelum masuk engine (bloom = viewport-only).
   - **Flipbook / Sprite-Sheet Baker**: render animasi 3D/slash VFX menjadi lembar sprite 2D untuk partikel ringan di engine.

## 3. Kriteria Selesai

- `mesh_preflight` menghentikan ekspor rusak (fail) dan memperingatkan aset boros (warn) via GUI + MCP; nol regresi pada validator lama.
- Modifier stack round-trip `.tessel` dan rebuild deterministik dari base mesh yang diedit.
- Bookmark + HDRI konsisten di live viewport, screenshot, dan turntable GIF.
- Flipbook baker menghasilkan sprite-sheet yang terbaca engine + dokumentasi penggunaannya.
- Quality Gate penuh lulus (`cargo fmt --check`, `clippy -- -D warnings`, `cargo test --workspace`).
