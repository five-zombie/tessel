# Detail Plan — Studio UI

## 1. Implementasi Teknis (`tessel-app` + `tessel-render`)
- **Integrasi `egui` + `wgpu`**:
  - Viewport 3D/2D dirender ke `wgpu::Texture` offscreen berukuran dinamis sesuai `egui::Ui::available_size()`.
  - Texture didaftarkan ke `egui_wgpu::Renderer` sehingga panel `egui` dapat menampilkan viewport tanpa menyalin buffer ke CPU.
  - Resize tekstur hanya dipicu jika dimensi fisik berubah (debounced per frame).
- **Theme System (`ui/theme.rs`)**:
  - Palet warna studio: Background `#121418`, Surface `#1B1E24`, Elevated `#242832`, Border `#2E3340`, Accent `#4F8CFF` (atau cyan/violet halus).
  - Corner radius konsisten (`6px` panel, `4px` tombol), spacing grid `4px`.
- **Input Routing**:
  - Jika pointer berada di atas panel `egui` (`ctx.wants_pointer_input()`), event mouse tidak diteruskan ke kamera/tool viewport.
  - Shortcut keyboard global dinonaktifkan otomatis saat pengguna sedang mengetik di `TextEdit` (`ctx.wants_keyboard_input()`).

## 2. Komponen UI Utama
- `ui/top_bar.rs`: Mode switcher, breadcrumb nama project, indikator MCP live (hijau/abu), tombol quick export.
- `ui/toolbar.rs`: Render tool list berdasarkan `AppMode` aktif.
- `ui/inspector.rs`: Scene tree/layers, palette grid (drag-to-reorder, color picker HSV/Hex), material slider (`roughness`, `metallic`, `emissive`).
- `ui/command_palette.rs`: Fuzzy search atas seluruh registered actions (`ActionId`) untuk akses cepat via keyboard.
- `ui/timeline.rs`: Scrubbing bar, play/pause, FPS control, onion-skin toggle, keyframe diamond markers.

## 3. Pengujian & Verifikasi
- Uji manual pada DPI 1x dan 2x (HiDPI) di Linux/Windows/macOS.
- Uji state input isolation: mengetik di panel AI tidak boleh memicu shortcut tool viewport.
