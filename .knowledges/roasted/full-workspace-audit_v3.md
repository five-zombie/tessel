# Audit: Tessel, seluruh workspace (2026-11-26)

Dasar: `audit.md`. Audit read-only; tidak ada kode yang diubah.

## 1. Scope
Diperiksa: `tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`, `tessel-app` (~53 ribu baris Rust).
Skill: architecture, business-logic, data-integrity, resilience, security, api-contracts, observability, performance, concurrency.
Keterbatasan: `gltf.rs` dan `translator.rs` hanya disampel; arsitektur diperiksa lewat grep dan baca kode (bukan `knl-view`). Skill visual/delivery: `OUT_OF_SCOPE`.

## 2. Evidence ledger
| Claim | Status |
|---|---|
| `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace` lulus | VERIFIED_IN_SCOPE |
| Tidak ada `unwrap`/`expect`/`panic!` di produksi | VERIFIED_IN_SCOPE (indexing/overflow: UNKNOWN) |
| `tessel-core` headless (glam, serde, thiserror saja) | VERIFIED_IN_SCOPE |
| Semua mutasi scene lewat Command bus | PARTIAL (A3) |
| `cargo audit` (492 crate): 0 vulnerability, 5 unmaintained transitif (paste, ttf-parser, zbus_names, zvariant, zvariant_derive) | VERIFIED_IN_SCOPE |
| MCP HTTP: loopback only, bearer constant-time, batas header/body/timeout | VERIFIED_IN_SCOPE |
| `.tessel` decode: tanpa ekstraksi zip, `take()` bound, save atomik, output deterministik | VERIFIED_IN_SCOPE |

## 3. Temuan

### Resilience / business logic
- **A1 (Medium, PARTIAL):** parsing argumen AI/MCP jatuh diam-diam ke default saat tipe salah: `tessel-ai/src/translator.rs` (148, 167-188, 252, 426, 901, 1062-1067, dst; `unwrap_or_default()` transform node hilang di 2046, 2274, 2348 dst), `headless.rs:20-99`, `mcp/mod.rs:225-334, 431-441`, `direct/mod.rs:407-422` (balasan cacat jadi `""`).
- **A2 (Medium):** `tessel-app/src/app.rs:561-575` membuang hasil command scene awal (`let _ =`).
- **A3 (Medium, PARTIAL):** penulisan langsung field `SceneState` tanpa bus (tanpa undo): `input.rs:227-233`, `status_bar.rs:179`, `timeline.rs:584`, `ui/viewport.rs:248,251,324,792,878,1242-1251`. Kemungkinan state UI; perlu keputusan. Pemanggil mutator publik `scene/state.rs:153-166` belum ditelusuri.
- **A4 (Low):** error diabaikan di `mcp/http.rs:76-79,119,423-424`, `app.rs:519`, `render/viewport.rs:636`.

### Keamanan
- **S1 (Medium):** token MCP cadangan (`generate_local_token`, `http.rs`) bisa ditebak (nanos XOR pid) di Windows / saat `/dev/urandom` gagal.
- **S2 (Medium):** file token MCP cadangan (`settings.rs` ~250-270) tanpa permission 0o600.
- **S3 (Medium):** `settings.rs:198-203` error keyring jadi key kosong tanpa log; teks error keyring tampil di UI.
- **S4 (Medium, PARTIAL):** import GLB/OBJ hanya dibatasi ukuran file 64 MiB (`mesh_io.rs:354-375`); tanpa batas vertex/face/accessor.
- **S5 (PARTIAL):** `.vox` (`vox.rs:71-160`) risiko panic indexing belum terbukti aman; tanpa batas ukuran total.
- **S6 (Low):** Origin check `starts_with` (lolos `http://localhost.evil.com`); accept loop single-thread (slow client blok 5 dtk); redaksi error provider berbasis prefix.
- **S7 (Low):** `project.rs:100` overflow scene.json memakai varian `ExportPathDenied` (menyesatkan).

### Arsitektur
- **R1 (Medium):** file terlalu besar: `translator.rs` 11.847, `command/bus.rs` 3.876, `gltf.rs` 3.160, `mesh/ops.rs` 2.953, `tools.rs` 2.189.
- **R2:** tidak ada `commands.rs` per domain; `character` tanpa `ops.rs`; 9 `#[allow(clippy::too_many_arguments)]`; parsing `mirror_x/y/z` diulang >=8x di `translator.rs`.

### Concurrency / performa
- **C1 (Medium):** `ui/inspector.rs:1320-1323` membuat thread + `tokio::Runtime` baru per request AI; join saat shutdown UNKNOWN.
- **P1 (UNKNOWN):** `render/viewport.rs:158-159,217,260` alokasi `Vec` / `mesh.clone()`; belum terbukti per frame.

### Observability / API
- **O1 (PARTIAL):** setup `tracing-appender` dan redaksi header sesuai `error-and-logging.md` tidak ditemukan lewat grep (UNKNOWN); redaksi hanya di `direct/mod.rs`; cek log storm belum dilakukan.
- Paritas skema MCP vs handler dan determinisme ekspor `gltf.rs`: UNKNOWN.

## 4. Validasi
fmt, clippy `-D warnings`, test: lulus. `cargo audit` dijalankan; `cargo-deny` tidak terpasang. Tidak ada fault injection, fuzzing, benchmark, atau `knl-view trace`.

## 5. Asumsi dan risiko tersisa
- Cakupan parsial `translator.rs` / `gltf.rs`.
- Kesegaran advisory DB `cargo audit` belum dicek.
- A3 butuh keputusan owner (state UI vs mutasi scene).

## 6. Status tindak lanjut
Belum ada perbaikan. Rekomendasi pertama: perketat parsing argumen AI/MCP (A1, bersama A2 dan S3).
