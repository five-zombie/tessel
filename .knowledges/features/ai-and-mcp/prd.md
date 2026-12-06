# PRD — AI & MCP Integration

## 1. Tujuan
Menjadikan AI sebagai rekan kerja langsung di dalam Tessel melalui dua jalur yang terpadu:
1. **Direct AI**: Asisten AI bawaan di dalam aplikasi untuk generasi dan pengeditan aset via bahasa natural.
2. **MCP Server**: Antarmuka *Model Context Protocol* lokal agar agent AI eksternal (Claude Desktop, IDE coding agent, skrip otomasi) dapat membaca dan mengendalikan Tessel secara *live*.

## 2. Kebutuhan Fungsional

### 2.1 Direct AI (Built-in Panel)
- Konfigurasi provider fleksibel (**BYOK**): OpenAI, Gemini, Anthropic Claude, dan endpoint lokal kompatibel OpenAI (seperti Ollama).
- Mendukung prompt kontekstual atas scene yang sedang terbuka (contoh: *"Buatkan ksatria voxel tinggi 24 blok"*, *"Ganti warna armor jadi emas gelap"*, *"Export ke .glb"*).
- Menampilkan ringkasan tool calls yang dijalankan AI, progres streaming, dan tombol **Undo AI Step** 1-klik.

### 2.2 MCP Server
- **Transport**:
  - `stdio` (untuk mode headless / spawned oleh MCP client seperti Claude Desktop atau IDE).
  - Local HTTP/SSE (`127.0.0.1:<port>`, opt-in dengan bearer token lokal) untuk mengendalikan instance GUI Tessel yang sedang berjalan.
- **Resources (Read-Only)**:
  - `tessel://scene/summary` — Struktur node, mode aktif, jumlah voxel/triangle, dan daftar animasi.
  - `tessel://palette/current` — Daftar warna palet aktif (index, hex, properti material).
  - `tessel://viewport/preview` — Snapshot PNG base64 viewport saat ini agar AI multimodal dapat melihat hasil visualnya.
- **Tools (Mutasi via Command Bus)**:
  - `scene_set_mode`, `scene_create_node`, `scene_delete_node`
  - `palette_set_colors`
  - `pixel_draw_batch`, `pixel_convert_to_voxel`
  - `voxel_set_batch`, `voxel_fill_box`, `voxel_clear_box`, `voxel_convert_to_lowpoly`
  - `mesh_create_primitive`, `mesh_extrude_faces`, `mesh_transform`
  - `character_apply_rig_template`, `character_set_pose`
  - `project_export` (mengekspor `.glb`, `.obj`, `.png`, dll. ke path tujuan dalam direktori kerja yang diizinkan)
  - `history_undo`, `history_redo`

## 3. Keamanan & Batasan
- **Single-Transaction Undo**: 1 giliran aksi AI dibungkus menjadi 1 `Command::Transaction`, sehingga selalu aman di-undo.
- **Bounds & Quota Guard**: Batas ukuran operasi per panggilan (mis. maks 50.000 voxel per batch) agar AI tidak menyebabkan OOM atau freeze.
- **Path Sandbox untuk Export**: MCP `project_export` hanya boleh menulis ke folder yang diizinkan pengguna (*allowed export directory*) untuk mencegah penulisan file arbitrer di OS.
- **API Key Hygiene**: Kunci API Direct AI disimpan aman di keyring OS (atau config lokal terproteksi) dan tidak pernah ditulis ke file `.tessel` atau log.
