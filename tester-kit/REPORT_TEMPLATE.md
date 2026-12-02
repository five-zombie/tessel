# Tessel External Tester Report Template

Please file **one report per distinct issue** (or group minor `P3` UX notes together) using the structure below.

---

## Finding Header

- **Title:** `<short imperative summary>`
- **Severity:** `P0` (Crash / Data Loss / Security Bypass) | `P1` (Broken Core Flow / Spec Violation) | `P2` (Minor Functional / Visual Glitch) | `P3` (Polish / Ergonomic Suggestion)
- **Class:** `BUG` | `PERF` | `VULN` | `DEBT` | `CEILING` | `PROCESS`
- **Area:** `Startup/GPU` | `Pixel 4K` | `Voxel` | `Low-Poly` | `Character Rig/Anim` | `Crash Recovery` | `MCP stdio/HTTP` | `Headless CLI` | `glTF/.glb Interop`

## Environment

- **Tessel Version / Commit:** `<e.g., v5.9 / git rev>`
- **OS & Architecture:** `<e.g., Ubuntu 24.04 x86_64 / Windows 11 / macOS 15 arm64>`
- **Display & Scaling:** `<e.g., Wayland 200% HiDPI / X11 100% / Dual Monitor>`
- **GPU & Driver / Backend:** `<e.g., Vulkan RTX 3060 / llvmpipe / DX12 / Metal>`

## Steps to Reproduce

1. `<step 1>`
2. `<step 2>`
3. `<step 3>`

## Expected vs. Actual Behavior

- **Expected:** `<what should happen per PLAYBOOK.md>`
- **Actual:** `<what actually happened, including exact error code/message>`

## Evidence & Attachments

- Screenshot / screen recording (if GUI/render issue)
- Exported `.tessel` / `.glb` / `.tesselrig.json` artifact (if I/O or interop issue)
- Exact MCP JSON-RPC request & response (if MCP issue)
- Application logs (see Log Collection below)

---

## Log Collection Guide (`tracing-appender` & Panic Reports)

Tessel writes daily rolling logs (`tessel.log.*`, max 5 files) and crash reports (`crash-latest.log`, `crash-<timestamp>.log`) via `tracing-appender`:

| OS | Log Directory |
| --- | --- |
| **Linux** | `~/.cache/tessel/logs/` (fallback: `/tmp/tessel/cache/logs/`) |
| **Windows** | `%LOCALAPPDATA%\fivezombie\tessel\cache\logs\` |
| **macOS** | `~/Library/Caches/org.fivezombie.tessel/logs/` |

### Increasing Verbosity for Reproduction
Run Tessel with `TESSEL_LOG=debug` (or `TESSEL_LOG=trace`) before reproducing:
```bash
TESSEL_LOG=debug ./tessel
```

### Linux GPU Diagnostics (Optional)
```bash
vulkaninfo --summary 2>/dev/null || glxinfo -B 2>/dev/null
```

> **Security Note:** Tessel redacts sensitive keys/tokens from crash logs, but please review your log snippet before sharing publicly if you tested custom `settings.json` or bearer tokens.
