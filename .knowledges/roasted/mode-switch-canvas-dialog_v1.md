# Perpindahan Mode Pixel / Voxel / Low-Poly Tanpa Dialog Konfirmasi Canvas Baru

Severity: P2
Class: BUG

Tanggal: 2026-11-27.
Laporan dari user: perpindahan antara mode **Pixel**, **Voxel**, dan **Low-Poly** langsung berpindah tanpa dialog konfirmasi. Seharusnya ketika scene sudah memiliki objek, *fill* pixel/voxel, atau konten lain, wajib muncul dialog dalam **bahasa Inggris** yang menanyakan apakah user ingin membuat canvas baru (beserta nama canvas `<x_name>`).
Lokasi kode:
- Tombol mode di top bar: [top_bar.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs#L63-L74)
- Shortcut keyboard `1`–`4`: [input.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/input.rs#L108-L122) & [input.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/input.rs#L178-L184)
- Command Palette (`Switch Mode: ...`): [command_palette.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/command_palette.rs#L323-L327)
- Eksekusi `Command::SetMode`: [scene_cmd.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/command/bus/scene_cmd.rs#L22-L26)
- Pola modal konfirmasi yang sudah ada (`confirm_new_project`, `confirm_exit`): [app.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L1072-L1162)

---

## 1. Ringkasan

Ketiga jalur perpindahan mode di GUI (Top Bar, shortcut angka `1`/`2`/`3`, dan Command Palette) langsung mengeksekusi `Command::SetMode(target_mode)` tanpa memeriksa apakah scene saat ini sudah memiliki konten aktif (pixel terisi, voxel terisi, atau objek mesh low-poly). User tidak diberi peringatan ataupun dialog berbahasa Inggris untuk memutuskan apakah ingin membuat canvas baru untuk mode tujuan (`<x_name>`) saat berpindah antar mode.

---

## 2. Bukti Kode

1. **Top Bar ([top_bar.rs:63-74](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/top_bar.rs#L63-L74))**:
   - Klik tombol mode langsung memanggil `super::exec_history(ui.ctx(), history, scene, Command::SetMode(mode))`.
2. **Global Shortcuts ([input.rs:178-184](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/input.rs#L178-L184))**:
   - Penekanan `Num1` (Pixel), `Num2` (Voxel), `Num3` (Low-Poly) langsung memanggil `history.execute(scene, Command::SetMode(target_mode))`.
3. **Command Palette ([command_palette.rs:323-327](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/command_palette.rs#L323-L327))**:
   - `PaletteAction::Mode(mode)` langsung memanggil `super::exec_history(ctx, history, scene, Command::SetMode(mode))`.
4. **Command Bus ([scene_cmd.rs:22-26](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/command/bus/scene_cmd.rs#L22-L26))**:
   - `Command::SetMode(mode)` hanya mengganti `scene.active_mode = *mode`.

---

## 3. Dampak

- Saat user sudah menggambar/mengisi pixel, menaruh voxel, atau membuat objek low-poly lalu mengklik mode lain (Pixel ↔ Voxel ↔ Low-Poly), viewport langsung berganti tanpa konfirmasi dan tanpa menawarkan pembuatan canvas baru untuk mode tujuan, sehingga membingungkan dan rentan salah klik.

---

## 4. Rekomendasi Perbaikan (Status: FIXED — 2026-11-27, Plan N3)

1. Tambahkan deteksi konten aktif pada `SceneState` (apakah sudah ada objek mesh, voxel terisi, atau pixel terisi di canvas/scene saat ini).
2. Arahkan ketiga jalur perpindahan mode antar `AppMode::Pixel`, `AppMode::Voxel`, dan `AppMode::LowPoly` (`top_bar.rs`, `input.rs`, `command_palette.rs`) melalui satu *pending mode switch request* di `StudioState` ([app.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs)).
3. Jika scene sudah memiliki konten (objek/fill) dan user berpindah antar Pixel / Voxel / Low-Poly, tampilkan modal dialog **berbahasa Inggris** (mengikuti pola `confirm_new_project` / `confirm_exit` di [app.rs:1072-1162](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L1072-L1162)), misalnya:
   - Judul: `"Switch to <TargetMode> Mode"`
   - Pesan: `"Your current workspace already contains objects or painted content. Would you like to create a new <TargetMode> canvas?"`
   - Input nama canvas (`<x_name>`, dengan default seperti `"Sprite 32x32"`, `"Voxel Volume"`, atau `"Low-Poly Mesh"`).
   - Aksi konfirmasi (`Create New Canvas` / `Switch Only` / `Cancel`) yang tetap mengeksekusi mutasi melalui `Command` bus (`HistoryStack`) agar mendukung Undo/Redo.
4. Tambahkan unit test untuk predikat deteksi konten scene dan routing `pending_mode_switch`.

> **Kalibrasi 2026-11-27 (Project Isolation):** Perpindahan antar mode `Pixel`, `Voxel`, dan `Low-Poly` disempurnakan menjadi **New Empty Project** penuh (`create_project_scene` via `StudioState::replace_scene`, menghapus opsi lama *Switch Only* / *append canvas* karena transfer objek lintas mode sudah ditangani oleh fitur **Convert**). Sementara perpindahan ke/dari mode `Character` melacak `character_origin` sehingga `Voxel ↔ Character` dan `Low-Poly ↔ Character` tetap berada dalam proyek yang sama.
