# v4.6 Plan — Headless CLI Batch Runner (`tessel batch`)

**Status:** `COMPLETED` (2026-11-25)

## 1. Latar Belakang
Sesuai urutan prioritas nilai-per-biaya pada [`texturing-interop-strategy.md`](./texturing-interop-strategy.md), item #5 (penutup backlog pasca-v4.1) adalah **CLI Batch Headless** (`open → batch → save/export`) untuk otomasi build aset di CI atau skrip lokal tanpa membuka jendela GUI.

## 2. Rencana Implementasi

### A. Headless Batch Engine (`crates/tessel-ai/src/batch.rs`)
- `BatchOperation { tool: String, args: Value }`
- `BatchConfig { open_path, export_dir, save_path, export_filename, export_preset, operations }`
- `BatchReport { ok, opened, operations_executed, results, saved, exported }`
- `parse_batch_script(&str)`: menerima format array JSON `[ { "tool", "args" }, ... ]` maupun objek `{ "operations": [ ... ] }`.
- `run_batch(&BatchConfig)`:
  1. Memuat `.tessel` via `load_tessel_project` bila `open_path` diisi, atau membuat `SceneState::new()`.
  2. Menjalankan setiap operasi secara sekuensial melalui `execute_tool_call` (Command Bus & MCP translator yang sama).
  3. Menyimpan `.tessel` secara atomik via `save_tessel_project_atomic` bila `save_path` diisi.
  4. Mengekspor aset via `export_scene_to_dir` (`.glb`, `.obj`, `.stl`, `.vox`, `.png`, `.gif`) dalam sandbox `export_dir` bila `export_filename` diisi.

### B. CLI Subcommand (`crates/tessel-app/src/main.rs`)
- Subcommand **`tessel batch`** dengan flag:
  - `--open <path.tessel>`
  - `--script <ops.json|->` (file JSON atau `-` untuk stdin; opsional agar konversi/ekspor langsung tetap jalan)
  - `--export-dir <dir>` (default `./exports`)
  - `--save <out.tessel>`
  - `--export <filename>`
  - `--preset <godot4|unity|unreal|threejs|print3d>` (default `godot4`)
  - `--help` / `-h`
- Mencetak `BatchReport` dalam JSON ke stdout; keluar dengan kode `1` dan pesan error di stderr jika gagal.

## 3. Verifikasi
- Unit test `tessel-ai`: parsing array & object wrapper, pipeline penuh `open → batch → save → export .glb`, dan penolakan ekstensi/path traversal.
- Unit test `tessel-app`: parsing argumen `tessel batch`.
- Quality Gate penuh: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
