# Audit Full Workspace — Tessel (audit.md)

Severity: P1
Class: BUG

Tanggal: 2026-11-26. Aturan: [audit.md](/home/natadana/rahman-project/tessel/audit.md) (§0–§5). Scope: workspace `tessel` (`tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`, `tessel-app`), read-only, 5 auditor paralel + 1 sintesis. Semua klaim dibuka body-nya sebelum dikutip; status mengikuti audit.md (`VERIFIED/PARTIAL/CONTRADICTED/NOT_FOUND/UNKNOWN`).

Validasi: `cargo fmt --check` bersih, `cargo clippy --workspace --all-targets -- -D warnings` bersih, `cargo test --workspace` **184 passed, 0 failed** (56+30+72+23+3; doc-tests 0) — dijalankan dan diobservasi sesi ini, termasuk diff `gltf.rs` yang belum di-commit.

## Ringkasan verdict per skill

- architecture-and-config-hygiene — VERIFIED + PARTIAL. Core headless (`glam/serde/thiserror` saja, nol `wgpu/winit/egui/tokio/reqwest`), arah dependensi render→core benar tanpa cycle, layout anchor SRP utuh. PARTIAL: disiplin Command-bus hanya konvensi (field `SceneState` pub, bypass mungkin, belum ditemukan di core); startup degrade-with-backup bukan fail-fast (settings korup di-reset + log, `base_url` invalid di-reset + log, fallback temp-dir sunyi, keyring gagal → key kosong).
- business-logic-and-input-validation — VERIFIED + PARTIAL. Invariant dijaga (PaletteIndex nonzero, canvas 1..=512, saturating voxel + recompute saat deserialize, cap 50k, `div_euclid`, flip baris piksel). PARTIAL: nama node tanpa max-length; `base_url` hanya gate skema (config tempelan bisa arahkan egress ke host internal); importer toleran (vt rusak/unknown tag/non-triangle di-skip diam-diam — standar tapi tak tercatat).
- data-integrity-and-lifecycle + api-contracts-and-integrations — VERIFIED + PARTIAL/UNKNOWN. Satu bus Command, revert Transaksi atomik + test roundtrip; export deterministik (BTreeMap di mana-mana, nol HashMap di io, skala preset 1.0/100.0/1000.0, passthrough CCW, konversi VOX Z-up simetris); batas impor fail-closed (caps, take-limit, schema gate, save atomik tmp+fsync+rename, containment traversal ber-test). PARTIAL: byte-stabilitas ZIP belum pasti (mtime tak diinspeksi); flip piksel→voxel tak ada di io (di core, tak dibaca dari sini). UNKNOWN: grup >16 level di-silent-ungroup; konformansi validator glTF; keamanan konkuren (tanpa lock, test single-thread).
- application-security-and-isolation — VERIFIED + PARTIAL. Traversal contained (semua tool file lewat `resolve_safe_export_path` + test `EXPORT_PATH_DENIED` + test dialog); secret hanya di header/bearer/keyring/0o600, Debug redact, bearer constant-time + loopback gate; CLI batch bounded 16MiB. PARTIAL: `ProviderStatus` menanam body provider mentah ke error; token tampil plaintext di field UI + snippet; body `resolve_safe_export_path` tak dibaca (klaim bertumpu call-site + test); binding `open_path/save_path` batch tak diinspeksi.
- resilience-and-error-handling — VERIFIED + CONTRADICTED. Direct AI single-shot (10s+60s, cap 4MiB, nol retry → tanpa amplifikasi); MCP HTTP 15s/120s + antre 64 + 429 shed. CONTRADICTED: gagal import/texture/save/open di tessel-app hanya `tracing::error` tanpa dialog (`app.rs:1198`) — no-op sunyi; error `execute/undo/redo` dibuang `let _` (`input.rs:144`); `AppSettings::save` menelan IO error. NOT_FOUND: tanpa retry/backoff/circuit-breaker di Direct AI (fail-fast, 5xx transien jadi hard error).
- observability-and-audit-trail — VERIFIED + PARTIAL. Envelope error JSON berkode stabil tanpa trace/SQL; tanpa secret di log. PARTIAL: passthrough body provider; jalur sunyi di atas tanpa permukaan UI.
- performance-and-resource-efficiency + evidence-led-concurrency-and-delivery — VERIFIED + PARTIAL + UNKNOWN. Re-upload GPU revision-gated bukan per-frame (`viewport.rs:107-121`); render per-frame hanya uniform write + draw; statics bounded (shadow 2048, clamp kanvas/kamera). PARTIAL: tanpa pooled buffer reuse (recreate per perubahan + Vec/clone per sync); `capture_rgba_bytes` blokir readback tanpa timeout. UNKNOWN: tanpa profil terukur; frekuensi `sync_scene` dan thread capture tak diinspeksi.
- Rust reliability rules — PARTIAL. Nol `.expect()/panic!` di src keempat crate kecuali `unreachable!()` di `SceneState::new` (`state.rs:86-92`) untuk path infallible — nyaris bersih tapi tidak literal; sisa unwrap hanya `#[cfg(test)]` atau kombinator `unwrap_or*`.

