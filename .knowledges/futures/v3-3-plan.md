# v3.3 Plan — OK 9/9: Production Gate, Baked Vector Size, Chained `scene_batch`, Fsync & Perf Bench

**Status**: `DONE` (`cargo fmt`, `clippy` 0 warning, `test` 133/133 PASS, `perf_budget` PASS, `knl-view` synced)

## Checklist
- [x] **1. Bake Vector `size: [sx, sy, sz]` di `mesh_create_primitive` (`tessel-ai/src/translator.rs`)**:
  - Menutup `gaps_v2.md` #2.1: dimensi `[sx, sy, sz]` langsung dibakar ke vertex mesh (clamped `>= MIN_PRIMITIVE_SIZE`), melaporkan `actual_size: [sx, sy, sz]` dan `bounds` aktual.
- [x] **2. Chained Reference Placeholders di `scene_batch` (`tessel-ai/src/translator.rs`, `tools.rs`)**:
  - Menutup `gaps_v2.md` #2.6: `resolve_batch_refs` menyelesaikan `"$N.field"` / `"$N.a.b"` (mis. `"$0.node_id"`, `"$1.bone_ids.P2_Root"`) dari hasil call sebelumnya dalam batch atomik yang sama.
- [x] **3. Crash-Safe Directory `fsync` (`tessel-io/src/project.rs`)**:
  - Tambah `dir.sync_all()` setelah `fs::rename` pada Unix saat menyimpan `.tessel` secara atomik.
- [x] **4. Performance Budget Benchmark & Security CI (`tessel-core/benches/perf_budget.rs`, `.github/workflows/ci.yml`)**:
  - Benchmark `perf_budget`: `greedy_mesh_16x16x16` = **`242.28µs`** (`< 0.5ms`), `greedy_mesh_32x32x32` = **`2.58ms`** (`< 4.0ms`), `procedural_triad_x100` = **`171.6µs`**.
  - Tambah workflow CI + `rustsec/audit-check@v2` terjadwal mingguan.
- [x] **5. Verifikasi & Sinkronisasi**:
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**133 passed, 0 failed**), `cargo bench -p tessel-core --bench perf_budget`, dan `knl-view sources sync`.
