# Remote Web Adapter (SSE & WebSocket/CBOR) — Premium Feature (Pending)

**Status**: `PENDING` *(Ditunda — direncanakan sebagai adapter/plugin premium terpisah, bersifat plug-and-play, bukan bagian dari `main` / Tessel Core)*

## Visi & Konsep Utama
- **Tessel as Engine & Backend (BE), Web as Separate UI**: `tessel-core` tetap menjadi mesin *headless* dan *single source of truth* melalui **Single Command Bus**, sementara Web membangun tampilannya sendiri secara terpisah (tanpa memaksa `egui`/`wgpu` masuk ke browser).
- **Headless Background Execution (Tanpa Grafik / Tanpa Window)**: Khusus skenario remote, Tessel berpotensi dijalankan penuh di background sebagai daemon/service **tanpa UI (`egui`/`winit`) dan tanpa konteks GPU (`wgpu`)**. Pada mode ini Tessel murni bertindak sebagai **Engine + Backend** (dapat berjalan di VPS, cloud box, atau workstation tanpa display), sedangkan seluruh rendering visual ditangani oleh sisi Web UI.
- **Plug-and-Play Adapter**: Dipasang sebagai crate/adapter opsional yang hanya diaktifkan saat dibutuhkan—khususnya untuk skenario kerja jarak jauh (*overseas* / remote monitoring & control)—tanpa menambah dependensi atau kompleksitas pada jalur `main` lokal.

## Arsitektur Transport
1. **SSE Remote (Output-Only Viewer)**
   - Digunakan saat Web murni berperan sebagai tampilan output/monitor pasif tanpa media input dari browser.
   - Adapter mengekspos stream Server-Sent Events (`GET /events`) yang mengirim *initial snapshot* saat koneksi dibuka serta *delta* perubahan state secara realtime dengan *auto-reconnect* bawaan browser (`EventSource`).
2. **WebSocket + CBOR (Two-Way & Non-Simple Payload)**
   - Digunakan saat input dari Web ikut dibuka (`Command` dari Web ke engine) atau saat mengirim payload kompleks/padat (voxel chunk, mesh vertices/indices, rig/bone transforms, `.glb` bytes).
   - **CBOR** (`Binary` frame) dipakai untuk seluruh data non-simpel/domain, sedangkan JSON (`Text` frame) hanya untuk kontrol/status simpel (atau seluruh payload WebSocket disatukan via CBOR agar kontrak `serde` tetap tunggal).

## Kapabilitas & Batasan Arsitektur
- **Full Engine Pipeline di Background**: Tetap menjalankan mutasi `Command` bus (Pixel, Voxel, Low-Poly, Character), export `.glb`/`.tessel`, serta integrasi Direct AI & MCP langsung dari backend.
- **Zero Core Pollution**: Mengikuti aturan *Trait Anchoring* dan *Headless Purity* (`tessel-core` tidak bergantung pada `tokio`, HTTP, WebSocket, maupun SSE).
- **Deterministik & Terurut**: Setiap event output membawa nomor versi/sequence dari Command Bus agar tampilan Web selalu sinkron meski mutasi datang dari Direct AI, MCP, maupun remote client.
