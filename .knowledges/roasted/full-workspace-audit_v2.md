# Audit Lanjutan: Di Luar Scope v1 — Tessel Workspace

Severity: P1
Class: BUG

Tanggal: 2026-11-26. Aturan: [audit.md](/home/natadana/rahman-project/tessel/audit.md) (§0–§5). Lanjutan dari [full-workspace-audit_v1.md](/home/natadana/rahman-project/tessel/.knowledges/roasted/full-workspace-audit_v1.md): hanya celah yang kemarin eksplisit di luar scope. 3 auditor paralel + 1 sintesis, read-only, semua klaim berat dikoroborasi independen oleh parent (byte-level `od`, baca langsung, `cargo audit` ulang, `cargo bench` dieksekusi).

Validasi: `cargo audit` exit 0 (473 deps, 0 vuln, 5 unmaintained) — dijalankan anak dan diobservasi ulang parent. `cargo bench -p tessel-core` dieksekusi parent (release): greedy 16³ `239µs` (24 verts/12 tris), 32³ `2.39ms`, triad prosedural x100 `156µs`. `fmt`/`clippy`/`test` tidak diulang (lolos di v1, tak ada perubahan kode sejak itu).

## Ringkasan verdict per area

- supply-chain & secrets-at-rest — VERIFIED + CONTRADICTED (konfirmasi). `cargo audit` 0 vuln; duplikat hanya `miniz_oxide`/`base64` (TLS/flate2/zip single-version); kunci API keyring-only + Debug redact + log higienis; token 0o600 (unix). Token MCP dialog plaintext terkonfirmasi byte-level — gap tetap terbuka.
- shaders & perf — VERIFIED + UNKNOWN + PARTIAL. 7 file WGSL nyata di `./assets/shaders/` via `include_str!`; semua layout vertex/uniform cocok. Kombinasi sampler butuh smoke GPU. Bench hanya cakup greedy solid + triad.
- spec parity & deep-read — CONTRADICTED + PARTIAL + 5x VERIFIED. Spec vs implementasi drift; recovery spec absen sebagian; lima UNKNOWN v1 tertutup (containment, flip piksel, winding, hop-cap, tail test); ZIP mtime tetap PARTIAL.

## Temuan utama (aksi)

1. Putuskan drift spec: migrasi ke split-files (palette/animations/data-bin Zstd + manifest penuh) atau nyatakan spec stale. (spec:7-53 vs `project.rs:13-55`)
2. Masking token di dialog + redaksi snippet/clipboard; samakan dengan perlakuan API-key `password(true)`. (`mcp_dialog.rs:149-167,232-244,298-332`)
3. Smoke `create_render_pipeline` di hardware untuk kombinasi sampler NonFiltering + `textureSample`. (`mesh_pass.rs:176-191`, `pixel_pass.rs:106-133` vs `mesh_3d.wgsl:29,107,129`)
4. Perluas bench: flood/box/ellipsoid fill, re-mesh export, volume sparse/checker; pindahkan `.expect()` bench ke pola aman. (`perf_budget.rs`, `voxel/ops.rs:43,85`, `lowpoly.rs:179`)
5. Uji byte-stability ZIP dua-tulis; implementasikan autosave/banner/migrasi spec §3 atau coret dari spec. (`project.rs:40`, spec:47-53)
6. Tonton `ttf-parser` unmaintained (permukaan parsing font via rantai egui); dedupe `miniz_oxide`/`base64` bila murah.

## Evidence pointer

- Audit: `cargo audit` (1568 advisories, 473 deps, RUSTSEC-2024-0436/-2026-0192/-0370/-0371/-0372); `Cargo.lock` dup scan (rustls 0.23.46 single, miniz_oxide 0.8.9+0.9.1, base64 0.22.1+0.23.1).
- Secret: `settings.rs:73-81,139-146,227-256`, `direct/mod.rs:59-75,237-290`, `settings_dialog.rs:116-125,176-181`, `inspector.rs:1038-1043`, `mcp_dialog.rs:71-128,149-167,232-244,298-332` (label `"Bearer Token:"` terverifikasi byte-level, nol `redact`).
- Shader: `./assets/shaders/` 7 file; `include_str!` di `mesh_pass.rs:8-10`, `grid_pass.rs:5`, `overlay_pass.rs:11`, `shadow_pass.rs:6`, `pixel_pass.rs:4`; `vertex.rs:6-52`; layout `mesh_pass.rs:163-240,295-325,351-459`; uniform write `mesh_pass.rs:694-707`, `camera.rs:169-174`.
- Spec: `file-format-spec.md:1-53` vs `project.rs:13-87,90-125`; `vox.rs:23-35,108-116`; `mesher.rs:1-284` (winding `:184-204`, AO `:221-245`, test `:251-284`); `voxel/ops.rs:127-147,282-291` via `bus.rs:1002`; `gltf.rs:23-40,61-79,149-187,1304-1351,1706-1714,2288-2552`; `lib.rs:112-180,252-271`; `mesh_io.rs:32-37`; zip 9.8.2 (`Cargo.toml:39`).
- Bench: `perf_budget.rs:1-80`; hot-path tak terukur: `pixel/ops.rs:97`, `voxel/ops.rs:43,85`, `lowpoly.rs:179`, `gltf.rs:76,112,164,233,1332,2105`, `skin.rs:359`.

## Asumsi & risiko sisa

Klaim perilaku dari body dibaca + bench/audit dieksekusi; tanpa validator glTF independen, tanpa runs GPU, tanpa uji byte-stability ZIP, tanpa reproduksi depth>16. Risiko berurutan: (1) putusan spec; (2) masking token; (3) smoke GPU + stabilitas ZIP + bench yang diperluas. Omitted: backend keyring, zeroization memori, verifikasi TLS/proxy, probing permission on-disk, re-audit scope v1.
