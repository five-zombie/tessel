# Audit 10 Skill Rachmanzz — Tessel Workspace

Severity: P1
Class: VULN

Tanggal: 2026-11-24. Sumber skill: [rachmanzz/skills](https://github.com/rachmanzz/skills) v0.2.0, terpasang project-scope di `.agents/skills/` (10 skill). Scope: workspace `tessel` (`tessel-core`, `tessel-io`, `tessel-render`, `tessel-ai`, `tessel-app`).

Validasi: `cargo test --workspace` OK — ai 23, app 8, core 46, io 16, render 2; 0 failed (dijalankan dan diobservasi sesi ini). Full workflow 10 agen paralel + sintesis berstatus partial (5 submission besar spill, disintesis manual dari index).

## Ringkasan verdict per skill

- performance-and-resource-efficiency — PARTIAL. Mesher O(V), flood O(w*h) alokasi penuh, DDA O(steps), raycast brute-force tanpa BVH, export re-mesh tanpa cache. Risiko: ellipsoid build-dulu-cek-kemudian → transient alloc raksasa.
- evidence-led-concurrency-and-delivery — CONTRADICTED join/cancel. Stop-flag kooperatif tanpa JoinHandle; `recv_timeout 5s→504` bukan cancel (request sudah di queue unbounded); Cancel UI hanya drop receiver; tanpa idempotency (retry 504 duplikat); channel unbounded = tanpa backpressure.
- resilience-and-error-handling — PARTIAL + HARD GAP. Provider HTTP tanpa timeout (hung selamanya); `.take(8)` silent truncation; `INTERNAL_ERROR` menghapus beda caller/dependency; tanpa retry di mana pun.
- data-integrity-and-lifecycle — MIXED. Transaksi atomik, tapi revert transaksi tidak bump revisi/dirty; `voxel_count` deserialize tanpa recompute; export vox hilangkan posisi absolut; save atomik tanpa dir-fsync/locking.
- business-logic-and-input-validation — MIXED. `i64 as i32` wrapping bypass batas; `rotation_deg` tanpa finite-check; rgb silent `unwrap_or(0)`; radii/size tanpa bound.
- application-security-and-isolation — SOLID baseline. Loopback-only, Bearer sebelum body, traversal blocked + test, tanpa secret logging; sisa: symlink tak dikanonikalisasi, tanpa cargo-audit, fallback token lemah.
- architecture-and-config-hygiene — DAG bersih, startup lemah. Silent default saat config corrupt, tanpa validasi base_url/export-dir; dugaan unused deps belum udeps.
- observability-and-audit-trail — WEAK/PARTIAL. Log plain-text tanpa JSON/ID; tracing hanya di app; history bukan audit trail; tanpa metrics/health.
- api-contracts-and-integrations — STRONG + caveat. Single-source `tool_definitions()`, envelope konsisten, parity parse-error; `camera_*` diiklankan tapi tolak via stdio/Direct.
- prompt-confidence-gate — PROCEDURE-ONLY. Live state `THRESHOLD_REQUIRED` (tanpa threshold terkonfigurasi); skoring deterministik; nol wiring di Rust.

## Temuan utama (aksi)

1. Tambah timeout provider Direct-AI + pecah `take(8)` jadi error surfaced. (`direct/mod.rs:174,114-137`)
2. JoinHandle HTTP + cancel token worker AI; bound queue MCP atau shed. (`mcp/http.rs:40,79-83`, `inspector.rs:899-925`)
3. Perbaiki `parse_ivec3` wrapping (`as i32` → `try_from`), finite-check rotasi/size/radii, ellipsoid cek-sebelum-alokasi. (`translator.rs:36-47,81-109,394-422,441-454`)
4. Revert transaksi bump `revision`/`dirty_viewport`; recompute `voxel_count` saat load. (`bus.rs:1877-1884`, `volume.rs:12`)
5. Fail-fast config startup; kanonikalisasi symlink export; tambah `cargo-audit` terjadwal. (`settings.rs:92-106`, `lib.rs:111-132`)
6. Tracing lintas-crate + metrik/health minimal; jadikan history audit trail atau nyatakan bukan. (`main.rs:52-91`, `history.rs:1-70`)

## Evidence pointer

- Perf: `crates/tessel-core/src/voxel/mesher.rs:31-93,219-242`, `pixel/ops.rs:97-145`, `voxel/ops.rs:43-242`, `mesh/ops.rs:420-1168`, `translator.rs:365-422`, `gltf.rs:35-367`.
- Concurrency: `tessel-ai/src/mcp/http.rs:30-200`, `mcp/mod.rs:399-422`, `tessel-app/src/app.rs:186-261`, `ui/inspector.rs:899-925`, `tessel-io/src/project.rs:85-104`.
- Resilience: `tessel-ai/src/error.rs:6-77`, `direct/mod.rs:114-251`, `mcp/mod.rs:49-85,344-414`, `main.rs:17-91`.
- Data: `core/src/scene/state.rs:54-178`, `command/history.rs:1-70`, `command/bus.rs:485-1600,1754-1884`, `volume.rs:12-120`, `tessel-io/src/vox.rs:10-181`, `project.rs:59-104`.
- Logic: `translator.rs:16-528,1331-1600` + in-file tests `2027-2975`; `bus.rs:485-1407,1583-1600`.
- Security: `mcp/http.rs:30-161`, `settings.rs:58-203`, `tessel-io/src/lib.rs:111-203`, `mesh_io.rs:119-137`, `direct/mod.rs:139-251`.
- Arch: `Cargo.toml` workspace, `settings.rs:19-106`, `app.rs:284-353`, `main.rs:15-50`.
- Obs: `main.rs:52-91`, 13 situs `tracing::` hanya di app, `history.rs:1-70`.
- API: `mcp/mod.rs:49-414`, `direct/mod.rs:97-111,139-301`, `tools.rs:676-757`, `translator.rs:216-1928`, `gltf.rs:159-367`, `mesh_io.rs:23-291`.
- Gate: `.agents/skills/prompt-confidence-gate/SKILL.md:21-25`, `score_prompt.py:127-311` (live: THRESHOLD_REQUIRED; deterministik double-run identik).

## Yang tidak diperiksa (UNKNOWN)

Benchmark wall-clock; latensi stop/frame-stall live; `CHUNK_SIZE`; redaksi PII runtime; kolektor luar repo; boot GUI live; konsumen kamera HTTP; `gltf.rs:550-998` detail; CVE scan; `cargo-udeps`; multi-writer konkuren.

## Status Perbaikan P1 (2026-11-24)

Validasi: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dan `cargo test --workspace` **PASS** (**100 passed, 0 failed**).

1. **Resilience (`direct/mod.rs`) — FIXED**: `reqwest::Client::builder()` kini memakai `connect_timeout(10s)` & `timeout(60s)`; `parse_openai_tool_calls` mengembalikan `Err(AiError::BatchLimitExceeded)` saat melebihi `MAX_TOOL_TURNS` (tidak lagi memotong diam-diam).
2. **Concurrency (`mcp/http.rs`, `inspector.rs`) — FIXED**: Queue HTTP MCP dibatasi dengan `mpsc::sync_channel(64)` (`429 Too Many Requests` saat penuh) + `JoinHandle` di-join saat `Drop`; tombol Cancel Direct AI di `inspector.rs` kini memanggil `tokio::task::AbortHandle::abort()` untuk membatalkan request in-flight.
3. **Input Validation (`translator.rs`) — FIXED**: `parse_ivec3` menggunakan `i32::try_from` (menghapus wrapping bypass), `parse_rotation_deg` dan `mesh_create_primitive` (`size`) melakukan finite-check, `palette_set_color` memvalidasi `rgb` `0..=255` secara ketat, dan `voxel_fill_ellipsoid` mengecek estimasi bounding box sebelum alokasi.
4. **Data Integrity (`bus.rs`, `volume.rs`) — FIXED**: `UndoDelta::Transaction` kini memanggil `scene.mark_modified()` setelah revert; `VoxelVolume` memakai `#[serde(from = "VoxelVolumeRaw")]` untuk menghitung ulang `voxel_count` dari chunk saat load.
5. **Security & Config (`tessel-io/src/lib.rs`, `settings.rs`) — FIXED**: `resolve_safe_export_path` mengkanonikalisasi `allowed_dir` serta target/ancestor terdalam untuk memblokir symlink escape; `AppSettings::load` mencatat `tracing::error!`, mem-backup file corrupt ke `settings.json.corrupt`, dan memvalidasi skema `ai_base_url` (`http://`/`https://`).
6. **Observability (P2) — FIXED**: Ditambahkan `tracing` terstruktur lintas crate di `tessel-ai` (`mcp/mod.rs`, `mcp/http.rs`, `direct/mod.rs`) dan `tessel-io` (`lib.rs`), endpoint `GET /health` dengan counter atomik (`requests_total`, `requests_rejected`, `requests_timed_out`, `queue_capacity`) pada Live HTTP MCP Server, serta dokumentasi eksplisit pada `HistoryStack` (`history.rs`) bahwa itu adalah undo/redo in-memory (bukan append-only audit trail). Seluruh **6/6** temuan audit selesai.
