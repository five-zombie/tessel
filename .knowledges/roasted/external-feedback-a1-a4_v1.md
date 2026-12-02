# Audit: External Feedback Phases A1 & A4 (2026-12-02)

- **Severity (Highest):** `None` (All A1 & A4 requirements `VERIFIED_IN_SCOPE`; 0 critical/high/partial/low defects found)
- **Class:** `PERF` / `PROCESS`

## 1. Scope
Inspected:
- **Phase A1 (Idle Loop & Threading)**: `crates/tessel-app/src/app.rs` (`about_to_wait`, `compute_next_idle_wakeup`, `GpuState::new`), `crates/tessel-app/src/ui/mod.rs` (`BackgroundJob::poll`), `crates/tessel-ai/src/mcp/http.rs` (`recv_timeout`), and live `./target/release/tessel` process thread/CPU telemetry.
- **Phase A4 (MCP GUI Redraw Debounce)**: `crates/tessel-app/src/mcp_debounce.rs` (`McpRedrawDebouncer`), `crates/tessel-app/src/app.rs` (`poll_live_mcp`, `ensure_main_vp_rendered`), `crates/tessel-app/src/ui/mcp_dialog.rs` (`debounce_redraw` toggle).
- **Audit Skills Applied**: `performance-and-resource-efficiency`, `evidence-led-concurrency-and-delivery`, `architecture-and-config-hygiene`.

Out of scope:
- **Phases A2, A3, B1–B3, C1–C3, D1–D3** (require `neon` per `post-v5-9-external-feedback-plan.md`).

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| `winit` uses `ControlFlow::Wait` / `WaitUntil` (no `Poll`) | `crates/tessel-app/src/app.rs:3475, 3490-3491` | `VERIFIED_IN_SCOPE` | Code inspection + `compute_next_idle_wakeup` tests |
| Editor viewport uses `PresentMode::Fifo` | `crates/tessel-app/src/app.rs:1576` | `VERIFIED_IN_SCOPE` | Code inspection |
| Zero `try_recv()` busy-loops | `app.rs:908` (100ms `WaitUntil` when Live MCP active, 0 Hz when off); `http.rs:989` (`recv_timeout`); `ui/mod.rs:56` (UI-frame-only) | `VERIFIED_IN_SCOPE` | Code inspection + live CPU probe |
| Steady-state idle CPU is ~0% | `./target/release/tessel` over 4s: `0.00%` CPU (`ticks delta=0, hz=100`) | `VERIFIED_IN_SCOPE` | `/proc/<pid>/stat` delta measurement |
| MCP redraw debouncer (`600ms` debounce, `1500ms` max-wait) | `crates/tessel-app/src/mcp_debounce.rs:3-4, 49-93` | `VERIFIED_IN_SCOPE` | 3 unit tests in `mcp_debounce.rs` |
| Immediate flush on `viewport_screenshot` & `tessel://viewport/preview` | `crates/tessel-app/src/app.rs:922, 1109, 1654` | `VERIFIED_IN_SCOPE` | Code inspection |
| GUI toggle for MCP redraw debounce | `crates/tessel-app/src/ui/mcp_dialog.rs:320-326`, `app.rs:2052-2057` | `VERIFIED_IN_SCOPE` | Code inspection |

## 3. Findings
- No `CONTRADICTED_IN_SCOPE`, `PARTIAL`, or `NOT_FOUND_IN_SCOPE` defects found in Phases A1 or A4.

## 4. Validation Performed
- `cargo fmt --check`: PASS (exit code `0`)
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS (exit code `0`, 0 warnings)
- `cargo test --workspace`: PASS (`396 passed, 0 failed, 0 ignored`)
- `cargo tree -p tessel-core --depth 1`: PASS (`glam`, `serde`, `thiserror`)
- Live steady-state idle CPU measurement on `./target/release/tessel`: `0.00%` over 4s.

## 5. Assumptions and Remaining Risks
- `intel_gpu_top` was not run (requires root/CAP_PERFMON); GPU/CPU idle behavior was verified via `PresentMode::Fifo`, `ControlFlow::Wait`, and `/proc/<pid>/stat` CPU ticks (`0`).
