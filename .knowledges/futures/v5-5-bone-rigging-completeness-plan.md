# v5.5 Plan — Bone & Rigging Completeness (Transform, Constraint, Viewport UX, Deformasi)

**Status:** `DONE` (2026-11-27) — Diimplementasikan melalui [`post-v5-4-hardening-and-stabilization-plan.md`](../roadmap/post-v5-4-hardening-and-stabilization-plan.md) Phase `I3` (`character/bone.rs`, `character/rig.rs`, `command/bus/`, `character_set_bone_scale`, `character_set_bone_properties`). Pelengkap [`v5-4`](./v5-4-advanced-deformation-secondary-motion-plan.md) (v5.4 = deformasi sekunder; v5.5 = kelengkapan rig inti + UX viewport).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: high
risk: low
required_model: neon
```

## 1. Latar Belakang & Batasan yang Ditutup

Rig kinematik sudah mature (`v5.1`: `CubicBezier`, 2-bone + CCD multi-bone IK, `stepped_fps`; `v2.9`/`v3.x`: morph, visibility, parent-switch; `v4.9`: grounding v2), namun audit kode 2026-11-25 menemukan celah inti (lihat [`known-limitations.md`](../docs/known-limitations.md) Bagian 5, baris Character Rigging):

- **Data tulang** (`crates/tessel-core/src/character/bone.rs`): `Bone { id, name, parent, rest_local, pose_local }` — `rest_local` vs `pose_local` sudah terpisah di data, tetapi belum ada mode UX Rest/Bind vs Pose yang tegas, belum ada flag `connected`, limit rotasi, maupun inherit toggle.
- **Command Bus** (`crates/tessel-core/src/command/bus.rs`): ada `AddBone`, `SetBoneRestPosition/Rotation`, `SetBoneRotation`, `SetBoneTranslation`, `SolveTwoBoneIk { pole }` — tetapi **tidak ada `SetBoneScale`**, padahal `Transform` (`scene/nano.rs`) dan `Keyframe` (`character/nano.rs`) sudah mendukung `scale`.
- **Solver IK** (`character/ik.rs`): `solve_two_bone_ik(..., pole: Vec3)` dan `solve_for_rig(..., pole: Option<Vec3>)` sudah menerima pole vector, tetapi pole belum disimpan per-chain di `CharacterRig` (`character/rig.rs`).
- **Viewport** (`crates/tessel-render/src/overlay_pass.rs`, `crates/tessel-app/src/ui/viewport.rs`): tulang digambar satu warna (`bone_color`) tanpa X-Ray, indikator sumbu lokal RGB, color-coding L/R/Center, kapsul envelope, maupun heatmap weight — padahal `AutoSkinSolver` (`character/skin.rs`) sudah punya segmen tulang dan tag sisi `bone_sides` (+1/-1/0).
- **Mirror** baru ada untuk pixel/voxel/mesh (`tessel-ai/src/tools.rs`, `mesh_mirror`); **X-Mirror untuk pose/weight rig belum ada**.

Prinsip arsitektur tetap: semua mutasi lewat `Command` (undoable, deterministik), `tessel-core` tetap headless, ekspor glTF 2.0 1:1.

## 2. Proses & Rencana Implementasi

1. **Transformasi & Batasan — `tessel-core/src/character/` + `command/bus.rs`**:
   - **Translation**: `SetBoneTranslation` sudah ada; ekspos penuh untuk Root/Pelvis + prop-lepas via MCP/GUI (batas ±256 konsisten voxel/mesh).
   - **Scale (squash & stretch)**: tambah `Command::SetBoneScale { bone_id, scale }` + keyframe `scale` (mendukung stylized + `stepped_fps` 12 FPS); clamp `1e-6` anti-nol seperti `AutoSkinSolver::from_rig`.
   - **Rotation Limits**: tambah `min/max angle` per `Bone` (default tak terbatas, backward-compatible `#[serde(default)]`); clamp di solver dan `SetBoneRotation`.
   - **Pole Vector**: simpan `pole: Option<Vec3>` per rantai di `CharacterRig` (bukan sekadar parameter sekali pakai); default world +Z seperti `solve_for_rig`.
   - **Inherit Rotation/Scale**: tambah flag per `Bone` (`inherit_rotation`, `inherit_scale`, default `true`); hormati di `world_pose_matrices` agar kepala bisa tegak saat bahu miring.
2. **Visualisasi & UX — `tessel-render/src/overlay_pass.rs` + `tessel-app/src/ui/viewport.rs`**:
   - **X-Ray Mode**: toggle depth-test untuk garis tulang agar terseleksi menembus mesh.
   - **Local Axes Indicator (RGB)**: panah mini X/Y/Z pada joint terpilih (pitch/yaw/roll tanpa tebak-tebakan; konsisten konvensi glTF right-handed Y-up).
   - **Color Coding (L/R/Center)**: manfaatkan `bone_sides` — tengah kuning, kiri biru, kanan merah.
   - **Bone Envelope/Capsule**: gambar kapsul radius auto-skinning dari segmen `AutoSkinSolver`.
3. **Struktur & Deformasi — `character/` + viewport**:
   - **Rest (Bind) Pose vs Pose Mode**: tegaskan mode UX — edit `rest_local` (T-Pose/A-Pose, tempat mesh diikat) vs edit `pose_local` (animasi); ganti bind = rebind `inverse_bind_matrices`.
   - **Connected vs Offset (Floating)**: tambah flag `connected` per `Bone`; connected = pangkal menempel ujung parent (siku–bahu), offset = melayang (socket pedang/wajan).
   - **Weight Heatmap**: warnai mesh biru (0%) → merah (100%) per tulang dari `VertexSkinWeights`.
   - **Symmetry/X-Mirror**: cerminkan pose + weight kiri ↔ kanan (gunakan `bone_sides` untuk pasangan); simetris dengan `mesh_mirror` yang sudah ada.

## 3. Kriteria Selesai

- `SetBoneScale`, rotation limits, pole per-chain, dan inherit flags bekerja via Command Bus (undo/redo + MCP parity) dan round-trip `.tessel` + ekspor `.glb` tervalidasi parser `gltf`.
- X-Ray, axes RGB, color L/R/Center, envelope kapsul, dan heatmap tampil konsisten di live viewport, `viewport_screenshot`, dan turntable GIF.
- Mode Rest vs Pose dan Connected vs Offset tidak merusak rig lama (default = perilaku kini).
- Quality Gate penuh lulus (`cargo fmt --check`, `clippy -- -D warnings`, `cargo test --workspace`).
