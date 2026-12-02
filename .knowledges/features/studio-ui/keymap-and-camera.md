# Keyboard Shortcuts, Camera Controls & Input Ergonomics

Dokumen ini mengunci pemetaan input mouse, trackpad, dan keyboard di **Tessel** agar konsisten di Linux, Windows, dan macOS serta tidak pernah bentrok antar mode.

---

## 1. Kontrol Kamera Viewport (3D & 2D)

### Mode 3D (Voxel, Low-Poly, Character)
- **Viewport Interaction Toggle (HUD kanan-atas)**:
  - **Handfree (`ToolIcon::Hand`)**: `LMB Drag` orbit 360°, `Shift + LMB Drag` pan; **seluruh gizmo & manipulasi objek terkunci** agar objek tidak tergeser saat inspeksi.
  - **Select (`ToolIcon::Select`)**: klik mesh/bone untuk memilih objek (ditandai bracket sudut **`[ ]`** + label `[ NodeName ]`), drag gizmo sumbu untuk menggeser objek.
  - **Walk (`ToolIcon::Walk` / `walk_view`)**: Mode eksplorasi kamera FPS/Walk di bidang horizontal XZ. Diaktifkan melalui tombol HUD Viewport **Walk** atau Command Palette **"Toggle Camera Walk Mode"**. Kontrol: `WASD` / `Arrow Keys` untuk berjalan, `Shift` untuk sprint (2.5x kecepatan), `LMB` / `RMB Drag` untuk *look/orbit*, dan `Esc` untuk keluar dari Walk mode.
- **Rentang Jarak Kamera**: `MIN_CAMERA_DISTANCE = 0.25`, `MAX_CAMERA_DISTANCE = 1000.0` (dengan `effective_clip_planes()` adaptif hingga `far = 5000.0`).

| Aksi | Mouse (3-Tombol) | Trackpad (macOS / Laptop) |
| --- | --- | --- |
| **Orbit** | `RMB Drag` (atau `LMB Drag` di mode **Handfree**) | `Two-Finger Drag` atau `Alt + LMB Drag` |
| **Pan** | `MMB Drag` / `Shift + RMB Drag` (atau `LMB Drag` di mode **Pan View**) | `Shift + Two-Finger Drag` atau mode **Pan View** |
| **Zoom** | `Scroll Wheel` | `Pinch` atau `Ctrl/Cmd + Scroll` |
| **Focus Selected / Scene** | `F` | `F` |
| **Reset Camera** | `Shift + F` | `Shift + F` |
| **Snap Camera View** | Tombol HUD Preset (`Iso / Front / Right / Top`) | Tombol HUD Preset |

### Mode 2D (Pixel)
- **Pan**: `Space + LMB Drag` atau `MMB Drag`
- **Zoom (Nearest-Neighbor Crisp)**: `Scroll Wheel` (berpusat di posisi kursor)
- **Reset View (Fit Canvas)**: `0` atau `F`

---

## 2. Shortcut Global (Aktif di Semua Mode)
*(Gunakan `Cmd` di macOS dan `Ctrl` di Linux/Windows — dipetakan via `egui::Modifiers::COMMAND`)*

| Shortcut | Aksi |
| --- | --- |
| `Cmd/Ctrl + K` | Buka / Tutup **Command Palette** (`Up`/`Down` navigasi + `Enter` eksekusi) |
| `Cmd/Ctrl + N` | **New Project** (menampilkan modal konfirmasi sebelum reset scene) |
| `Cmd/Ctrl + O` | Open `.tessel` |
| `Cmd/Ctrl + S` | Save `.tessel` (memperbarui judul jendela OS & status `Unsaved*`) |
| `Cmd/Ctrl + I` | Import 3D Mesh (`.obj` / `.glb`) |
| `Cmd/Ctrl + E` | Buka **Export Dialog** (`.glb`, `.obj`, `.stl`, `.vox`, `.png`, 2D/3D Turntable `.gif`) |
| `Cmd/Ctrl + D` | Duplikasi node terpilih (`Command::DuplicateNode`) |
| `Cmd/Ctrl + Z` | Undo (`HistoryStack::undo`) |
| `Cmd/Ctrl + Shift + Z` / `Cmd/Ctrl + Y` | Redo (`HistoryStack::redo`) |
| `Delete` | Hapus node terpilih |
| `1` / `2` / `3` / `4` | Pindah Mode: `Pixel` / `Voxel` / `Low-Poly` / `Character` |
| `Space` | Play / Pause animasi karakter (di mode `Character`) |
| `ArrowLeft` / `ArrowRight` | Step 1 frame mundur/maju (di mode `Character` & `Pixel`) |
| `Home` | Rewind animasi ke `0.00s` / frame `0` |
| `Escape` | Tutup modal/popover aktif (New Project, Unsaved Changes, Export, Command Palette) |

---

## 3. Shortcut Kontekstual per Mode

| Mode | Shortcut |
| --- | --- |
| **Pixel** | `B` Pencil, `E` Eraser, `G` Bucket Fill, `L` Line, `R` Rect, `I` / `Alt+Click` Eyedropper, `X`/`Y` Symmetry |
| **Voxel** | `P` Place, `E` Erase, `C` Paint, `B` Box Fill, `F` Face Extrude, `I` / `Alt+Click` Eyedropper, `X`/`Y`/`Z` Mirror |
| **Low-Poly** | `G` Move, `R` Rotate, `S` Scale, `E` Extrude Face, `I` Inset, `Ctrl+B` Bevel, `Tab` Switch Vertex/Edge/Face |
| **Character** | `R` Rotate Bone, `G` Move Root/IK, `K` Insert Keyframe, `Alt+R` Reset Bone Pose |

---

## 4. Aturan Isolasi Input (Wajib)
1. **Text Input Priority**: Jika `egui::Context::wants_keyboard_input()` bernilai `true` (misalnya saat mengetik prompt di panel Direct AI, rename node, atau Command Palette), seluruh shortcut huruf tunggal (`B`, `E`, `G`, `1–4`, `Space`) **wajib diblokir** dari viewport.
2. **Pointer Priority**: Jika `egui::Context::wants_pointer_input()` bernilai `true`, klik/scroll di atas panel UI tidak boleh memicu tool atau kamera viewport.
3. **Keyboard-Only Access**: Semua tombol toolbar, tab inspector, dan kontrol dialog wajib dapat dicapai lewat `Tab` / `Shift+Tab` dengan focus ring `#FFB780` yang jelas.
