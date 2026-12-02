# v1.3 Plan — Quick Start, Multimodal Preview & Persistent Config

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 30/30 PASS, `knl-view` synced)

## Checklist
- [x] **1. Quick Start Overlay & Recovery Banner (`tessel-app`)**: Modal Quick Start saat startup (4 kartu aksi: *New Character*, *New Voxel*, *New Pixel*, *Create with AI*), daftar 6 recent `.tessel` projects, dan banner *"Recover Session"* saat `autosave.tessel` terdeteksi.
- [x] **2. Multimodal `tessel://viewport/preview` (`tessel-render` + `tessel-ai`)**: Offscreen PNG capture di `ViewportRenderer` dan exposure resource `tessel://viewport/preview` (base64 PNG) pada MCP `resources/list` & `resources/read`.
- [x] **3. Persistent `settings.json` & Local File Logging (`tessel-app`)**: Direktori config/cache lintas OS via `directories` crate (`settings.json` non-rahasia + recent projects) dan log file di `<cache>/logs/tessel.log`.
- [x] Verifikasi penuh (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `knl-view sources sync`).
