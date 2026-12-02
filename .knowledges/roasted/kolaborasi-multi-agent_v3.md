# Kolaborasi Multi-Agent via MCP v3 — Mode Bind + Redis Dicoret

Severity: P3
Class: CEILING

Tanggal: 2026-11-24. Lanjutan dari [kolaborasi-multi-agent_v2.md](./kolaborasi-multi-agent_v2.md).

## Switch mode bind (keputusan desain)

Bind address server HTTP MCP harus bisa switch tiga mode, bukan IP bebas:

- **Local** (default, perilaku sekarang): bind `127.0.0.1` only. Longgar boleh, aman secara posisi.
- **Intranet**: bind `0.0.0.0` + token per agen/sesi wajib + rate limit + idealnya TLS. Mode paling berbahaya bila berdiri sendiri (token plaintext di kabel).
- **Tunnel** (Cloudflare/Tailscale/ngrok/SSH reverse): bind tetap `127.0.0.1`, eksposur milik tunnel (enkripsi + access control di sana). Paling aman untuk internet; kode studio tidak perlu tahu.

Aturan: tiap mode bawa guardrail-nya (local longgar, intranet token+limit, tunnel verifikasi asal loopback). UI satu dropdown + indikator risiko per mode. Switch bind tanpa paket pengaman = tombol bunuh diri. Belum diimplementasi — desain tercatat, menunggu perintah implementasi.

## Redis dicoret (keputusan)

Redis tidak jadi dipakai. Alasan: Redis in-memory juga (tak selesaikan RAM penuh), berat sebagai proses tambahan untuk studio desktop, dan kebutuhan nyata (lock, papan tulis, memori agen) cukup oleh in-process + file lokal sampai skenario distributif nyata tiba. Bila distribusi tiba: abstraksi trait `CoordinationStore`, backend in-memory default, Redis opsional di belakang trait. Koordinasi lintas worker tetap lewat main otoritatif + `scene_batch` atomik.
