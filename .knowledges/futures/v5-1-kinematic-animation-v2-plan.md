# v5.1 Plan — Kinematic Animation v2 (Cubic Bezier, Multi-Bone IK & Stepped FPS)

**Status:** `COMPLETED` (2026-11-25) — Implemented `KeyframeInterpolation::CubicBezier` + glTF `CUBICSPLINE`, multi-bone CCD `solve_chain_ik` (`character_solve_chain_ik`), and `AnimationClip::stepped_fps` + `bake_stepped` (`character_set_clip_stepped_fps`).

## 1. Latar Belakang & Batasan yang Diselesaikan
Menutup batasan kinematik animasi pada [`docs/known-limitations.md`](../docs/known-limitations.md) (Bagian 2 #2 & 4 #7):
- Interpolasi keyframe baru mendukung 5 preset (`Linear`, `Step`, `EaseIn`, `EaseOut`, `EaseInOut`), belum ada kurva *cubic Bezier* kustom (`CUBICSPLINE` glTF 2.0).
- IK baru mendukung rantai 2-tulang analitik (`solve_two_bone_ik`), belum rantai multi-tulang (ekor, tentakel, tulang punggung).
- Belum ada *stepped playback FPS* (*on twos / on threes*, mis. 8/12 FPS pose dengan kamera 60 FPS mulus) dan helper bake *stepped keyframe* + *smear frame*.

## 2. Proses & Rencana Implementasi
1. **Cubic Bezier Keyframe Tangents (`tessel-core/src/character/`, `tessel-io/src/gltf.rs`)**:
   - Tambah varian `KeyframeInterpolation::CubicBezier { in_tangent, out_tangent }` pada `Keyframe` (`#[serde(default)]` backward-compatible).
   - Ekspor 1:1 ke glTF 2.0 `CUBICSPLINE` sampler.
2. **Multi-Bone Chain IK — FABRIK/CCD (`tessel-core/src/character/ik.rs`)**:
   - Tambah solver `solve_chain_ik(bones, target, max_iterations, tolerance)` untuk rantai ≥ 3 tulang + MCP tool `character_solve_chain_ik`.
3. **Stepped Playback FPS & Bake (`tessel-core`, `tessel-app`, `tessel-ai`)**:
   - Tambah `stepped_fps: Option<f32>` pada `AnimationClip` (kuantisasi waktu sampel pose sementara kamera tetap 60 FPS mulus) + opsi bake *stepped keyframe* (`STEP` glTF) untuk gaya anime/NPR/*sumi-e*.

## 3. Kriteria Selesai
- Round-trip `.tessel` dan ekspor `.glb` (`CUBICSPLINE` & `STEP`) tervalidasi oleh parser `gltf`.
- Multi-bone IK konvergen deterministik pada rantai 4+ tulang.
- Quality Gate penuh lulus.