## Temuan utama (aksi)

1. Surfacing UI untuk gagal save/open/import dan error undo/redo; kembalikan `Result` dari `AppSettings::save`. (`app.rs:1198`, `input.rs:144`, `settings.rs:140`)
2. Putuskan status `unreachable!()` di `SceneState::new` dan hardening field pub vs disiplin. (`scene/state.rs:86-92,39-70`)
3. Review host-allowlist `base_url`, redaksi body provider, masking token di dialog. (`direct/mod.rs:184-203,291-296`, `mcp_dialog.rs:229`)
4. Verifikasi byte-stabilitas ZIP, grup >16 level, dan validator glTF independen. (`project.rs:42-53`, `gltf.rs:25-28`)
5. Timeout/shed untuk `capture_rgba_bytes` bila pernah di thread frame; ukur profil sync/render. (`viewport.rs:549-557`)
6. Fail-fast atau dokumentasikan fallback startup (temp-dir sunyi, key kosong). (`settings.rs:39,113,132`)

## Catatan diff user (bukan temuan)

Diff belum di-commit di `crates/tessel-io/src/gltf.rs` (`is_morphed_export_node` sebagai single source of truth, `:61-79`, gate `:504-511`/`:1306-1326`, regression test `:2345-2405`) dinilai directionally correct — perbaiki drift gate morphed_order vs dedicated-primitive, BTreeMap order dan debug_assert terjaga; nit sisa hanya biaya `to_triangulated_flat()` berulang. Test suite lolos dengan diff ini.

## Evidence pointer

- Core: `scene/state.rs:39-70,86-92`, `command/bus.rs:639,3006-3022,3432`, `command/history.rs:97-168`, `palette/nano.rs:10-15`, `store.rs:9-11`, `pixel/canvas.rs:50-53`, `ops.rs:102-108`, `voxel/chunk.rs:44-50`, `volume.rs:30-43,207-225`, `nano.rs:33-42`, `ops.rs:56-73,127-147`.
- IO: `gltf.rs:1,25-28,61-79,115,128,167,186,236,244,504-530,790,1285-1326,1682-1685,2345-2405`, `lib.rs:94-100,112-180`, `vox.rs:13-66,108-144`, `mesh_io.rs:23-70,91-145,211-388`, `project.rs:42-125`.
- AI: `translator.rs:19-53,426-474,614-710,1033-1095,1851,6599-6646`, `direct/mod.rs:59-75,131-163,184-296,330-354`, `mcp/http.rs:42,146-186,283-382,432-512`, `mcp/mod.rs:44-45,99-110,581-600`, `error.rs:42-77`, `batch.rs:264`, `headless.rs:17-99,330-400`.
- Render: `viewport.rs:48,85,107-121,154-271,389,417-557`, `mesh_pass.rs:11,615,660-674,838-864,994`, `grid_pass.rs:105`, `overlay_pass.rs:318-330`, `shadow_pass.rs:35-37,169-188`, `pixel_pass.rs:29-34,203-262`, `camera.rs:91-108,251`, `error.rs:1-22`.
- App: `main.rs:136-140,202`, `settings.rs:39,113,132,140,175,247`, `app.rs:536,1198,1447`, `input.rs:144`, `ui/export_dialog.rs:61,330`, `ui/mcp_dialog.rs:229`, `ui/quick_start.rs:589`.

## Asumsi & risiko sisa

Model ancaman desktop single-user lokal; klaim bertumpu pada body dibaca + test dieksekusi lolos, bukan profiler/scanner/validator. Risiko berurutan: (1) jalur sunyi → surfacing UI; (2) allowlist host + redaksi + masking; (3) putusan maintainer soal `unreachable!`/field pub; (4) tiap UNKNOWN butuh uji terarah. Omitted: mesher/mesh-ops/character bodies di luar sampel, tail test gltf, `file-format-spec.md`, translator 10k+ baris (sampel arm risiko), WGSL, UI internal non-fokus, CVE scan.
