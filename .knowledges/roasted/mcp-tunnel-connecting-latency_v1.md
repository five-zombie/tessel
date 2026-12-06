# Roast: Status "connecting" Lama di Jalur MCP → Cloudflare Tunnel → Tessel GUI (2026-12-03)

- **Severity:** `P2`
- **Class:** `PERF` / `PROCESS`
- **Status:** `CLOSED / FIXED` (implemented in Phases `MF4b`–`MF4c`, finalized in `MF6`)

## 1. Ringkasan

Status **"connecting"** yang lama pada klien MCP bukan hanya soal internet lambat. Ini gabungan 4 faktor di jalur
**MCP → Cloudflare Tunnel (`tessel-mcp.agentdev.web.id`) → `mcp-auth-proxy` → Tessel GUI (HTTP bridge)**.

Konteks sesi: *scene* mall padat (`~4.700 node` / `118.000+ segitiga`) saat memoles mobil `conc_sports_coupe_group` lewat `scene_batch` besar (30–60 aksi per panggilan).

> Catatan bukti: temuan di bawah berasal dari observasi sesi live (gejala + kode HTTP yang terlihat), belum diukur dengan profiler atau log terstruktur.

## 2. Faktor Penyebab

| # | Faktor | Mekanisme | Gejala |
|---|---|---|---|
| F1 | Beban *scene* besar di Tessel | Setiap `scene_batch` besar memaksa rebuild mesh, pencatatan *undo stack*, lalu pengecekan *z-fighting* ke seluruh mall. Selama itu HTTP bridge Tessel tertahan. | Request MCP berikutnya antre lama |
| F2 | Rantai *hop* & *reconnect* Cloudflare Tunnel | Bridge lambat/idle membuat koneksi HTTP/SSE di klien tertahan, lalu klien *reconnect* berulang. | Sempat **HTTP 530** dan **502 Bad Gateway** |
| F3 | Jeda persetujuan *"Always allow"* / *"Selalu izinkan"* | Tiap *reconnect* atau *tool* baru, eksekusi menunggu klik izin; jeda lama membuat *upstream* keburu *timeout*. | Siklus *connecting* ulang |
| F4 | Beban GPU/CPU saat *render* penuh | 4x MSAA + *shadow map* 2048px di *scene* padat membuat *main thread* mudah tersendat saat menerima perintah beruntun. | Respons *tool* melambat saat batch beruntun |

## 3. Cara Cek & Stabilkan Koneksi

### 3.1 Ukur latensi endpoint MCP

```bash
curl -w "\nTotal: %{time_total}s | HTTP: %{http_code}\n" -o /dev/null -s https://tessel-mcp.agentdev.web.id/mcp
```

**Verifikasi:** `Total` di bawah `0.5s` dan kode HTTP bukan `502`/`524`/`530` → jalur Cloudflare Tunnel dan `mcp-auth-proxy` sehat.

### 3.2 Cek log *reconnect*/*timeout* tunnel & proxy

```bash
journalctl -u cloudflared -u mcp-auth-proxy -n 30 --no-pager
```

**Verifikasi:** Tidak ada `connection refused`, `context deadline exceeded`, atau `EOF` berulang pada menit-menit terakhir.

### 3.3 Aktifkan *Draft/Solid Mode* di Tessel GUI selama edit

Mode *draft* melewati *pass* 4x MSAA dan *shadow map* selama memoles geometri; *full PBR* dinyalakan kembali hanya untuk inspeksi tampilan akhir.

**Verifikasi:** Navigasi viewport ringan dan respons *tool* MCP selesai dalam 1–2 detik.

### 3.4 Perkecil ukuran *batch* (sisi eksekusi MCP)

Pecah pemanggilan menjadi *batch* 10–20 aksi, tanpa menumpuk banyak *tool* paralel sekaligus, supaya bridge Tessel tidak tersedak.

**Verifikasi:** Tidak ada lagi jeda *"connecting"* panjang.

## 4. Status Pekerjaan Saat Insiden (`conc_sports_coupe_group`)

Sudah masuk ke *scene*: bodi baru (*arch lip* & *wheel well* gelap), 4 roda *lathe* 24-segmen dengan velg terbuka, kabin kaca & pilar pipih, lampu depan ber-*housing* + proyektor + lensa *flush*, *grille* & *splitter* melengkung, gagang pintu *recessed*, interior, dan buritan baru.

Tersisa:
- Perbaikan arah *normal* beberapa panel kecil (`splitter` / `rear_bezel` / `diffuser`).
- Pengaturan kamera akhir + *checkpoint*.
