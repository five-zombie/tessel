# Cross-Platform Release Engineering & QA Matrix (Post-v5.9 Audit)

Dokumen ini menjadi panduan build, kompatibilitas GPU/OS, packaging, dan verifikasi kualitas sebelum merilis **Tessel v5.9** di **Linux, Windows, dan macOS**.

---

## 1. Matriks Platform & GPU Backend (`wgpu`)

| OS | Target Arsitektur | Display / Windowing | GPU Backend Utama | Fallback | Format Distribusi |
| --- | --- | --- | --- | --- | --- |
| **Linux** | `x86_64-unknown-linux-gnu` | Wayland & X11 (`winit`) | Vulkan | OpenGL (GLES3) / Software (`lavapipe`) | `AppImage`, `.deb` |
| **Windows** | `x86_64-pc-windows-msvc` | Win32 (`winit`) | DirectX 12 | Vulkan / WARP software adapter | `.msi`, Portable `.zip` |
| **macOS** | `aarch64-apple-darwin` & `x86_64-apple-darwin` | Cocoa (`winit`) | Metal | — | Universal `.dmg` (`.app`) |

### Penanganan Kegagalan Inisialisasi GPU
- Jika inisialisasi adapter hardware gagal, aplikasi mencoba `wgpu::Instance::request_adapter` dengan `force_fallback_adapter: true` dan menampilkan banner non-blocking (*"Running in software rendering mode — performance may be reduced"*).
- Jika semua backend gagal, tampilkan dialog error native (`rfd::MessageDialog`) berisi info GPU & OS agar pengguna mudah melapor, bukan crash diam-diam.

---

## 2. Strategi Build & Packaging (CI/CD)
- **GitHub Actions Matrix** (3 runner: `ubuntu-latest`, `windows-latest`, `macos-latest`):
  1. `cargo fmt --check` & `cargo clippy --workspace --all-targets -- -D warnings`.
  2. `cargo test --workspace` (termasuk unit test meshing, undo/redo, MCP JSON-RPC, dan validasi `.glb`).
  3. Build release dengan profile optimal:
     - `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `opt-level = 3`.
  4. Packaging installer per OS dan upload artifact + checksum `SHA256SUMS.txt`.
- **Signing & Trust**:
  - **macOS**: Ad-hoc/Developer ID code signing + notarization untuk menghindari peringatan Gatekeeper.
  - **Windows**: Authenticode signing untuk mencegah false-positive SmartScreen.
  - **Linux**: AppImage portable tanpa dependensi library sistem non-standar (kompilasi di base glibc kompatibel, mis. Ubuntu 22.04 LTS).

---

## 3. Pre-Release QA Checklist (v1.0 Gate)
- [ ] **Startup & Footprint**: Startup cold < 1 detik, RAM idle < 150 MB di ketiga OS.
- [ ] **HiDPI & Multi-Monitor**: Tampilan `egui` & viewport tajam saat dipindah antar layar 100% dan 200% scaling.
- [ ] **Stress Test**: 250.000 voxel (greedy meshed) tetap berjalan ≥ 60 FPS pada GPU kelas menengah.
- [ ] **Export Verification**: File `.glb` karakter beranimasi lolos validasi glTF 2.0 dan ter-render identik di **Godot 4**, **Blender**, dan **Three.js**.
- [ ] **MCP Smoke Test**: Klien eksternal (Claude Desktop / MCP Inspector) berhasil menjalankan `tools/list`, membuat karakter voxel, mengambil `tessel://viewport/preview`, dan men-trigger `project_export` tanpa error.
- [ ] **Crash Recovery Test**: Mematikan proses paksa (`kill -9`) setelah edit → buka ulang aplikasi → sesi pulih 100%.

---

## 4. Kebijakan Dependency Audit (diputuskan 2026-11-24)

- **Vuln beneran = wajib fix.** Contoh: `zip 2.6.1` (6 advisory, kritikal 9.1) → naik ke `9.8.2`; satu test disesuaikan (`file_names()` kini fallible).
- **Warning "unmaintained" boleh di-`ignore` eksplisit per ID di `ci.yml`** (action `audit-check` gagal juga saat ada warning). Syarat: tanpa fix tersedia + tidak reachable dari network + tercatat di sini. Daftar aktif: `RUSTSEC-2024-0436` (`paste` via `metal`, compile-time only), `RUSTSEC-2026-0192` (`ttf-parser` via `ab_glyph→egui`), `RUSTSEC-2026-0370/0371/0372` (`zvariant`/`zbus` via `ashpd→rfd`, D-Bus localhost-only).
- **Jalan keluar tiap crate:** upgrade rantai induk (`egui`, `rfd`, `metal`) bila versi baru sudah lepas; bila lini-nya pensiun total, terima + catat. Jangan hapus `ignore` tanpa pengganti.
- **Jaring pengaman:** cron audit mingguan (`0 3 * * 1`) menangkap advisory baru; toolchain CI = stable terbaru (ingat insiden lint float-fallback 1.100 — samakan toolchain lokal dengan CI).
