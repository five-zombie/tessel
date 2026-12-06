# v4.7 Plan — Extended Texture Interop (TGA/TIFF/EXR) & MCP Dispatch Latency Observability

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Menutup dua gap operasional terakhir dari [`texturing-interop-strategy.md`](./texturing-interop-strategy.md):
1. **Interop Format Tekstur**: `mesh_load_texture` dan `mesh_load_normal_map` sebelumnya hanya mendukung PNG/JPEG, sementara alat eksternal (TextureCraft, Blender, Substance) sering mengekspor **TGA, TIFF, dan EXR**.
2. **Observability Dispatch MCP**: Dispatch live HTTP MCP berjalan di thread utama GUI — sebelum mempertimbangkan fitur berat seperti GPU baking, latensi dispatch perlu terukur (`avg_latency_ms`, `max_latency_ms`, `last_latency_ms`, `slow_requests_total`) dan terekspos di `GET /health` serta log peringatan saat melewati ambang `100ms`.

## 2. Rencana Implementasi

### A. TGA / TIFF / EXR Texture Decoding (`Cargo.toml`, `tessel-io`, `tessel-ai`)
- Aktifkan fitur `"tga"`, `"tiff"`, `"exr"` pada dependensi workspace `image` (`Cargo.toml`).
- `import_mesh_texture_from_path` secara otomatis men-decode format TGA/TIFF/EXR (termasuk HDR/16-bit → RGBA8 + auto-clamp 1024px).
- Perbarui deskripsi `mesh_load_texture` & `mesh_load_normal_map` di `crates/tessel-ai/src/tools.rs`.

### B. MCP Dispatch Latency Telemetry (`crates/tessel-ai/src/mcp/http.rs`, `mcp/mod.rs`)
- Perluas `McpHttpMetrics` dengan `requests_completed`, `total_latency_us`, `max_latency_us`, `last_latency_us`, dan `slow_requests_total` (`>= 100ms`).
- Ukur latensi penuh setiap `POST /mcp` dari enqueue hingga balasan main thread, catat `tracing::warn!` bila lambat (`>= 100ms`), dan ekspos ringkasan latensi di `GET /health`.
- Pada `dispatch_mcp_message_with_preview`, catat `tracing::info!` saat `tools/call` melewati `100ms`.

## 3. Verifikasi
- Unit test `tessel-io`: round-trip `import_mesh_texture_from_path` untuk TGA, TIFF, dan EXR.
- Unit test `tessel-ai`: `GET /health` melaporkan `requests_completed` dan metrik latensi setelah `POST /mcp`.
- Quality Gate penuh: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
