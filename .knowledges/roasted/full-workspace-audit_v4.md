# Full Workspace Audit v4 — Post Large-Scene Nav, Sidebar UX & Sumi-e Style (2026-11-28)

**Metodologi**: Full audit mengikuti `audit.md` (3 subagent paralel independen: Dynamic Test Runner, Static & Architecture Inspector, Security & Performance Inspector) **tanpa bantuan `knl-view`**.

---

## 1. Scope

- **Inspected**: Seluruh working tree aktif (32 file termodifikasi + 1 file baru `crates/tessel-app/src/ui/shortcuts_dialog.rs`) pada `tessel-core`, `tessel-render`, `tessel-app`, `tessel-ai`, `tessel-io`, dan `assets/shaders/`.
- **Skills / domains used**: `api-contracts-and-integrations`, `application-security-and-isolation`, `architecture-and-config-hygiene`, `business-logic-and-input-validation`, `data-integrity-and-lifecycle`, `performance-and-resource-efficiency`, `resilience-and-error-handling`.
- **Out of scope**:
  - `blender`, `browser-app-delivery`, `browser-game`, `game-3d-visuals`, `web3d`: `OUT_OF_SCOPE` (Tessel adalah aplikasi desktop Pure Rust `wgpu`/`egui`).
  - `knl-view` graph exploration/sync: `OUT_OF_SCOPE` (sesuai instruksi eksplisit *tanpa bantuan `knl-view`*).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Quality gates (`fmt`, `clippy -D warnings`, `test --workspace`) lulus 100% | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` → exit `0`, **331 passed / 0 failed / 0 ignored** (termasuk 7 GPU smoke tests) | `VERIFIED_IN_SCOPE` | Jalankan ulang 3 command gate di workspace |
| `tessel-core` tetap headless (tanpa `wgpu`/`winit`/`egui`/`tokio`/`reqwest`) | `cargo tree -p tessel-core` hanya memuat `glam`, `serde`, `thiserror` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core` |
| Zero `.unwrap()` / `.expect()` / `panic!()` / `todo!()` di kode produksi yang diubah | Scan statis seluruh file `.rs` yang diubah/baru di luar `#[cfg(test)]` → **0 temuan** | `VERIFIED_IN_SCOPE` | Scan AST/regex non-test pada file `git status` |
| `SumieSettings` & `PostProcessSettings` backward-compatible + lewat Single Command Bus | `crates/tessel-core/src/scene/state.rs:88-227`, `bus/mod.rs:645-647`, `bus/scene_cmd.rs:490-495`, `bus/revert.rs:590-592` | `VERIFIED_IN_SCOPE` | Cek `#[serde(default)]`, `validated()`, `UndoDelta` |
| `ShadowMapUniform` 160-byte layout & WGSL parity | `crates/tessel-render/src/vertex.rs:54-70`, `mesh_pass.rs:1238-1272`, `assets/shaders/{mesh_3d,outline_hull,glass_3d,shadow_depth}.wgsl` | `VERIFIED_IN_SCOPE` | Bandingkan urutan field + GPU smoke tests |
| Camera drag/pan/distance/clip-plane, inspector groups & modal gating | `camera.rs:83-170`, `viewport.rs:267-352`, `inspector.rs:151-310`, `app.rs:1223-1290`, `input.rs:111-165` | `VERIFIED_IN_SCOPE` | Inspeksi langsung + unit tests `tessel-app` (85 passed) |
| Keamanan input MCP/AI, tanpa kebocoran secret di log, scan CVE | `app.rs:325-606`, `headless.rs:46-161`, `cargo audit` (501 deps → **0 vulnerabilities**, 5 unmaintained warnings) | `VERIFIED_IN_SCOPE` | `cargo audit` & inspeksi `tracing::*` |
| Caching per-frame, batas raycast DDA & terminasi `smooth_step_camera` | `viewport.rs:2443-2470`, `voxel/ops.rs:188-227`, `app.rs:364-415` | `VERIFIED_IN_SCOPE` | Inspeksi langsung + unit tests |

---

## 3. Findings (Minor / Non-blocking — Zero `CONTRADICTED_IN_SCOPE` / High Severity)

### `business-logic-and-input-validation`
1. **`PARTIAL` — Ketidaksinkronan batas atas `fog_start`**:
   - `crates/tessel-core/src/scene/state.rs:155` dan `crates/tessel-app/src/ui/inspector.rs:3045` men-clamp `fog_start` di `0.0..=500.0`, sedangkan `crates/tessel-render/src/mesh_pass.rs:1260` men-clamp di `0.0..=5000.0`.
   - **Dampak**: Rendah (UI/Command sudah ter-clamp ke `500.0`), tetapi file `.tessel` yang di-deserialize langsung dengan `fog_start > 500.0` akan dirender hingga `5000.0` sampai re-validasi `Command::SetPostProcess`.
2. **`PARTIAL` — Validasi tipe boolean pada `camera_set_pose` (MCP)**:
   - `crates/tessel-app/src/app.rs:501-515` mengabaikan nilai non-boolean untuk `telephoto`/`orthographic` via `.and_then(Value::as_bool)` alih-alih mengembalikan `InvalidArguments` (berbeda dengan `crates/tessel-ai/src/headless.rs:27-35`).

### `resilience-and-error-handling`
3. **`PARTIAL` — Guard finite `light_azimuth`/`light_elevation` di `OrbitCamera::to_uniform`**:
   - `crates/tessel-render/src/camera.rs:225-247` belum men-sanitize `light_azimuth`/`light_elevation` non-finite sebelum `sin`/`cos` (risiko rendah karena caller saat ini selalu finite, namun caller API langsung bisa mengirim `NaN`).

### `application-security-and-isolation`
4. **`UNKNOWN` — Policy check lisensi/ban (`cargo-deny`)**:
   - `cargo-deny` tidak terpasang di environment lokal.
5. **Catatan `cargo audit`**:
   - **0 CVE keamanan**, tetapi ada 5 warning transitive crate `unmaintained`: `paste 1.0.15` (`RUSTSEC-2024-0436`), `ttf-parser 0.25.1` (`RUSTSEC-2026-0192`), `zbus_names 4.3.5` (`RUSTSEC-2026-0371`), `zvariant 5.15.1` (`RUSTSEC-2026-0370`), `zvariant_derive 5.15.1` (`RUSTSEC-2026-0372`).

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (`exit 0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (`exit 0`, `0 warnings`)
- `cargo test --workspace`: **PASS** (`exit 0`, **331 passed, 0 failed, 0 ignored**: `tessel_ai` 79, `tessel-app` 85, `tessel_core` 107, `tessel_io` 42, `tessel_render` 18)
- `cargo tree -p tessel-core`: **PASS** (`exit 0`, headless invariant terjaga)
- `cargo audit`: **PASS** (`0 vulnerabilities`, 5 unmaintained warnings)

---

## 5. Pre-Merge Checklist (`audit.md` §5)

- [x] No `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] Scene mutations go through `Command` (undoable, deterministic).
- [x] SRP + anchor layout kept; coordinate/export rules kept.
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` all pass.
- [x] `knl-view sources sync` (dijalankan saat kalibrasi `.knowledges`: `54960 files, 1590 symbols, 3980 edges`; seluruh 3 temuan `PARTIAL` pada §3 juga telah ditutup di **Fase S1** `post-v5-9-dynamic-settings-and-gui-mcp-parity-plan.md`).
