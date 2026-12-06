# v5.6 Plan — Constraints, Kualitas Ekspor & Manajemen Rig

**Status:** `DONE` (2026-11-27) — Diimplementasikan melalui [`post-v5-4-hardening-and-stabilization-plan.md`](../roadmap/post-v5-4-hardening-and-stabilization-plan.md) Phase `I3` (`character/constraints.rs`, `BoneConstraint`, `BoneGroup`, `RigSocket`, `MIXAMO_TO_TESSEL_MAP`, `prune_and_normalize_weights`, `character_set_constraint`, `character_set_socket`). Melengkapi [`v5-4`](./v5-4-advanced-deformation-secondary-motion-plan.md) dan [`v5-5`](./v5-5-bone-rigging-completeness-plan.md).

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

Rig kinematik mature (`v5.1`, `v3.x`, `v4.x`), tetapi audit kode 2026-11-25 menemukan tiga celah (lihat [`known-limitations.md`](../docs/known-limitations.md) Bagian 5, baris Character Rigging; retargeting eksplisit tercatat sebagai sisa):

- **Tanpa constraint runtime**: IK hanya solver one-shot (`SolveTwoBoneIk`, `solve_chain_ik` di `character/ik.rs`); "aim" baru ada di komentar. Tidak ada IK/FK blend, look-at, maupun copy-driver.
- **Tanpa metadata ekspor**: `Bone` (`character/bone.rs`) tanpa flag `deform`; ekspor `tessel-io/src/gltf.rs` menulis semua joint. Skinning viewport = LBS (`deform_point_normal`, `character/skin.rs`); sendi terpelintir (pergelangan/bahu) menyusut.
- **Tanpa manajemen rig**: tanpa grup/layer tulang, tanpa socket bernama (mekanisme ikut-tulang + offset sudah ada via `ParentSwitchKey`, `character/anim.rs` v4.0), tanpa tabel mapping Mixamo ↔ TESSEL 19-bone (`humanoid_template`, `character/rig.rs`).

Prinsip arsitektur tetap: constraint dievaluasi deterministik di sampling (bukan solver fisika), semua mutasi lewat `Command`, `tessel-core` headless, ekspor glTF 2.0 1:1.

## 2. Proses & Rencana Implementasi

1. **Constraints & Otomatisasi — sub-sistem baru `character/constraints.rs` + `command/bus.rs`**:
   - **IK/FK Switch (Blend)**: bobot `0.0` (FK penuh, ayun bebas) → `1.0` (IK penuh, kaki menapak/pegangan) sebagai track/layer baru di atas `ClipLayer` (v3.6); keyframe-able per rentang waktu.
   - **Look-At / Aim Constraint**: tulang (kepala/mata, turret) mengarah ke titik target dunia; parameter up-vector + batas sudut (reuse rotation limits v5.5).
   - **Copy Transform / Driver**: salin TRS tulang sumber × persen (mis. pauldron ikut 30% rotasi lengan agar tak menembus badan).
   - **Root Motion Bone**: pisah `Root` (di lantai 0,0,0 — merekam jarak maju/belok: dash, tebasan) vs `Pelvis/Hips` (gerak badan); opsi ekspor gerak root sebagai translasi node agar engine root-motion langsung pakai.
2. **Kualitas Deformasi & Ekspor — `character/bone.rs`, `skin.rs`, `tessel-io/src/gltf.rs`, `tessel-render`**:
   - **Flag Deform vs Control/Helper**: `deform: bool` per `Bone` (default `true`); helper/target IK (`false`) otomatis dibuang dari `joints`/`skins` saat ekspor `.glb`.
   - **Max 4 Influences + Auto-Normalize**: data sudah 4-slot (`VertexSkinWeights`, `JOINTS_0`/`WEIGHTS_0`); tambah tool prune (>4 → 4 terbesar) + normalize (Σw = 1.0) eksplisit dan garansi saat ekspor agar mesh tak meledak di engine lain.
   - **Dual Quaternion Skinning (viewport)**: opsi DQS di `tessel-render` untuk sendi terpelintir anti-kempes; ekspor glTF tetap LBS (standar) — paritas via bake pose.
3. **Manajemen Rig — `character/rig.rs`, viewport, MCP**:
   - **Bone Groups/Layers**: kelompok bernama (jubah, jari, badan) dengan hide/show + lock; terintegrasi overlay viewport & inspector.
   - **Sockets / Attachment Slots**: titik tempel bernama per tulang (`Hand_R_Socket`, `Back_Weapon_Socket`) dengan offset TRS; ganti senjata/topi tanpa bikin ulang rig; ekspor sebagai node `extras` ramah-engine.
   - **Humanoid Mapping / Retargeting**: tabel nama standar Mixamo ↔ TESSEL 19-bone + skala proporsi (tinggi badan beda); satu klip run/idle dipakai ulang lintas karakter.

## 3. Kriteria Selesai

- IK/FK blend, look-at, dan copy-driver bekerja via Command Bus (undo/redo + MCP parity) dan deterministik di headless bake.
- Ekspor `.glb` tanpa tulang helper, influences ≤ 4 ternormalisasi, tervalidasi parser `gltf` + load bersih di Godot/Unity/Unreal.
- Bone groups, sockets, dan retargeting Mixamo ↔ TESSEL round-trip `.tessel` tanpa merusak rig lama.
- Quality Gate penuh lulus (`cargo fmt --check`, `clippy -- -D warnings`, `cargo test --workspace`).
