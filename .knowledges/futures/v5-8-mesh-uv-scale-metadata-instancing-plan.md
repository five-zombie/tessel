# v5.8 Plan — Mesh, UV, Skala, Metadata & Instancing

**Status:** `DONE` (2026-11-27) — Diimplementasikan melalui [`post-v5-4-hardening-and-stabilization-plan.md`](../roadmap/post-v5-4-hardening-and-stabilization-plan.md) Phase `I3` (`mesh/pipeline.rs`, `cleanup_mesh`, `CollisionHull`, ORM packing, `mesh_cleanup`, `scene_set_node_metadata`). Melengkapi [`v5-4`](./v5-4-advanced-deformation-secondary-motion-plan.md)–[`v5-7`](./v5-7-foot-secondary-productivity-physics-meta-plan.md).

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

Audit kode 2026-11-25 (lihat [`known-limitations.md`](../docs/known-limitations.md) Bagian 5, baris Low-Poly & Character Rigging):

- **Topologi**: `mesh_weld_vertices`/`mesh_flip_normals` (v1.9), `validate_mesh_topology` (v5.2), `mesh_decimate`/`DecimateMesh` sudah ada — tetapi tanpa edge-loop khusus sendi, tanpa snap modular, dan dengan jebakan nyata: bevel/subdivide/decimate **menghapus** skin weight + morph.
- **UV/tekstur**: `box_atlas_uv`, gutter dilation (v5.2), laporan texel-density (`mesh/npr.rs`) sudah ada; tetapi tanpa auto-normalizer (opsional v5.3), tanpa bake atlas (hanya `mesh_join` per-face material), dan tanpa packing ORM — `gltf.rs` menulis `occlusionTexture` + metallic/roughness sebagai tekstur terpisah.
- **Skala/pivot**: konvensi Y-up glTF + humanoid ~1.82 m ada; penegakan, validasi impor, dan aturan origin (kaki/gagang/engsel) belum baku.
- **Metadata/instancing**: nol pemakaian `extras` di `gltf.rs`, tanpa collider, tanpa instancing (`DuplicateNode` = salinan penuh), template hanya sebagian (`onboarding-and-templates.md`, `quick_start.rs`).

## 2. Proses & Rencana Implementasi

1. **Topologi & Kebersihan — `mesh/ops.rs`, `command/bus.rs`**:
   - **Edge Loops area tekukan**: generator loop segmen rapi di sekitar sendi (siku/lutut) agar lipatan akurat + ekspor mulus.
   - **Mesh Cleanup**: orkestrasi satu perintah (weld, flip, non-manifold, degenerate) di atas tool v1.9/v5.2 yang sudah ada.
   - **Decimate/LOD + skin-aware**: urutan bake benar — LOD dihitung sebelum skinning/morph, atau weight di-transfer ulang; larang LOD bisu yang menghancurkan rig.
   - **Modular Snapping**: grid/vertex snap di viewport agar dinding/tangga/tile presisi tanpa celah.
2. **UV & Tekstur — `mesh/texture.rs`, `bake.rs`, `tessel-io/src/gltf.rs`**:
   - **Auto-UV & Texel Density**: normalizer otomatis seragam lintas objek (pedang tak lebih tajam dari baju) + laporkan stretching.
   - **Texture Atlas & Material Merging**: bake multi-material/objek kecil ke satu lembar → 1 draw call per karakter/prop.
   - **Channel Packing (ORM)**: gabung Occlusion+Roughness+Metallic ke satu RGB standar glTF; hemat VRAM.
3. **Skala, Pivot & Metadata — `scene/`, `gltf.rs`**:
   - **Real-World Scale & Axis**: tegakkan 1 unit = 1 meter, Y-up, hadap −Z glTF + validasi saat impor (tolak/peringatkan aset raksasa/terbalik).
   - **Disiplin Pivot/Origin**: baku — karakter di tengah telapak kaki (0,0,0), senjata di gagang, pintu di engsel; tool reset/cek pivot.
   - **Collision Hulls**: collider kotak/kapsul/convex hull ikut diekspor bersama mesh.
   - **glTF extras**: slot ringan (`surface: wood` untuk SFX langkah, titik spawn partikel/peluru) agar engine tinggal baca.
4. **Instancing & Pustaka — `SceneState`, `tessel-render`, MCP**:
   - **Instancing**: 1 mesh + N transform (30 pohon/batu) di memori, viewport, dan ekspor (`EXT_mesh_gpu_instancing`).
   - **Preset/Template Library**: base mesh, mannequin, palet, shader preset yang terpanggil via GUI + MCP agar AI/user tak mulai dari kanvas kosong.

## 3. Kriteria Selesai

- Cleanup + LOD skin-aware round-trip `.tessel` + `.glb` tervalidasi tanpa weight/morph hilang diam-diam (peringatan eksplisit bila terjadi).
- Atlas 1-draw-call + ORM + `extras` + collider + instancing lolos parser `gltf` dan load bersih di Godot/Unity/Unreal.
- Validasi skala/axis/pivot menahan aset rusak saat impor; snapping presisi hingga toleransi grid.
- Quality Gate penuh lulus (`cargo fmt --check`, `clippy -- -D warnings`, `cargo test --workspace`).
