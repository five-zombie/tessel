# Kolaborasi Multi-Agent via MCP — Potensi, Lock & Koreografi

Severity: P3
Class: CEILING

Tanggal: 2026-11-24. Lanjutan dari [rachmanzz-audit-10-skills_v1.md](./rachmanzz-audit-10-skills_v1.md) dan [penilaian-studio_v1.md](./penilaian-studio_v1.md). Sifat: catatan diskusi desain, belum ada implementasi.

## Potensi 2+ agen bangun objek bersama

Bisa, dengan catatan. Pendukung yang sudah ada: kontrak MCP multi-klien friendly (`tools/list`, `scene_batch` atomik s.d. 512 call), Command Bus satu pintu + undo/redo atomik per batch. Penghalang saat ini:

- Satu-satunya state bersama yang hidup hanya via HTTP LiveMCP ke GUI; server stdio tiap proses punya `SceneState` sendiri (agen stdio = dunia paralel yang divergen).
- HTTP single-thread sekuensial, tanpa fairness/prioritas.
- Tanpa kepemilikan (lock node, actor ID, deteksi konflik) — last-write-wins + undo tercampur.
- Tanpa idempotency — retry setelah timeout = eksekusi ganda.

Pola alami bila dikembangkan: spesialisasi peran (sculpt / rig / paint / export QA), partisi spasial (node berbeda per agen), atau koordinator yang bagi tugas jadi `scene_batch` bergiliran.

## Desain lock ("gua kerjain object ini")

Belum ada primitifnya; jarak dekat. Butuh: identitas per agen (hari ini satu bearer token untuk semua → perlu `X-Agent-Id` atau token per agen), tool `scene_lock_node`/`scene_unlock_node` simpan `(node_id → agent_id + lease)`, enforcement di dispatch (mutasi ke node milik agen lain ditolak), lease + expiry anti lock yatim. Gratis dari kode existing: `character_set_node_bone_mask` untuk isolasi per-limb. Aturan anti-deadlock (urutan lock + timeout steal) wajib sejak hari pertama.

## Koreografi lintas agen ("gua nembak ke sana, lu menghindar di timing sekian")

Koordinasi waktu, bukan lock. Pola: kontrak timeline bersama (clip + fps + detik kesepakatan) → agen A tulis keyframe tembakan → agen B baca lalu tulis keyframe menghindar di timestamp disepakati → verifikasi bareng via `viewport_screenshot`. Mekanik sudah ada (`scene_batch` + `character_set_keyframe`).

## Lubang bersama: kanal niat

MCP saat ini request-response murni; `notifications/*` dibuang tanpa respons. Agen tak bisa menyiarkan niat kecuali via polling. Butuh papan tulis bersama: resource baru (`tessel://locks/active`, `tessel://intents/feed`) atau notifications jadi broadcast ke semua klien HTTP (perlu registry koneksi).

## Prasyarat minimal (ringkas)

Lock per-node + actor ID di history + idempotency key per tool call + antrean adil di HTTP. Tanpanya, 2+ agen = dua orang gambar di kanvas sama sambil saling menimpa.
