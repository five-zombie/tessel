# Master Product Requirements Document (PRD) — Tessel

## 1. Ringkasan Produk
**Tessel** adalah aplikasi desktop lintas platform (Linux, Windows, macOS) berbasis Rust untuk membuat aset **Pixel, Voxel, Low-Poly, dan Karakter 3D** dengan alur kerja yang sederhana namun berkelas studio, dukungan export produksi (`.glb` dan format 2D/3D lainnya), serta kolaborasi langsung dengan **AI (Direct AI & MCP)**.

---

## 2. Masalah yang Diselesaikan
1. **Fragmentasi Tool**: Kreator game indie dan desainer aset sering harus berpindah antara Aseprite (pixel), MagicaVoxel (voxel), dan Blender (low-poly + rigging + export `.glb`).
2. **Kurva Belajar Terlalu Curam**: Software 3D penuh fitur membingungkan pengguna yang hanya ingin membuat karakter bergaya *stylized* (pixel/voxel/low-poly) dengan cepat.
3. **Workflow AI yang Terputus**: Generator AI saat ini menghasilkan gambar/mesh mentah yang sulit diedit; belum ada editor native yang bisa dikendalikan AI secara presisi dan *undoable* lewat prompt langsung maupun MCP.

---

## 3. Target Pengguna
- **Indie Game Developer**: Membutuhkan aset karakter & prop siap pakai (`.glb`, sprite sheet) untuk Godot, Unity, Unreal, atau Three.js.
- **Pixel / Voxel / Low-Poly Artist**: Menginginkan editor ringan dengan tampilan bersih dan konversi mulus antar gaya.
- **AI-Assisted Creator & Technical Artist**: Menggunakan agent AI (Claude, Gemini, IDE agent via MCP) untuk mempercepat prototyping aset 3D/2D.

---

## 4. Kebutuhan Fungsional Utama

### 4.1 Studio UI (Keren tapi Simple)
- Layout *canvas-first* dengan mode switcher tunggal di top bar (`Pixel` | `Voxel` | `Low-Poly` | `Character`).
- Panel kontekstual: hanya menampilkan tool yang relevan dengan mode aktif.
- Tema gelap modern (*dark studio*), shortcut intuitif, dan *Command Palette* (`Ctrl/Cmd + K`).

### 4.2 Empat Mode Kreatif Terintegrasi
- **Pixel Mode**: Kanvas 2D berbasis layer, palet, symmetry, brush/fill/line/rect, animasi frame-by-frame + onion skinning.
- **Voxel Mode**: Add/erase/paint/extrude/box/mirror voxel, palet material, dan konversi **Pixel → Voxel**.
- **Low-Poly Mode**: Editing vertex/edge/face esensial (extrude, inset, bevel, merge, transform gizmo), flat shading, dan konversi **Voxel → Low-Poly** (greedy mesh / decimation).
- **Character Mode**: Perakitan karakter modular, auto-rigging skeleton standar, skin binding sederhana, serta pose & animasi dasar (*idle, walk, run*).

### 4.3 Export Pipeline
- **3D**: `.glb` (utama, lengkap dengan material, tekstur, skeleton, animasi), `.gltf`, `.obj`, `.stl`, `.vox`.
- **2D**: `.png` (single & sprite sheet), `.gif`, metadata animasi `.json`.
- Preset export sekali klik (Godot, Unity, Unreal, Web/Three.js, 3D Print).

### 4.4 Integrasi AI (Direct & MCP)
- **Direct AI**: Panel chat/prompt di dalam aplikasi yang dapat dihubungkan ke provider cloud (OpenAI, Gemini, Claude) atau lokal (Ollama) via BYOK (Bring Your Own Key).
- **MCP Server**: Mengekspos tool standar MCP untuk membaca scene, mengedit pixel/voxel/mesh/karakter, mengatur palet, dan menjalankan export.
- **Keamanan & Kontrol**: Semua aksi AI dibungkus dalam satu transaksi Undo/Redo dan dipratinjau *real-time* di viewport.

---

## 5. Kebutuhan Non-Fungsional
- **Performa**: Viewport minimal 60 FPS pada model hingga 250.000 voxel atau 50.000 triangle di GPU kelas menengah.
- **Startup & Footprint**: Startup < 1 detik, penggunaan RAM idle < 150 MB.
- **Portabilitas**: Perilaku identik di Linux, Windows, dan macOS tanpa runtime eksternal (no Electron/Node/Python required).
- **Reliabilitas**: Auto-save berkala, format file `.tessel` yang terverifikasi, dan zero panic pada input invalid dari UI maupun MCP.

---

## 6. Batasan Ruang Lingkup (Non-Goals v1)
- Tidak menyertakan *high-poly digital sculpting* (seperti ZBrush).
- Tidak menyertakan *photorealistic path-traced rendering* atau simulasi fisika kompleks (cloth/fluid).
- Tidak menyertakan sistem *node-based shader graph* yang rumit.
