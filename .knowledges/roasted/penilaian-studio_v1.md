# Penilaian Studio Tessel — OK 6, Gila 8, Gokil 7

Severity: P2
Class: CEILING

Tanggal: 2026-11-24. Basis: [rachmanzz-audit-10-skills_v1.md](./rachmanzz-audit-10-skills_v1.md) + `cargo test --workspace` 132 passed / 0 failed. Sifat catatan ini: opini ber-evidence, bukan temuan bug baru.

## Nilai

- OK 6/9 — fondasi solid (test hijau, meshing deterministik, undo/save atomik, guardrail batch + traversal block), tapi belum kelas produksi (tanpa timeout AI, cancel semu, startup tanpa validasi, nol observability).
- Gila 8/9 — ambisi ngawur (positif): studio Pure Rust 4 mode + greedy meshing/AO/DDA + rigging/skinning + glTF morph + Direct AI + MCP + screenshot GPU headless, oleh tim kecil.
- Gokil 7/9 — demo memukau (AI bangun aset via MCP, turntable GIF 360°, preset Godot/Unity/Unreal sekali klik); rough edge menahan 2 poin terakhir.

## Langit-langit saat ini (belum mampu)

1. Cancel/brake beneran — worker AI dan thread HTTP tak bisa dihentikan paksa; provider hung = hang selamanya.
2. Kolaborasi/durabilitas — history in-memory, recovery cuma snapshot; tanpa sync, multi-user, atau audit trail persisten.
3. Observability produksi — tanpa metrik/health-check/tracing lintas-crate; buta saat error di mesin user.
4. Headless penuh — tool kamera butuh GUI hidup; antrean MCP unbounded bisa freeze UI.
5. Validasi input — lubang wrapping i64, NaN lolos, alokasi ellipsoid pra-cek; DoS alokasi masih terbuka.
6. Bukti performa — tanpa BVH/cache/benchmark; klaim cepat belum berangka.

## Syarat naik ke 8+ OK

Tutup nomor 1–3 (timeout + JoinHandle + cancel token; schema validasi startup; metrik/health minimal), tambah `cargo-audit` terjadwal, dan satu benchmark meshing/export sebagai budget regresi.
