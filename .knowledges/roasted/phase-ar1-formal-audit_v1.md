# Audit: Fase AR1 — Formal Audit Closure (au-001–au-003, au-005–au-028)

- **Audit Date**: `2026-12-08`
- **Plan Ref**: `.knowledges/roadmap/post-v5-9-audit-remaining-closure-and-enhancements-plan.md` (`AR1`)
- **Severity**: `P1` (terdapat temuan `PARTIAL` keamanan/integritas pada converter legacy v1/v2 `au-003` yang diteruskan ke `AR2`, serta temuan minor `P2`/`P3` pada `au-013`, `au-019`, dan `au-020`)
- **Class**: `BUG` | `VULN` | `DEBT`

---

## 1. Scope

- **Inspected**:
  - `crates/tessel-core/src` (`Cargo.toml`, `command/bus/mod.rs`, `command/bus/revert.rs`, `command/journal.rs`, `command/history.rs`, `command/tessel_change.rs`)
  - `crates/tessel-io/src` (`lib.rs`, `project.rs`, `bundle/codec.rs`, `bundle/converter.rs`, `gltf/writer.rs`, `gltf/collect.rs`, `gltf/optimize.rs`, `gltf/helpers.rs`, `gltf/quantize.rs`, `gltf/cache.rs`)
  - `crates/tessel-render/src` (`arena.rs`, `viewport.rs`, `ssao_pass.rs`, `decal_pass.rs`, `static_batch.rs`, `post_process_pass.rs`)
  - `crates/tessel-app/src` (`app.rs`, `mcp_render_worker.rs`, `tabs.rs`, `ui/inspector.rs`)
  - `crates/tessel-ai/src` (`translator/guards.rs`, `translator/mod.rs`, `translator/scene.rs`, `translator/tessel_change.rs`, `mcp/http.rs`, `mcp/mod.rs`)
  - Verification gates seluruh workspace (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -- --test-threads=1`, `cargo tree -p tessel-core --depth 1`, `knl-view sources sync`).
- **Out of scope**:
  - Perbaikan kode produksi (AR1 berstatus `crates_touched: 0 (docs)`; perbaikan `au-003` ditugaskan ke Fase `AR2`).
  - Entri audit yang belum masuk cakupan AR1: `au-029`–`au-035` (`SO1`–`SO3`, `UX1`–`UX4`, `UL1`–`UL4`).
  - Browser/visual/Blender delivery skills (`OUT_OF_SCOPE`: Tessel adalah aplikasi desktop Pure Rust, bukan web/Blender deliverable).

---

## 2. Evidence Ledger

| Claim | Evidence | Status | Validation |
|---|---|---|---|
| Zero `unwrap()`/`expect()` di kode produksi 5 crate | Scan `grep -rn "\.unwrap()\|\.expect("` + brace-depth `#[cfg(test)]` scanner: 0 hit di luar `#[cfg(test)]` / `tests.rs` / `tests/` (`tessel-core` & `tessel-io`: 1.890 hit semuanya di test; `tessel-render`/`tessel-app`/`tessel-ai`: semua hit di `#[cfg(test)]` / `translator/tests.rs`) | `VERIFIED_IN_SCOPE` | Ulangi grep + verifikasi modul test |
| `tessel-core` tetap headless | `crates/tessel-core/Cargo.toml:7-10` & `cargo tree -p tessel-core --depth 1`: hanya `glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21` | `VERIFIED_IN_SCOPE` | `cargo tree -p tessel-core --depth 1` |
| Determinisme glTF (`BTreeMap`/`BTreeSet`) | `crates/tessel-io/Cargo.toml:35` (`serde_json` tanpa `preserve_order`), `gltf/writer.rs`, `optimize.rs`, `collect.rs` memakai `BTreeMap`/`BTreeSet` untuk seluruh traversal & output | `VERIFIED_IN_SCOPE` | Inspeksi `crates/tessel-io/src/gltf/` |
| Command Bus Undo/Redo & `DeltaJournal` atomik | `command/bus/mod.rs:1309-1523`, `revert.rs:49-1036`, `journal.rs:12-78`, `history.rs:125-272` | `VERIFIED_IN_SCOPE` | Inspeksi + `tessel-core` 225/225 tests |
| Converter v1/v2 aman terhadap symlink, ZIP traversal, & flattening (`au-003`) | `bundle/converter.rs:89-126,256-368,401-471`, `bundle/codec.rs:307-349`, `project.rs:71-72,346-383`, `lib.rs:785-844` | `PARTIAL` | Lihat Section 3 (diteruskan ke AR2) |
| Guard `ViewRendererReadOnly`, batas `tessel_change`, & `-32001` `TIMEOUT` | `guards.rs:14-96`, `translator/mod.rs:147`, `tessel_change.rs:25-68,140-239,327-330`, `mcp/http.rs:14-16,405-455,523-548`; pengecualian minor di `scene.rs:838-869` & `app.rs:922-935` | `PARTIAL` | Lihat Section 3 |
| Buffer reuse `arena.rs`, rebuild budget `<= 32 ref/frame`, & bypass `draft_mode`/`structural_clay_only` | `arena.rs:38-178,273-412`, `viewport.rs:875,1075-1077,1287-1297,3414-3815,4011-4298`, `ssao_pass.rs:239-263,584-710`, `decal_pass.rs:274-551` | `PARTIAL` | Lihat Section 3 |
| `OutlinerRowCache` & virtual scrolling (`au-010`) | `ui/inspector.rs:211-247,1345-1351,2059-2140,2688-2716` + unit tests `mf5b_*` | `VERIFIED_IN_SCOPE` | `cargo test -p tessel-app` |

---

## 3. Findings

### 3.1 `application-security-and-isolation` & `data-integrity-and-lifecycle` — Converter Legacy `.tessel` v1/v2 (`au-003`)
- **Severity**: `P1` | **Class**: `VULN` / `BUG` | **Status**: `PARTIAL` (target perbaikan: **Fase AR2**)
- **Temuan**:
  1. **Dangling `.bak` symlink (`crates/tessel-io/src/bundle/converter.rs:106-126`)**: `allocate_backup_path` memeriksa `!candidate.exists()` yang mengikuti symlink. Jika `<source>.bak` berupa *dangling symlink*, `exists()` bernilai `false` sehingga `.bak` tetap dipilih dan gagal saat `write_file_bytes_atomic` (`converter.rs:447`, `lib.rs:809-814`) alih-alih maju ke `.bak.1`. Selain itu, `convert_legacy_tessel` membaca ulang `source_path` di `converter.rs:401` setelah `detect_legacy_zip_archive` (`codec.rs:328`) tanpa cek ulang `symlink_metadata`/batas ukuran (*narrow TOCTOU*).
  2. **Validasi payload legacy (`converter.rs:89-104`, `project.rs:350-353`)**: `extract_legacy_thumbnail` belum memvalidasi magic bytes/dimensi PNG sebelum dikirim ke `save_modular_bundle`, dan `decode_tessel_project` memotong `manifest.json` di `64 KiB` dengan `.take()` alih-alih menolak payload berlebih dengan `PayloadTooLarge`.
  3. **Urutan flattening mixed-scene (`converter.rs:256-368`)**: `group_ids` (`292-328`) diiterasi dalam urutan `NodeId` naik (bukan bottom-up topologis), sehingga parent `Group` ber-`NodeId` lebih rendah yang hanya membungkus child `Group` ber-`NodeId` lebih tinggi masuk ke `rig_or_light_bucket` dan meninggalkan grup kosong di bucket yang salah. Detachment lintas-bucket (`331-345`) juga mengiterasi `all_ids` berdasarkan `NodeId` (bukan top-down parent-chain), sehingga rantai `A -> B -> C` dengan `NodeId(C) < NodeId(B)` kehilangan transform ancestor `A`.
  4. **Penghapusan file sebelum konfirmasi tulis (`converter.rs:453-471`)**: Saat `auto_split_in_place` aktif, `fs::remove_file(source_path)?` (`457`) dieksekusi sebelum `save_modular_bundle(&effective_output, ...)` (`471`).

### 3.2 `business-logic-and-input-validation` — `scene_batch(dry_run: true)` di `View Renderer` (`au-013`)
- **Severity**: `P2` | **Class**: `BUG` | **Status**: `PARTIAL`
- **Temuan**: Pada `crates/tessel-ai/src/translator/scene.rs:838-869`, saat `dry_run: true`, sub-command `is_disk_write_tool(sub_name)` di-short-circuit oleh `validate_dry_run_disk_write` dan `continue` tanpa memanggil `enforce_view_renderer_guard`. Akibatnya, tool disk-write yang tidak di-allowlist di `View Renderer` (`workspace_mkdir`, `workspace_move_file`, `mesh_bake_maps`, `mesh_bake_vat`) tidak ditolak dengan `ViewRendererReadOnly` saat `scene_batch(dry_run: true)` (berbeda dengan `tessel_change.rs:211-221` yang mengecek `View Renderer` terlebih dahulu).

### 3.3 `api-contracts-and-integrations` — Konsistensi Field Amplop `TIMEOUT` di `tessel-app` (`au-019`)
- **Severity**: `P3` | **Class**: `DEBT` | **Status**: `PARTIAL`
- **Temuan**: `crates/tessel-app/src/app.rs:922-935` memancarkan error JSON-RPC `-32001` `"TIMEOUT"`, namun objek `data` tidak menyertakan field `timeout_secs` dan `timeout_ms` sebagaimana yang ada di `crates/tessel-ai/src/mcp/http.rs:523-548`, `crates/tessel-ai/src/mcp/mod.rs:851-869`, dan `crates/tessel-app/src/mcp_render_worker.rs:145-154`.

### 3.4 `performance-and-resource-efficiency` — Decal Pass saat `draft_mode` (`au-020`)
- **Severity**: `P3` | **Class**: `PERF` | **Status**: `PARTIAL`
- **Temuan**: Pada `crates/tessel-render/src/viewport.rs:4117-4126`, `active_decals` memeriksa `!structural_clay_only`, namun tidak memeriksa `!draft_mode`. Jika scene memiliki decal aktif dan `draft_mode` menyala, depth prepass dan `DecalPass` tetap dieksekusi (selain alokasi CPU per-frame `Vec::with_capacity(count)` di `decal_pass.rs:526` saat `count > 0`).

---

## 4. Validation Performed

- `cargo fmt --check`: **PASS** (exit 0)
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (exit 0, 0 warnings)
- `cargo test --workspace -- --test-threads=1`: **PASS** (**657/657** passed — `tessel-ai`: 130, `tessel-app`: 145, `tessel-core`: 225, `tessel-io`: 76, `tessel-render`: 81)
- `cargo tree -p tessel-core --depth 1`: **PASS** (`glam v0.29.3`, `serde v1.0.229`, `thiserror v2.0.21`)
- `knl-view sources sync`: **PASS** (`75049 files, 4146 symbols, 10697 edges`)

---

## 5. Assumptions and Remaining Risks

- Seluruh temuan pada Section 3 belum diperbaiki karena cakupan **AR1** hanya audit dan kalibrasi dokumentasi (`crates_touched: 0`).
- Temuan `au-003` akan ditangani di **Fase AR2** (`post-v5-9-audit-remaining-closure-and-enhancements-plan.md`); temuan minor `au-013`, `au-019`, dan `au-020` dicatat agar dapat ditindaklanjuti pada fase implementasi terkait (`AR3`/`AR5` atau patch terpisah).
- Entri `au-029`–`au-035` masih berstatus `0` (belum diaudit formal).
