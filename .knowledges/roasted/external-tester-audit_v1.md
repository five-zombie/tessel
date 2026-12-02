# Audit: External Tester Audit (Phases T1–T3) & Post-Change Verification (2026-12-02)

- **Severity (Highest):** `P1` (Fixed) / `P2` (Fixed)
- **Class:** `BUG` / `PROCESS`

## 1. Scope
Inspected:
- **Phase T1**: `tester-kit/` (`README.md`, `PLAYBOOK.md`, `REPORT_TEMPLATE.md`, `scripts/verify_t3.py`, `samples/golden_pixel_4k.tessel`, `samples/golden_rig_humanoid.tesselrig.json`), `.github/workflows/cd.yml`, `crates/tessel-app/src/settings.rs`.
- **Phase T2**: Release binary `./target/release/tessel` startup/RSS, `crates/tessel-app/src/app.rs`, `crates/tessel-app/src/project_files.rs`, `crates/tessel-app/src/ui/top_bar.rs`, `crates/tessel-app/src/ui/inspector.rs`, `crates/tessel-render/tests/gpu_smoke.rs`, and all 4 `examples/` `.tessel` projects + `golden_pixel_4k.tessel`.
- **Phase T3**: Live `tessel mcp` (`stdio`), `tessel batch` headless CLI, security/boundary probes, and Godot 4.7.2 headless `.glb` import.
- **Audit Skills Applied**: `resilience-and-error-handling`, `api-contracts-and-integrations`, `application-security-and-isolation`, `architecture-and-config-hygiene`.

Out of scope:
- **Blender & Three.js live GUI rendering** (`blender` binary not installed on host; marked `UNKNOWN` for external tester verification).
- **Windows DX12/WARP & macOS Metal clean-machine runs** (host is Linux `x86_64` Wayland/Vulkan; marked `UNKNOWN` for OS-specific clean-machine testers).
- **Phase T4 (`neon`)** cross-crate contract remediation (reserved per `external-tester-audit-plan.md`).

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `cargo fmt --check` & `cargo clippy --workspace --all-targets -- -D warnings` pass | Exit code `0`, 0 warnings | `VERIFIED_IN_SCOPE` | Re-run after final edits |
| `tessel-core` has zero GUI/async/HTTP deps | `cargo tree -p tessel-core --depth 1` -> `glam`, `serde`, `thiserror` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |
| Release binary idle RSS < 150 MB on Wayland | `./target/release/tessel` RSS = `117296 KB` (`114.5 MB`) | `VERIFIED_IN_SCOPE` | `ps -o rss=` on live process |
| `gpu_smoke` passes on Vulkan hardware adapter | `Intel(R) Iris(R) Xe Graphics (TGL GT2) (Vulkan, IntegratedGpu)` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-render --test gpu_smoke` |
| Parallel `cargo test --workspace` crashed with `SIGSEGV` in `gpu_smoke` | Signal 11 (`SIGSEGV`) after 3/9 tests when parallelized; 9/9 passed under `--test-threads=1` | `CONTRADICTED_IN_SCOPE` (Fixed) | Fixed via `GPU_TEST_LOCK` in `gpu_smoke.rs` |
| Golden 4K Pixel `.tessel` (`schema_version = 2`) & `.tesselrig.json` load cleanly | `golden_pixel_4k.tessel` (`2.1 KB`, `4096x4096`, `14096` painted pixels) & `golden_rig_humanoid.tesselrig.json` (`42 KB`, 19 bones, 2 clips) | `VERIFIED_IN_SCOPE` | `tessel batch --open ...` |
| All 4 `examples/` `.tessel` projects load cleanly | `ronin_fox_256.tessel`, `kame_yatai_voxel.tessel`, `sky_shrine_lowpoly.tessel`, `ronin_iaijutsu.tessel` -> `ok: true` | `VERIFIED_IN_SCOPE` | `tessel batch --open ...` |
| Software fallback + non-blocking banner + resizable sidebar | `app.rs:1521-1542`, `top_bar.rs:211`, `inspector.rs:204` | `VERIFIED_IN_SCOPE` | Code inspection + unit tests |
| MCP `stdio` contract & security/boundary probes | `initialize`, `tools/list` (`193`), `resources/list` (`4`), `prompts/list` (`6`), `EXPORT_PATH_DENIED`, `OUT_OF_BOUNDS`, `BATCH_LIMIT_EXCEEDED`, `scene_batch` `.glb`, `tessel batch` | `VERIFIED_IN_SCOPE` | `python3 tester-kit/scripts/verify_t3.py ./target/release/tessel` |
| Cross-engine `.glb` import in Godot 4 | `Godot Engine v4.7.2.stable` -> `Godot GLTF import OK: root=ronin_iaijutsu children=2 animations=3` | `VERIFIED_IN_SCOPE` | `godot --headless --script res://probe.gd` |
| Plan/doc tool & resource count parity | `external-tester-audit-plan.md` listed `174` tools / `3` resources vs actual `193` tools / `4` resources | `PARTIAL` (Fixed) | Updated `tester-kit/PLAYBOOK.md` |

## 3. Findings & Fixes Applied

- **High (`P1` / `BUG`) — `gpu_smoke` Parallel Vulkan `SIGSEGV`**:
  - `CONTRADICTED_IN_SCOPE`: Running `cargo test --workspace` without `--test-threads=1` caused `gpu_smoke` to spawn 9 concurrent `wgpu::Instance`/`Device` sessions on the Vulkan driver, triggering `SIGSEGV` (exit code `101`).
  - **Fix**: Added `static GPU_TEST_LOCK: Mutex<()>` in `crates/tessel-render/tests/gpu_smoke.rs` inside `request_test_device()` so all 9 GPU smoke tests run deterministically under default `cargo test --workspace`.
- **Partial (`P2` / `PROCESS`) — MCP Tool/Resource Count Drift in Tester Docs**:
  - `PARTIAL`: `external-tester-audit-plan.md` referenced `174` tools and `3` resources, whereas `tessel mcp` currently exposes `193` tools and `4` resources (`tessel://recipes/scene_batch` was added).
  - **Fix**: Updated `tester-kit/PLAYBOOK.md` to match the verified runtime counts (`193` tools, `4` resources, `6` prompts).

## 4. Assumptions and Remaining Risks

- **Windows / macOS / Blender / Three.js Live Verification (`UNKNOWN`)**: Host environment is Linux `x86_64` without `blender` installed. External testers on Windows/macOS and with Blender/Three.js must execute the corresponding checklists in `tester-kit/PLAYBOOK.md`.
- **Interactive `kill -9` GUI Session (`UNKNOWN`)**: Automated `AUTOSAVE_DEBOUNCE` & `load_recovery_snapshot` unit tests pass (`tessel-app`), and live GUI process launched cleanly (`114.5 MB` RSS), but manual `kill -9` after interactive canvas edits should be exercised by external testers per `PLAYBOOK.md` §2.5.
