# Audit: Phases X5b–X5c & X6a–X6d — Minor Fixes & Internal Deduplication (2026-12-02)

- **Severity (Initial Highest):** `P1` (`3` findings discovered via `audit.md` skill-routed audit)
- **Severity (Post-Remediation):** `None` (All `3` findings fixed, regression-tested, and re-verified `CLOSED` — `0 P0, 0 P1, 0 P2, 0 P3` open)
- **Class:** `SECURITY` / `CORRECTNESS` / `ARCH_HYGIENE`

---

## 1. Scope

- **Completed Sub-Plans Audited & Closed**:
  - **`X5b-io` (`tessel-io`)**: Fixed empty GLB `buffers[0].byteLength: 0` (`crates/tessel-io/src/gltf/writer.rs`, regression test in `crates/tessel-io/src/gltf/tests.rs`).
  - **`X5b-ai` (`tessel-ai`)**: Added `meta.is_file()` validation on `voxel_import` (`crates/tessel-ai/src/translator/voxel.rs`).
  - **`X5c` (`tessel-app`)**: Replaced hardcoded `default_export_dir()` in `crates/tessel-app/src/ui/inspector_s4.rs` with active export directory + `write_sandbox_bytes_atomic`; handled busy file-dialog slots in `crates/tessel-app/src/app.rs` (emitting user-visible `last_error` + `ui_dirty_post_ui = true`); added `O_NOFOLLOW` / symlink & regular-file guards on `mcp_token` read/write in `crates/tessel-app/src/settings.rs`.
  - **`X6a` (`tessel-core`)**: Extracted `LowPolyMesh` builder & shared Chaikin/parallel-transport helpers (`crates/tessel-core/src/mesh/ops/primitives.rs`), `RemoveNode`/`RemovePrefabSubtree` cleanup helper (`crates/tessel-core/src/command/bus/revert.rs`), parent/transform validation & used-palette traversal (`crates/tessel-core/src/command/bus/scene_cmd.rs`, `crates/tessel-core/src/scene/state.rs`).
  - **`X6b` (`tessel-render`)**: Unified `srgb_rgb_to_wgpu_clear_color` / `srgb_to_linear_f32`, `StudioVertex3D` `vertex_layout` / `shadow_vertex_layout`, custom vs palette vertex assembly, and `finite_or` helper across `crates/tessel-render/src/{background_pass.rs, mesh_pass.rs, post_process_pass.rs, shadow_pass.rs, vertex.rs, viewport.rs}`.
  - **`X6c` (`tessel-ai`)**: Reused `tessel_core::is_node_effectively_visible` in `translator/scene.rs`, consolidated JSON parsing helpers (`read_opt_bool`, `parse_opt_vec3`, `parse_opt_f32`) in `translator/helpers.rs`, and unified single-or-`Command::Transaction` dispatch across `translator/{mesh.rs, project.rs, scene.rs}`.
  - **`X6d` (`tessel-io`, `tessel-app`)**: Extracted shared `write_file_bytes_atomic` helper in `crates/tessel-io/src/lib.rs` (reused by `project.rs` and `prefab.rs`) and replaced duplicate local atomic write logic in `crates/tessel-app/src/app.rs` with `tessel_io::write_file_bytes_atomic`.
- **Out of scope**:
  - **Phases `X4` (Character timeline Command Bus) and `X5a` (`tessel-core` minor bug fixes)** — remain `PENDING` in [`roadmap/post-v5-9-audit-v5-remediation-plan.md`](../roadmap/post-v5-9-audit-v5-remediation-plan.md).

---

## 2. Findings & Remediation Closure (`3` Findings — ALL CLOSED)

The `audit.md` audit of `X5b-io`, `X5b-ai`, `X5c`, and `X6a–X6d` surfaced **3 findings** across `settings.rs` and `app.rs`. All 3 were fixed, verified, and **`CLOSED`** (`0` open).

| ID | Severity | Component / File | Finding & Remediation Summary | Status |
|---|---|---|---|---|
| `F-01` | `P1/High` | `crates/tessel-app/src/settings.rs` (`unix_o_nofollow`) | `O_NOFOLLOW` varies by Linux/Android architecture (`0o100_000` on `aarch64`/`powerpc`/`powerpc64` vs `0o400_000` on x86_64, `0x0100` on macOS/BSD). Replaced single constant with architecture-aware `unix_o_nofollow()` so `O_NOFOLLOW` is enforced accurately on `aarch64` and `powerpc*` without passing wrong flag bits. | `CLOSED` |
| `F-02` | `P1/High` | `crates/tessel-app/src/settings.rs` (`read_mcp_token_file`, `save_mcp_token`) | Added post-open `file.metadata().is_file()` (`fstat`) checks on both read and write descriptors, and replaced `OpenOptions::truncate(true)` on `save_mcp_token` with `O_NOFOLLOW` open -> `fstat` regular-file check -> `chmod 0o600` -> explicit `file.set_len(0)` pre-truncate check to prevent TOCTOU/non-regular file truncation. | `CLOSED` |
| `F-03` | `P2/Medium` | `crates/tessel-app/src/app.rs` (`import_vox`) | Aligned GUI `import_vox` with `X5b-ai`'s `voxel_import` by adding `!meta.is_file()` regular-file check before reading `.vox` bytes. | `CLOSED` |

---

## 3. Validation Performed

All workspace quality gates passed after final remediation edits with zero errors and zero warnings:

1. `cargo fmt --check` -> **PASS** (exit `0`)
2. `cargo clippy --workspace --all-targets -- -D warnings` -> **PASS** (exit `0`, `0` warnings)
3. `cargo test --workspace` -> **PASS** (**442 passed, 0 failed, 0 ignored**):
   - `tessel-core`: `130 passed`
   - `tessel-render`: `31 passed`
   - `tessel-io`: `57 passed`
   - `tessel-ai`: `109 passed`
   - `tessel-app`: `115 passed`
4. `cargo tree -p tessel-core` -> **PASS** (headless invariant preserved: no `wgpu`, `winit`, `egui`, `tokio`, or `reqwest`)

---

## 4. Tessel Pre-Merge Checklist

- [x] Zero `unwrap()`/`expect()` outside `#[cfg(test)]`; errors use `thiserror`.
- [x] `tessel-core` imports no `wgpu`/`winit`/`egui`/`tokio`/`reqwest`.
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`442/442`), and `cargo tree -p tessel-core` all pass; findings closed (`0` open).
