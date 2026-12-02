# Kolaborasi Multi-Agent via MCP v2 — Satu Agen Multi-Sesi + Identitas per Request

Severity: P3
Class: CEILING

Tanggal: 2026-11-24. Lanjutan dari [kolaborasi-multi-agent_v1.md](./kolaborasi-multi-agent_v1.md) (potensi, lock, koreografi, kanal niat).

## Satu agen, banyak sesi

Kasus paling realistis — dan separuh masalahnya lebih ringan. Sesama sesi tidak perlu saling curiga: konvensi, gaya, dan memori bisa dibagi (catatan handoff, memori eksternal sama), koordinasi jadi prosedural bukan negosiasi. Aturan steal lock bisa longgar karena pemiliknya satu otak.

Yang tetap rusak: server buta sesi. Satu bearer token untuk semua koneksi, tanpa session ID dan actor di history. Bahaya khas kasus ini: *undo bunuh diri sendiri* — sesi A undo me-rollback kerjaan sesi B (satu undo stack buta pemilik) — plus duplikasi tugas (dua sesi baca scene sama, ambil job sama).

Desain minimal (lebih murah dari multi-agen beda): session ID per koneksi di level transport, working set per sesi (partisi node), protokol handoff antar sesi via papan tulis v1. Lease lock tetap perlu (sesi bisa mati diam-diam).

## Identitas wajib di tiap request

Tanpa ini semua di atas mati. Tiga opsi, dari paling rapi:

1. Field `_meta` JSON-RPC (`sessionId`, `agentId`) — idiomatis, tanpa ubah schema tool.
2. HTTP header (`X-Agent-Id` / `X-Session-Id`) — bersih di transport; stdio butuh jalur kedua (env var / handshake `initialize`).
3. Token per sesi — identitas + auth satu paket, tapi butuh alur penerbitan/expired.

Praktis: `_meta` untuk identitas + bearer existing untuk auth. Server wajib pakai identitas di tiga tempat: catat actor di history, cek lock tolak-milik-orang-lain, tulis ke log audit.
