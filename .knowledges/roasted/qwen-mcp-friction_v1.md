# Temuan Qwen: Friksi MCP 138 Tool — Quirk API & Biaya Round-Trip

Severity: P2
Class: DEBT

Tanggal: 2026-11-26. Sumber: laporan pemakaian Qwen atas permukaan MCP Tessel
(`crates/tessel-ai/src/tools.rs`, `translator.rs`, `mcp/`). Bukan hasil audit
baca-kode sesi ini: angka 138 terverifikasi dari repo, perilaku quirk berstatus
REPORTED (dilaporkan Qwen lewat eksperimen, belum direproduksi independen di sini).

Verifikasi parent: tepat 138 entri tool (`grep -c '^            "name":'`
atas `tools.rs` = 138, sisanya field parameter). Klaim quirk di bawah
dikutip dari laporan Qwen, bukan observasi sesi ini.

## Temuan 1 — Quirk API harus ditemukan lewat eksperimen (REPORTED)

- Primitif bottom-anchored: 29 posisi harus dikoreksi manual.
- Tanda (sign) rotasi bone hanya bisa dipastikan lewat screenshot samping.
- Export PNG tergantung mode (perilaku berubah antar mode tanpa sinyal di tool).

Akar: aturan nyata yang tak tertulis di titik keputusan. Agen tidak bisa
membaca apa yang tidak ditulis — maka ia menebak lewat coba-coba, dan setiap
model baru mengulang eksperimen yang sama dari nol (learning cost berulang).

## Temuan 2 — 138 tool memaksa search-dulu-sebelum-call (VERIFIED count, REPORTED cost)

Dengan 138 tool, tiap langkah butuh pencarian signature dulu; round-trip
lebih banyak daripada menulis skrip langsung. Jumlah tool bukan masalahnya —
biaya pencarian per langkah yang masalah.

## Arah solusi (belum dikerjakan, untuk diputuskan)

1. Tuliskan perilaku di titik keputusan: anchoring, arah rotasi, matriks
   mode-export masuk ke deskripsi tool atau satu panduan konvensi yang dibaca
   dulu. Target: agen membaca, bukan menebak.
2. Normalkan yang bisa dinormalkan: seragamkan jangkar primitif (atau tambah
   parameter eksplisit), tambah pratinjau kering untuk rotasi/transform.
   Quirk yang dihapus tidak perlu dipelajari.
3. Kunci perilaku diketahui jadi uji baku yang dipatok (termasuk hasil
   eksperimen Qwen), agar tidak ditemukan ulang tiap sesi.
4. Jadikan batch atomik (`scene_batch`, cap 512, rollback penuh —
   `translator.rs:651-710`) jalur anjuran multi-langkah, bukan call satu-satu.
5. Pencarian berbasis niat + contoh pemakaian per tool, atau resep tugas umum
   yang dikurasi — agen mengambil resep, bukan merakit 138 potongan.
6. Satu tool eksekusi skrip hanya bila di-sandbox ketat dan diaudit setara
   tool lain; jangan jadi jalan pintas melewati validasi yang sudah ada.

Urutan saran: mulai dari jangkar primitif dan tanda rotasi — di situlah biaya
eksperimen berulang paling mahal.

## Evidence pointer

- Registry: `crates/tessel-ai/src/tools.rs:4` (`tool_definitions()`), 138
  tool (`:7` dst.), dipakai `mcp/mod.rs:66` dan batch `translator.rs:9644`.
- Batas yang relevan: `scene_batch` 512 + rollback (`translator.rs:651-710`),
  koordinat ±256 (`translator.rs:21-26`), batch voxel 50k (`:19`).
- Quirk dilaporkan Qwen (perlu reproduksi): 29 posisi bottom-anchor, sign
  rotasi bone via screenshot samping, ketergantungan mode export PNG.

## Asumsi & risiko sisa

Quirk belum direproduksi independen — sebelum aksi 1–3, konfirmasi tiap quirk
dengan uji pin (screenshot + assert) agar solusi tidak dibangun di atas
laporan yang salah. Tool skrip (aksi 6) adalah pelebaran permukaan serang;
tanpa sandbox, risikonya lebih besar dari hematnya round-trip.
