# v5.7 Plan — Foot Mechanics, Secondary Motion, Produktivitas & Metadata Fisika

**Status:** `DONE` (2026-11-27) — Diimplementasikan melalui [`post-v5-4-hardening-and-stabilization-plan.md`](../roadmap/post-v5-4-hardening-and-stabilization-plan.md) Phase `I3` (`BoneColliderMeta`, `AnimationEventKey`, `character_apply_foot_roll`, `character_bake_spring_bones`, `character_pose_preset`, `character_add_event`). Melengkapi [`v5-4`](./v5-4-advanced-deformation-secondary-motion-plan.md)–[`v5-6`](./v5-6-constraints-export-rig-management-plan.md).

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

Audit kode 2026-11-25 (lihat [`known-limitations.md`](../docs/known-limitations.md) Bagian 3 #2 & Bagian 5):

- **Kaki minimalis**: template 19-bone (`character/rig.rs::humanoid_template`) hanya punya rantai Thigh→Calf→Foot — tanpa sendi tumit/telapak/ujung jari, sehingga jinjit/menapak/bertumpu-tumit tak bisa satu kontrol.
- **Tanpa secondary motion terarang**: tak ada properti pegas maupun driver korektif; yang ada hanya `MorphWeightTrack` manual (`character/anim.rs`) dan bake kinematik v5.4.
- **Tanpa produktivitas klip**: snapshot pose-ke-keyframe ada (v2.9) tetapi tanpa pustaka pose bernama, tanpa flip L↔R, dan tanpa track marker event (track kini: morph, visibility, parent-switch, node TRS).
- **Tanpa metadata fisik**: tak ada collider, joint-limit fisik, flag LOD, maupun tabel mapping di `Bone`/`Rig`; ragdoll/spring-runtime eksplisit *out-of-scope* — TESSEL hanya mengarang metadata, simulasi tetap di engine.

Prinsip arsitektur tetap: semua gerak sekunder di-bake menjadi keyframe deterministik (falsafah v5.4), semua mutasi lewat `Command`, ekspor glTF 2.0 1:1 (+`extras` ramah-engine).

## 2. Proses & Rencana Implementasi

1. **Mekanik & Deformasi Lanjutan — `character/rig.rs`, `ik.rs`, `bone.rs`**:
   - **Reverse Foot / Foot Roll Rig**: tambah sendi tumit–telapak–ujung + satu kontrol roll (jinjit → menapak → tumit) yang memutar segmen berurutan tanpa sliding; hormati grounding v4.9 (kaki menapak tetap menempel permukaan).
   - **Spring / Jiggle Bones**: properti `stiffness` & `damping` per `Bone` (rambut, syal, anting, kantong); goyangan dihitung prosedural lalu **di-bake ke keyframe** (bukan solver runtime di `tessel-core`).
   - **Corrective Blend Shapes (PSD)**: driver sudut-send→bobot morph (`MorphWeightTrack`) yang otomatis mengembang saat tekukan ekstrem (bahu/lutut penyok); pasangan alami constraint/driver v5.6.
2. **Produktivitas Animasi — `character/anim.rs`, `tessel-io/src/gltf.rs`, MCP**:
   - **Pose Library & Paste Flipped Pose**: pose bernama tersimpan (mengepal, pegang pedang, kuda-kuda) + terapkan + cerminkan L↔R memakai `bone_sides` (v5.5); siklus jalan/lari selesai dalam setengah waktu.
   - **Animation Events / Notifies**: track marker baru (`EventTrack`: kontak kaki→SFX langkah, puncak tebasan→hitbox) yang ikut diekspor sebagai glTF `extras` per klip.
3. **Integrasi Fisika & Optimasi — `Bone`/`Rig` metadata + ekspor**:
   - **Ragdoll / Physics Capsule Mapping**: bentuk collider (kapsul/kotak) + batas sendi fisik per tulang ditulis sebagai metadata; transisi ragdoll saat kena pukul/mati berjalan penuh di engine.
   - **Bone LOD (Skeleton Culling)**: flag detail per tulang (jari, wajah, jubah) agar perhitungan dimatikan saat karakter jauh dari kamera; didukung viewport + ekspor.

## 3. Kriteria Selesai

- Foot-roll satu kontrol tanpa sliding di atas grounding v4.9; spring/jiggle dan PSD ter-bake deterministik dan round-trip `.tessel` + `.glb` tervalidasi.
- Pose library + flip dan event/notifies bekerja via Command Bus (undo/redo + MCP parity); event terbaca engine dari `extras`.
- Metadata ragdoll + LOD diekspor dan diverifikasi load di Godot/Unity/Unreal tanpa solver runtime di `tessel-core`.
- Quality Gate penuh lulus (`cargo fmt --check`, `clippy -- -D warnings`, `cargo test --workspace`).
