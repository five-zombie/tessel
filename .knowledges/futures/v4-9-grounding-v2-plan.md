# v4.9 Plan — Surface-Raycast Grounding v2 (Multi-Surface, Overhangs & Foot Normal Alignment)

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang & Batasan yang Diselesaikan
Menutup seluruh batasan Surface-Raycast Grounding pada [`docs/known-limitations.md`](../docs/known-limitations.md) (Bagian 1 & 2 #3):
- Raycast saat ini selalu dimulai dari `y = 10_000.0` sehingga gagal di bawah *overhang*, jembatan, atau gua.
- `SurfaceTarget::sample_surface_y` membuang `hit.normal`, sehingga telapak kaki tetap horizontal di lereng/batu miring.
- Hanya mendukung 1 `LowPolyMesh` (`surface_node_id`) dan 1 titik ray per kaki (belum multi-objek, `VoxelVolume`, atau multi-ray heel+toe).
- Belum ada *pelvis tilt* untuk beda elevasi ekstrem maupun kontak fleksibel non-humanoid.

## 2. Proses & Rencana Implementasi
1. **Local-Start Raycast & Overhang Support (`tessel-core/src/character/rig.rs`)**:
   - Mulai ray `-Y` dari `foot_world.y + step_up_clearance` (default `1.0m`) dengan fallback pencarian terdekat di bawah karakter agar kolong jembatan/gua/bangunan bertingkat akurat.
2. **Multi-Surface & Voxel Query (`SurfaceQuery`)**:
   - Perluas `SurfaceTarget` menjadi kumpulan target (`Vec<SurfaceSource>`): beberapa `LowPolyMesh` sekaligus (terrain + prop batu + tangga) plus `VoxelVolume` (memakai DDA raycast existing).
3. **Footprint Multi-Ray & Ankle Normal Alignment**:
   - Tembakkan 2–3 ray per kaki (tumit + ujung kaki) untuk mengambil elevasi kontak & rata-rata `hit.normal`.
   - Rotasi lokal `LeftFoot`/`RightFoot` menyesuaikan kemiringan normal permukaan (dibatasi sudut aman ±45°) + *pelvis tilt* opsional pada beda tinggi kaki besar.
4. **Generalisasi Contact Chains & MCP**:
   - Perluas `character_clamp_to_floor` dan `character_clamp_clip_to_floor` dengan `surface_node_ids: Vec<u64>`, `align_foot_normal: bool`, `step_up_clearance: f32`, dan `contact_chains` opsional untuk rig non-humanoid (4 kaki/roda).

## 3. Kriteria Selesai
- Karakter berdiri pas di bawah jembatan (*overhang*) tanpa melompat ke atap jembatan.
- Telapak kaki miring mengikuti normal lereng/batu dan menapak di kombinasi terrain + prop batu + voxel.
- Quality Gate penuh (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`).
