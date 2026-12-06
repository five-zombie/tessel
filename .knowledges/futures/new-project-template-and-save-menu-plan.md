# New Project Mode Selector & Save / Save As Menu

Status: DONE (2026-11-27)
Tanggal: 2026-11-27

Dokumen ini mencatat spesifikasi fitur baru yang diminta user untuk alur **New Project** dan **Save / Save As** pada `tessel-app`.

---

## 1. Kebutuhan Fitur

### A. New Project — Pilihan Jenis Project (Pixel, Voxel, Low-Poly)
- Saat ini tombol `New project` ([top_bar.rs:44-46](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs#L44-L46)), shortcut `Ctrl+N`, dan Command Palette `New Project` membuka modal konfirmasi sederhana ([app.rs:1072-1111](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L1072-L1111)) yang langsung me-reset scene menjadi `SceneState::new()` ([app.rs:1477-1485](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L1477-L1485)).
- **Perilaku baru yang diinginkan:**
  - Modal **New Project** menyediakan pilihan jenis project awal:
    1. **Pixel** (membuat `PixelCanvas` awal + set `AppMode::Pixel`)
    2. **Voxel** (membuat `VoxelVolume` awal + set `AppMode::Voxel`)
    3. **Low-Poly** (membuat scene / mesh Low-Poly awal + set `AppMode::LowPoly`)
  - Tetap mempertahankan peringatan apabila scene saat ini memiliki *unsaved changes*.

### B. Save — Menu Pilihan `Save` dan `Save As`
- Saat ini tombol `Save project` ([top_bar.rs:50-52](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs#L50-L52)) hanya memicu satu flag `actions.save_project = true`: jika `project_files.current_path` sudah ada maka langsung menimpa file tersebut, dan hanya membuka file dialog jika `current_path == None`.
- **Perilaku baru yang diinginkan:**
  - Klik ikon/tombol **Save** di Top Bar memunculkan menu dropdown berisi dua pilihan:
    1. **Save** (`Ctrl+S`): menyimpan langsung ke `current_path` jika sudah ada, atau membuka dialog Save jika file baru.
    2. **Save As...** (`Ctrl+Shift+S`): selalu membuka native OS file dialog (`rfd::FileDialog::new().save_file()`) untuk menyimpan ke path/nama file `.tessel` baru dan memperbarui `project_files.current_path`.

---

## 2. Titik Integrasi Kode

- Top Bar UI & actions: [top_bar.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs#L7-L61)
- Modal New Project, dispatch `save_project` / `save_as`, dan reset `SceneState`: [app.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L1068-L1111), [app.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L1435-L1485)
- State path file project: [project_files.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/project_files.rs#L11-L120)
- Command Palette & shortcuts: [command_palette.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/command_palette.rs), [input.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/input.rs)
