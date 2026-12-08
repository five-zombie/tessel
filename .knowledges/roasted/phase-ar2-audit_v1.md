# Audit: Fase AR2 — Legacy Converter Security Hardening & Batch/Interop QA (au-003, au-018)

- **Audit Date**: `2026-12-08`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-closure-and-enhancements-plan.md` (`AR2`)
- **Severity**: `P3` (seluruh temuan P1 keamanan/integritas `au-003` dari AR1 telah ditutup & terverifikasi; hanya catatan operasional minor bahwa probe Blender & Three.js di `verify_glb_interop.py` otomatis `SKIPPED` jika binary/package belum terpasang di host)
- **Class**: `VULN` | `BUG` | `PROCESS`

---

## 1. Scope

- **Inspected & Hardened Files**:
  - `crates/tessel-io/src/project.rs` (`validate_legacy_zip_entries`, bounded `MAX_MANIFEST_JSON_BYTES + 1` -> `IoError::PayloadTooLarge`)
  - `crates/tessel-io/src/bundle/codec.rs` (`read_legacy_zip_archive_bytes` single-read bounded TOCTOU-free reader)
  - `crates/tessel-io/src/bundle/converter.rs` (`path_is_occupied` via `symlink_metadata`, bounded `allocate_backup_path` skipping dangling `.bak` symlinks, `is_valid_png_thumbnail` PNG magic + IHDR dimension validation `1..=4096`, topological bottom-up `node_hierarchy_depth` group flattening & full-chain `compute_node_world_transform` cross-bucket detachment, staging-first atomic `replace_in_place` & save-first `auto_split_in_place`)
  - `crates/tessel-io/src/bundle/tests.rs` (3 new adversarial tests: `ar2_converter_rejects_zip_traversal_oversized_manifest_and_bad_thumbnail`, `ar2_converter_skips_dangling_bak_symlink_and_rejects_dangling_output_symlink`, `ar2_converter_mixed_scene_topological_flattening_and_world_transform_preservation`)
  - `crates/tessel-ai/src/batch.rs` & `crates/tessel-ai/src/lib.rs` (`BatchSaveFormat::{Auto, Asset, Studio}`, `parse_batch_save_format`, `BatchConfig.save_format`, `prepare_scene_for_studio_save` migrating `group-scene` -> `group-scenes/main`, unit test `run_batch_explicit_format_asset_and_studio_without_extension_hint`)
  - `crates/tessel-app/src/main.rs` (`tessel batch --format <asset|studio>` / `--format=<asset|studio>` CLI flag, help text, unit tests)
  - `tester-kit/scripts/verify_glb_interop.py` (strict glTF 2.0 binary/JSON/accessor/material/skin/animation/PNG validator + live headless Godot 4 / Blender / Three.js probes)
  - `tester-kit/scripts/verify_t3.py` (expanded to 13/13 checks including `--format asset|studio` and `verify_glb_interop.py` across 4 `.glb` exports)
  - `.github/workflows/cd.yml` (clean-machine smoke & headless `.glb` interop QA on Linux, Windows, and macOS Universal release jobs)
  - `tester-kit/PLAYBOOK.md`

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Dangling `.bak` symlink & dangling output symlink protection | `crates/tessel-io/src/bundle/converter.rs` (`allocate_backup_path` & `path_is_occupied` via `symlink_metadata`) | `VERIFIED_IN_SCOPE` | `ar2_converter_skips_dangling_bak_symlink_and_rejects_dangling_output_symlink` + `cargo test -p tessel-io` |
| Single-read TOCTOU elimination & ZIP path traversal / oversized `manifest.json` / invalid PNG thumbnail rejection | `crates/tessel-io/src/bundle/codec.rs` (`read_legacy_zip_archive_bytes`), `project.rs` (`validate_legacy_zip_entries`), `converter.rs` (`is_valid_png_thumbnail`) | `VERIFIED_IN_SCOPE` | `ar2_converter_rejects_zip_traversal_oversized_manifest_and_bad_thumbnail` + `cargo test -p tessel-io` |
| Topological bottom-up mixed-scene flattening & full ancestor-chain world transform preservation | `crates/tessel-io/src/bundle/converter.rs` (`node_hierarchy_depth`, `compute_node_world_transform`, cross-bucket detachment) | `VERIFIED_IN_SCOPE` | `ar2_converter_mixed_scene_topological_flattening_and_world_transform_preservation` + `cargo test -p tessel-io` |
| Atomic staging-first `replace_in_place` and save-first `auto_split_in_place` | `crates/tessel-io/src/bundle/converter.rs` (atomic staging rename & save-first removal order) | `VERIFIED_IN_SCOPE` | Unit tests & integration verification in `verify_t3.py` |
| Explicit `tessel batch --format asset|studio` without extension hints (including `group-scene` -> `group-scenes/main` migration) | `crates/tessel-ai/src/batch.rs`, `lib.rs`, `crates/tessel-app/src/main.rs` | `VERIFIED_IN_SCOPE` | `run_batch_explicit_format_asset_and_studio_without_extension_hint` + `verify_t3.py` check 13 |
| Headless `.glb` interop (strict glTF 2.0 spec + live Godot 4.7.2 headless `GLTFDocument` PASS on all 4 `.glb` exports) & CD release clean-machine smoke jobs (Linux/Windows/macOS) | `tester-kit/scripts/verify_glb_interop.py`, `.github/workflows/cd.yml`, `tester-kit/scripts/verify_t3.py` | `VERIFIED_IN_SCOPE` | `verify_t3.py` execution (13/13 PASS) & workflow syntax check |
| Zero `unwrap()`/`expect()` in production code & `tessel-core` headless invariant | Static scan & workspace test suite (`661/661` passed) + `cargo tree -p tessel-core --depth 1` | `VERIFIED_IN_SCOPE` | `cargo test --workspace -- --test-threads=1` & `cargo tree` |

---

## 3. Findings

- **AR1 Finding Closure (`au-003`)**: All four P1/P2 vulnerabilities and integrity issues identified in AR1 §3.1 regarding legacy `.tessel` converter v1/v2 have been fully resolved and tested:
  1. **Dangling `.bak` / output symlinks**: Fixed via `symlink_metadata` checks and robust fallback loops in `allocate_backup_path` and `path_is_occupied`. (`FIXED`)
  2. **ZIP Payload & Manifest Validation**: Single-read `read_legacy_zip_archive_bytes`, path traversal checks, `MAX_MANIFEST_JSON_BYTES + 1` check yielding `IoError::PayloadTooLarge`, and PNG magic/IHDR dimension validation (`1..=4096`). (`FIXED`)
  3. **Topological Mixed-Scene Flattening**: Bottom-up `node_hierarchy_depth` sorting and full ancestor-chain world transform preservation across bucket detachments. (`FIXED`)
  4. **Atomic Write Ordering**: Staging-first `replace_in_place` and save-first `auto_split_in_place` ensuring source file is never removed before successful modular bundle write. (`FIXED`)
- **Operational Note (`P3` / `PROCESS`)**: During execution of `tester-kit/scripts/verify_glb_interop.py`, strict glTF 2.0 structural specification checks passed on all four `.glb` files. Live headless **Godot 4.7.2** successfully imported and validated all four `.glb` exports (`PASS`), while live Blender and Three.js probes gracefully reported `SKIPPED` because `blender` and the `three` npm package are not installed locally on this host environment. This is expected behavior and does not block production release or interop compliance.

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit 0)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit 0, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**661/661** passed — `tessel-core`: 225, `tessel-io`: 79, `tessel-ai`: 131, `tessel-render`: 81, `tessel-app`: 145)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- `python3 tester-kit/scripts/verify_t3.py target/debug/tessel`: **PASS** (13/13 checks, including `verify_glb_interop.py` Godot 4.7.2 headless `PASS` on `t3_interop_test.glb`, `cli_box.glb`, `cli_studio.glb`, `cli_fmt_threejs.glb`)
- `knl-view sources sync`: **PASS** (`75048 files, 4164 symbols, 10757 edges`)

---

## 5. Assumptions and Remaining Risks

- Host environments lacking Blender or Three.js CLI/Node modules will skip those specific live third-party validator probes in `verify_glb_interop.py`, falling back to strict Python-based glTF 2.0 binary chunk, JSON chunk, accessor, bufferView, material, skin, animation, and PNG texture checks alongside live Godot headless import validation.
