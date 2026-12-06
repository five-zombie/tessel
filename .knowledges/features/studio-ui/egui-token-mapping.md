# Design-to-`egui` Token Mapping (`Tactile Precision Studio`)

Dokumen ini memetakan token desain dari [`DESIGN.md`](../../design/tactile_precision_studio/DESIGN.md) secara 1-ke-1 ke `egui::Visuals`, `egui::Style`, dan `FontDefinitions` di `tessel-app/src/ui/theme.rs` agar tampilan aplikasi desktop Rust identik dengan referensi `screen.png`.

---

## 1. Pemetaan Warna (`Color32::from_rgb`)

| Token `DESIGN.md` | Hex | Target `egui` | Peran di Tessel |
| --- | --- | --- | --- |
| `surface-container-lowest` | `#0B0E14` | Viewport clear color (`wgpu::Color`) & input well | Latar belakang viewport 3D/2D paling dalam |
| `surface` / `background` | `#101319` | `visuals.extreme_bg_color` | Base surround window & status strip |
| `surface-container-low` | `#191C22` | `visuals.panel_fill` | Panel Top Bar, Left Toolbar, Right Inspector |
| `surface-container` | `#1D2026` | `visuals.window_fill` / `faint_bg_color` | Modal, popover, Command Palette, Timeline drawer |
| `surface-container-high` | `#272A30` | `widgets.inactive.weak_bg_fill` | Tombol idle, tab non-aktif, track slider |
| `surface-container-highest` | `#32353B` | `widgets.hovered.bg_fill` | Hover state tombol & item daftar |
| `on-surface` | `#E1E2EB` | `visuals.override_text_color` | Teks primer & ikon aktif (kontras > 12:1) |
| `on-surface-variant` | `#DAC2B2` | Secondary label color | Sub-label, hint shortcut, metadata |
| `outline-variant` | `#544338` | `widgets.noninteractive.bg_stroke` (`1.0px`) | Garis pemisah tipis antar panel & border input |
| `primary-container` | `#E58A3C` | `visuals.selection.bg_fill` / Primary CTA fill | Aksen fungsional tunggal: tombol **Export .glb**, tool aktif, focus ring |
| `primary` | `#FFB780` | `visuals.hyperlink_color` / Active focus stroke | Highlight teks/border fokus keyboard |
| `on-primary` | `#4E2600` | Teks di atas tombol `primary-container` | Kontras tinggi di atas tombol oranye |
| `error` | `#FFB4AB` | `visuals.error_fg_color` | Pesan error validasi & kegagalan export/MCP |

> **Aturan Anti-Slop**: Aksen `#E58A3C` hanya dipakai untuk **tool aktif, seleksi, focus ring, dan tombol aksi primer**. Dilarang memberi glow, gradient, atau shadow besar pada panel struktural.

---

## 2. Tipografi & Bundling Font (`assets/fonts/`)
- **UI Sans (`FontFamily::Proportional`)**: `Space Grotesk` (Regular `400`, Medium `500`, SemiBold `600`) dibundel via `include_bytes!` di `tessel-app` agar identik di Linux, Windows, dan macOS.
- **Numeric / Coordinate (`FontFamily::Monospace`)**: Font tabular monospace ringan (mis. `JetBrains Mono` / `IBM Plex Mono` Regular) **khusus** untuk angka koordinat, dimensi voxel, FPS, dan shortcut keycap.
- **Skala Ukuran (`TextStyle`)**:
  - `Heading`: `15.0px` (SemiBold) — Judul modal & section utama.
  - `Body`: `12.5px` (Regular) — Label panel, tombol, dan outliner.
  - `Small`: `11.0px` (Regular) — Status strip bawah & caption.
  - `Monospace`: `11.5px` — Input angka transform (`X`, `Y`, `Z`), ukuran kanvas, dan keybind badge.

---

## 3. Spacing, Radius & Stroke (`egui::Style`)
- **Corner Radius**:
  - Panel utama & separator: `0.0px` (tajam menyatu dengan tepi window).
  - Tombol, input, tab, keycap: `4.0px` (`CornerRadius::same(4)`).
  - Modal / Command Palette / Popover: `6.0px` (`CornerRadius::same(6)`).
- **Spacing**:
  - `item_spacing = vec2(6.0, 6.0)`
  - `button_padding = vec2(8.0, 4.0)`
  - `window_margin = Margin::same(10)`
- **Elevation**:
  - Panel docked: `Shadow::NONE` + `1.0px` border `#544338` (alpha 45%).
  - Modal / Command Palette: `1` shadow halus terkendali untuk memisahkan layer dialog dari viewport.
