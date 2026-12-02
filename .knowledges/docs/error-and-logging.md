# Error Taxonomy, Panic Hook & Local Logging

Dokumen ini mengunci strategi error handling berbasis `thiserror` (zero `unwrap()`/`expect()` di production path sesuai `GEMINI.md`) serta logging lokal yang aman untuk rilis lintas platform.

---

## 1. Hirarki Error per Crate (`thiserror`)

Setiap crate hanya memiliki 1 enum error utama (SRP) dan tidak membocorkan detail internal mentah ke pengguna akhir:

| Crate | Enum Error | Contoh Varian | Mapping ke UI / MCP |
| --- | --- | --- | --- |
| `tessel-core` | `CoreError` | `NodeNotFound(NodeId)`, `OutOfBounds`, `InvalidPaletteIndex(u8)`, `ModeMismatch`, `EmptyHistory` | Pesan ringkas di status/toast UI + kode error MCP terstruktur |
| `tessel-io` | `IoError` | `UnsupportedSchemaVersion(u32)`, `CorruptArchive`, `ExportPathDenied`, `GltfBuildFailed`, `Fs(std::io::Error)` | Error banner di Export/Open dialog + hint perbaikan |
| `tessel-render` | `RenderError` | `NoGpuAdapter`, `SurfaceLost`, `ShaderCompile(String)` | Fallback ke software adapter atau dialog error native `rfd` |
| `tessel-ai` | `AiError` | `MissingApiKey`, `ProviderHttp { status, message }`, `ToolLoopLimitReached`, `Cancelled`, `InvalidMcpPayload` | Error state jelas di panel Direct AI + tombol Retry / Settings |

---

## 2. Logging Lokal (`tracing` + `tracing-appender`)
- **Lokasi Log**: `<app_cache>/logs/tessel.log` (rotasi harian, simpan maks 5 file agar tidak memenuhi disk).
- **Level Default**: `info` untuk production (`TESSEL_LOG=debug` untuk troubleshooting).
- **Aturan Privasi & Keamanan**:
  - Dilarang keras mencatat API key Direct AI, Bearer token MCP, atau isi penuh prompt rahasia ke file log.
  - Header `Authorization` dan `x-api-key` wajib di-redact sebelum logging.

---

## 3. Panic Hook & Crash Diagnostics
- Pada startup `tessel-app`, pasang `std::panic::set_hook` yang:
  1. Menulis backtrace + versi aplikasi + info OS/GPU adapter ke `<app_cache>/logs/crash-<timestamp>.log`.
  2. Menampilkan dialog error native (`rfd::MessageDialog`) dengan lokasi file log crash agar pengguna mudah melapor.
  3. Tidak menimpa file project `.tessel` pengguna (sesi terakhir tetap aman di folder `recovery/`).
