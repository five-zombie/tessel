# PRD — Studio UI

## 1. Tujuan
Menyediakan antarmuka desktop yang **modern, bersih, cepat, dan mudah dipelajari** tanpa mengorbankan presisi alat kreatif.

## 2. Prinsip Desain
- **Canvas-First**: Minimal 70% area layar adalah viewport interaktif.
- **Contextual Tooling**: Panel dan tombol otomatis menyesuaikan mode (`Pixel`, `Voxel`, `Low-Poly`, `Character`) sehingga tidak ada clutter.
- **Zero Friction**: Aksi umum dapat dicapai dalam 1 klik, shortcut tunggal, atau lewat *Command Palette* (`Ctrl/Cmd + K`).

## 3. Tata Letak Utama
1. **Top Bar (40px)**: Logo/Menu File, Mode Switcher (`Pixel | Voxel | Low-Poly | Character`), Undo/Redo, Status MCP/AI, tombol **Export**.
2. **Left Floating/Slim Toolbar (48px)**: Tool aktif sesuai mode (Pencil/Brush/Extrude/Gizmo/Rig) + toggle Symmetry & Snap.
3. **Center Viewport**: Canvas `wgpu` penuh dengan HUD ringan di pojok (axis gizmo, FPS/poly/voxel count, camera view preset).
4. **Right Inspector (260px, collapsible)**: Tab ringkas untuk *Outliner/Layers*, *Palette & Material*, dan *AI Assistant*.
5. **Bottom Drawer (collapsible)**: Timeline frame/keyframe animasi (hanya muncul penuh saat pengguna membuka animasi).

## 4. Kriteria Penerimaan
- Semua ikon dan tipografi tajam di layar HiDPI / Retina (Linux, Windows, macOS).
- Tidak ada lag input saat resize window atau drag slider properti.
- Tema gelap studio sebagai default dengan kontras teks sesuai standar aksesibilitas (WCAG AA).
