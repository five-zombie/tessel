# Multi-Agent MCP Collaboration — Premium Product (Pending)

**Status**: `PENDING` *(Ditunda — direncanakan sebagai produk premium terpisah)*

## Visi Produk — "Figma Multiplayer untuk AI Agent 3D Studio"
Menjadikan satu viewport 3D **Tessel** yang hidup sebagai ruang kerja kolaboratif real-time bagi banyak agen AI (atau banyak sesi) secara paralel, deterministik, dan aman — di mana pengguna manusia cukup mengamati seluruh adegan game tumbuh secara langsung lalu 1 klik export `.glb` siap pakai untuk Godot, Unity, Unreal, maupun Three.js.

## Keputusan Strategis & Segmentasi
- **Produk Premium**: Diposisikan sebagai **produk premium** untuk studio game, tim pipeline AI-agentic, dan produksi aset massal (terpisah dari **Tessel Core** yang tetap fokus untuk solo dev & 1 agen AI).
- **Lisensi & Repositori Terpisah**: Menggunakan **lisensi berbeda** dan **repositori berbeda** dari repo utama `tessel`.
- **Tanpa Infrastruktur Berat**: Tetap berjalan **Pure Rust lokal di GPU pengguna** tanpa Redis/broker eksternal (`CoordinationStore` in-process + file lokal), dengan dukungan eksposur jaringan aman via switch mode bind (**`Local`** / **`Intranet`** / **`Tunnel`**).

## Aturan Akses Lock (Write-Exclusive, Read-Shared)
- Ketika sebuah object/node sedang di-**lock** oleh agen yang sesinya memegang akses tulis atas object tersebut, **agen/sesi lain tetap memiliki akses read-only** terhadap object tersebut (membaca metadata, bounds, vertex/bone/keyframe, serta mengambil `viewport_screenshot` untuk referensi proporsi dan koreografi).
- Hanya operasi **mutasi/tulis** terhadap object yang terkunci yang ditolak (`NODE_LOCKED`) bagi agen/sesi selain pemilik lock.
- Setiap request membawa identitas sesi (`_meta.agentId` / `sessionId`) untuk **session-scoped undo** (mencegah *undo* satu sesi membatalkan kerjaan sesi lain), **lease lock dengan TTL otomatis** (anti-deadlock jika agen putus), dan **audit trail**.

## Skenario Kolaborasi Real-Time (4 Peran Paralel di 1 Viewport)
1. **Agen A (Character Artist)**: Mengunci (`lock`) node karakter P1 untuk sculpt anatomi & rigging.
2. **Agen B (Weapon & Prop Artist)**: Tetap memiliki akses **read-only** ke P1 — membaca bounds kepala, posisi telapak tangan kanan, dan tinggi bahu secara real-time — lalu membuat helm & senjata yang langsung pas 1:1 di genggaman P1 tanpa risiko merusak mesh P1.
3. **Agen C (Animator / Choreographer)**: Membaca posisi P1 & P2 secara read-only lalu menyusun keyframe aksi & timing menghindar secara paralel melalui papan tulis niat bersama (`tessel://intents/feed`).
4. **Agen D (QA / Showcase)**: Mengambil `viewport_screenshot` multi-angle & render turntable `.gif`, lalu memposting catatan koreksi proporsi/clipping ke papan tulis bersama.

## Keunggulan Kompetitif (Moat)
- **Single Command Bus Atomik + MCP Native**: Mutasi paralel deterministik dan *undoable*, tidak rawan crash/race seperti scripting ad-hoc di editor 3D konvensional.
- **Editable Per-Node & Per-Bone**: Berbeda dari generator 3D AI cloud yang menghasilkan *black-box mesh* tak rapi, seluruh aset hasil kolaborasi agen tetap terstruktur bersih dan siap pakai di game engine.
- **Zero Cloud GPU Cost**: Render viewport, skinning, dan turntable GIF jalan langsung di GPU lokal pengguna.

## Referensi Desain Awal
- [kolaborasi-multi-agent_v1.md](../roasted/kolaborasi-multi-agent_v1.md) — Potensi multi-agent co-creation, per-node lease lock, koreografi timeline, dan kanal niat bersama.
- [kolaborasi-multi-agent_v2.md](../roasted/kolaborasi-multi-agent_v2.md) — Skenario satu agen multi-sesi dan identitas wajib per request (`_meta.agentId` / `sessionId`).
- [kolaborasi-multi-agent_v3.md](../roasted/kolaborasi-multi-agent_v3.md) — Switch mode bind (`Local` / `Intranet` / `Tunnel`) dengan guardrail per mode, serta keputusan tanpa Redis (in-process `CoordinationStore`).
