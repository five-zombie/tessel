# Tessel External Tester Kit (Baseline v5.9)

Welcome to the **Tessel External Tester Kit** for independent black-box verification on clean machines (**Linux**, **Windows**, **macOS**).

## 1. Package Contents

- **[`PLAYBOOK.md`](./PLAYBOOK.md)** — Structured black-box test matrix (GUI, 4 authoring modes, crash recovery, MCP `stdio`/HTTP, `tessel batch`, `.glb` cross-engine interop, security boundaries) + **Scope Guard** (Known Limitations / Out of Scope).
- **[`REPORT_TEMPLATE.md`](./REPORT_TEMPLATE.md)** — Standard bug/finding report template (`Severity: P0|P1|P2|P3`, `Class: BUG|PERF|VULN|DEBT|CEILING|PROCESS`) and OS-specific `tracing-appender` log collection guide.
- **`samples/`** — Golden test assets:
  - `golden_pixel_4k.tessel` — `4096×4096` Pixel Art project (`schema_version = 2`, compact RLE).
  - `golden_rig_humanoid.tesselrig.json` — Standalone Character Rig export (`.tesselrig.json`).
  - Additional showcase samples in `../examples/`:
    - `../examples/pixel-ronin-fox/ronin_fox_256.tessel`
    - `../examples/voxel-ramen-tortoise/kame_yatai_voxel.tessel`
    - `../examples/lowpoly-sky-shrine/sky_shrine_lowpoly.tessel`
    - `../examples/lowpoly-ronin-iaijutsu/ronin_iaijutsu.tessel`

## 2. Clean-Machine Distribution Artifacts

Prebuilt release packages are produced by `.github/workflows/cd.yml` for each OS:

| OS | Artifacts | GPU Backend (`wgpu`) | Fallback |
| --- | --- | --- | --- |
| **Linux (`x86_64`)** | `.deb`, `.rpm`, `.tar.gz` | Vulkan | OpenGL / Software (`lavapipe`) |
| **Windows (`x86_64`)** | `.exe`, `.zip` | DirectX 12 | Vulkan / WARP |
| **macOS (Universal)** | `.dmg` (`Tessel.app`), `.tar.gz` | Metal | — |

### Building Locally from Source (Optional)
```bash
cargo build --release -p tessel-app
./target/release/tessel --help || ./target/release/tessel mcp --help
```

## 3. Quick Start for Testers

1. Read the **Scope Guard** section in [`PLAYBOOK.md`](./PLAYBOOK.md) before testing so *by-design* limitations are not filed as bugs.
2. Execute the checklists in [`PLAYBOOK.md`](./PLAYBOOK.md) (GUI Studio + External MCP/CLI + Cross-Engine `.glb`).
3. File any findings using [`REPORT_TEMPLATE.md`](./REPORT_TEMPLATE.md) and attach your `tessel.log` / `crash-latest.log`.
