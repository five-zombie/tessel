# v5.4 Plan — Advanced Deformation & Secondary Motion (Bone Grid, Morph, Cage, VAT, Ribbon, Stick Gizmo)

**Status:** `DONE` (2026-11-26) — Diimplementasikan penuh pada `tessel-core`, `tessel-io`, `tessel-render`, `tessel-app`, dan `tessel-ai` (8 MCP tools baru, total 146 tools).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 5
contract_change: true
complexity: high
risk: high
required_model: neon
```

## 1. Latar Belakang & Batasan yang Ditutup

Menutup batasan pada [`docs/known-limitations.md`](../docs/known-limitations.md) Bagian 3 #1–#2 (Fisika Dinamis, Particle & Trail VFX *out of scope by design*):

- Animasi kinematik sudah mature (`v5.1`: `CubicBezier`/`CUBICSPLINE`, 2-bone + CCD multi-bone IK, `stepped_fps`; `v2.9`/`v3.x`: morph spasial, visibility, parent-switch). Yang belum ada: **deformasi sekunder deterministik** (cloth/jiggle tanpa solver fisika runtime) dan **authoring morph/blend penuh** di GUI + MCP.
- VFX trail prosedural saat ini hanya pola manual (mesh rigid + `visibility_keyframe` STEP + `parent_switch_keyframe`). Belum ada **ribbon/trail prosedural** yang di-bake ke keyframe/track.
- Manipulator viewport (gizmo) belum punya varian **stick piramida/oktahedral** dengan mode orientasi eksplisit (roll/pitch/yaw/twist).

Prinsip arsitektur tetap: semua di bawah harus **deterministik, Command-Bus based (undoable), headless-core compatible, dan ekspor 1:1 ke glTF 2.0** (tanpa solver fisika runtime di `tessel-core`).

## 2. Proses & Rencana Implementasi

1. **Bone Grid — Multi-Chain Cloth Rig (`tessel-core/src/character/`)**:
   - Grid tulang `MxN` (mis. jubah, rok, layar) sebagai rantai IK/kinematik multi-chain: tiap kolom adalah chain CCD (`solve_chain_ik` v5.1) dengan root pin + ujung bebas.
   - Pose cloth dianimasikan kinematik (angin/gravitasi di-bake jadi keyframe, bukan simulasi runtime) + `bone_mask` per sel grid.
   - Ekspor sebagai skinning tulang biasa glTF 2.0 (tanpa ekstensi fisika).
2. **Morph Targets / Blend Shapes penuh (`tessel-core`, `tessel-io/src/gltf.rs`)**:
   - Authoring delta posisi/normal per target + bobot animatable (`MorphTrack`, melengkapi `MorphTarget` parsial v5.1/v2.9).
   - GUI weight-paint/slider + MCP tools (`mesh_morph_*`); ekspor glTF 2.0 `targets[]` + `weights` 1:1.
3. **Proxy Cage Physics (kinematik, bukan solver rigid-body)**:
   - Cage low-res (box/lattice) membungkus mesh; deformasi mesh = interpolasi cage (Cauchy/MVC sederhana) yang di-keyframe-kan.
   - Collision hanya sebagai *clamp kinematik* (floor/surface grounding v4.9 diperluas), bukan respons dinamik.
4. **Vertex Animation Texture — VAT (`tessel-render`, `tessel-io`)**:
   - Bake deformasi per-frame (cloth/morph/cage/ribbon) ke tekstur posisi/normal; shader sampling VAT untuk preview viewport + ekspor glTF (tekstur baked + metadata frame, renderer-specific di luar glTF inti).
   - Cocok untuk crowd/vegetasi/kain berulang tanpa menambah tulang.
5. **Procedural Ribbon / Trail (`tessel-core`, `tessel-render`)**:
   - Pita mengikuti jejak tulang/node (ekor, pedang, sihir): riwayat posisi → strip mesh prosedural dengan lebar/fade per segmen.
   - Di-bake ke mesh keyframe/visibility track agar ekspor `.glb` tetap statis-kompatibel (tanpa sistem partikel runtime).
6. **Stick Gizmo Piramida/Oktahedral (`tessel-app` viewport)**:
   - Varian handle stick berbentuk **piramida/oktahedral** (selain bola/panah standar) untuk penanda orientasi yang tegas di viewport padat.
   - Mode operasi per sumbu:
     - a. **Roll** — putar sekitar sumbu memanjang stick.
     - b. **Pitch** — angguk (rotasi lateral).
     - c. **Yaw** — geleng (rotasi vertikal).
     - d. **Twist** — puntir terdistribusi sepanjang segmen (berbeda dari roll kaku: roll = rotasi rigid ujung, twist = gradien puntir antar-segmen, untuk ekor/tentakel/kain).
     - e. **dll** — gabungan (roll+twist), snap 5°/15°/45°, mirror L/R, dan lock sumbu.
   - Semua drag gizmo masuk Command Bus (`scene_batch`-compatible) + paritas MCP.

## 3. Kriteria Selesai

- Bone grid `MxN` ter-pose kinematik, ter-bake ke keyframe, dan round-trip `.tessel` + ekspor `.glb` tervalidasi parser `gltf`.
- Morph/blend-shape authoring (GUI + MCP) ekspor `targets[]`/`weights` 1:1.
- Cage, VAT, dan ribbon bekerja sebagai bake kinematik deterministik (tidak ada solver runtime di `tessel-core`); preview viewport = hasil ekspor.
- Stick gizmo piramida/oktahedral mendukung roll/pitch/yaw/twist (+snap/mirror/lock) via Command Bus dengan undo/redo.
- Quality Gate penuh lulus (`cargo fmt --check`, `clippy -- -D warnings`, `cargo test --workspace`).
