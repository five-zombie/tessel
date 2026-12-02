# User Configuration, Secrets & MCP Client Setup Guide

Dokumen ini menjelaskan lokasi konfigurasi lintas OS, pengelolaan API key Direct AI yang aman, serta panduan cepat menghubungkan **Tessel MCP Server** ke klien AI eksternal.

---

## 1. Direktori Konfigurasi & Cache Lintas OS
Tessel menggunakan crate `directories` agar mengikuti standar masing-masing OS:

| OS | Config Directory (`settings.json`) | Cache / Crash Recovery Directory |
| --- | --- | --- |
| **Linux** | `~/.config/tessel/` | `~/.cache/tessel/recovery/` |
| **Windows** | `%APPDATA%\tessel\` | `%LOCALAPPDATA%\tessel\recovery\` |
| **macOS** | `~/Library/Application Support/tessel/` | `~/Library/Caches/tessel/recovery/` |

### Struktur `settings.json` (Non-Rahasia Saja)
```json
{
  "ai": {
    "provider": "gemini",
    "model": "gemini-2.5-pro",
    "base_url": null
  },
  "mcp": {
    "http_enabled": false,
    "http_port": 38421,
    "allowed_export_dir": "~/TesselExports"
  },
  "editor": {
    "autosave_interval_secs": 60,
    "default_unit_scale": 0.1
  }
}
```

---

## 2. Keamanan API Key & Token MCP
- **Direct AI API Keys** (OpenAI, Gemini, Anthropic) disimpan di **OS Keyring** (Secret Service di Linux, Credential Manager di Windows, Keychain di macOS) menggunakan crate `keyring`.
- API key **dilarang keras** disimpan di `settings.json`, file project `.tessel`, atau dicetak ke stdout/log.
- Untuk **MCP HTTP/SSE lokal**, Tessel men-generate random 32-byte bearer token saat pertama kali fitur diaktifkan dan hanya mendengarkan pada loopback `127.0.0.1` (tidak pernah `0.0.0.0`).

---

## 3. Panduan Koneksi MCP Client (Siap Pakai)

### Mode A: `stdio` (Headless / Spawned oleh Claude Desktop atau IDE Agent)
Tambahkan ke `claude_desktop_config.json` atau konfigurasi MCP IDE Anda:

```json
{
  "mcpServers": {
    "tessel": {
      "command": "tessel",
      "args": ["mcp", "--export-dir", "/path/to/your/game/assets"]
    }
  }
}
```

### Mode B: Local HTTP/SSE (Live Control saat GUI Tessel Terbuka)
Aktifkan toggle **MCP Local Server** di `Settings → AI & MCP`, lalu salin URL & Bearer Token ke klien MCP Anda:

```json
{
  "mcpServers": {
    "tessel-live": {
      "url": "http://127.0.0.1:38421/mcp",
      "headers": {
        "Authorization": "Bearer <salin-token-dari-tessel-ui>"
      }
    }
  }
}
```
Dengan Mode B, setiap tool call dari agent eksternal langsung memperbarui viewport `wgpu` secara *real-time* dan tercatat di stack Undo/Redo.

---

## 4. Sandboxed MCP Workspaces & Multi-Tab GUI (Phase W)

Tessel menyediakan **Sandboxed MCP Workspaces** agar agen AI dapat bekerja langsung di folder proyek tertentu tanpa membuka akses ke seluruh drive atau membajak tab proyek lain.

### Pengaturan di GUI & Keamanan Blind-ID
- Buka `Settings → MCP Workspaces` untuk menambahkan atau menghapus folder workspace (maksimal **3 workspace aktif**).
- Setiap workspace diberi ID acak buram (*opaque token*) berformat `ws_<hex>` yang disimpan secara atomik ke `settings.json` dengan permission `0o600` (Unix) serta divalidasi ulang saat *load* (direktori valid, kanonis, tanpa duplikat, maks 3).
- **Blind-ID Security**: Tidak ada tool/endpoint enumerasi workspace. User memberikan `workspace_id` secara manual ke klien AI (via tombol **Copy ID**), dan nilai `workspace_id` mentah tidak pernah di-echo ulang di respons maupun log.

### Resolusi `workspace_id` (`X-Tessel-Workspace-Id` & Body)
Seluruh **206** skema MCP tool mengiklankan parameter opsional `workspace_id` pada `arguments`:
- **HTTP/SSE (Mode B)**: Dapat mengirim header `X-Tessel-Workspace-Id` atau `arguments.workspace_id`. Jika keduanya dikirim dan tidak cocok, request ditolak dengan **`WORKSPACE_MISMATCH`**.
- **`stdio` (Mode A)**: Mengirim `arguments.workspace_id`. Server `tessel mcp` me-reload konfigurasi workspace dari `settings.json` per request dan mengisolasi `(SceneState, HistoryStack)` per workspace.
- **ID tidak dikenal**: Ditolak dengan **`WORKSPACE_NOT_FOUND`**.
- **Tanpa `workspace_id` (Mode Default)**: Tetap memakai `allowed_export_dir` / `exports/` default, sementara seluruh tool `workspace_*` ditolak dengan **`WORKSPACE_REQUIRED`**.

### 5 Tool Khusus `workspace_*` (MCP-Only)
Tool berikut hanya tersedia di MCP (Direct AI memfilter 5 tool ini menjadi **201 tools**):
1. `workspace_verify` — Memverifikasi validitas `workspace_id` dan mengembalikan nama workspace (tanpa mengembalikan path host maupun ID mentah).
2. `workspace_mkdir` — Membuat subdirektori di dalam `root_dir` workspace.
3. `workspace_move_file` — Memindahkan/mengganti nama file di dalam `root_dir` workspace.
4. `workspace_list_files` — Mendaftar isi direktori workspace (mengembalikan path relatif terhadap workspace).
5. `workspace_load_to_gui` — Membuka file `.tessel` dari workspace ke tab GUI milik workspace tersebut.

Seluruh operasi file menggunakan resolusi sandbox kanonis yang menolak traversal `..`, *symlink escape*, karakter kontrol, dan menulis file secara atomik (`create_new(true)` + suffix acak).

### Isolasi Multi-Tab GUI
- **Tab Bar ala VS Code (`TabManager`, maks 16 tab)**: Setiap tab memiliki `SceneState`, `HistoryStack`, `ProjectFileManager`, `ScreenshotChunkStore`, kamera, dan file crash-recovery (`tab_<id>.tessel`) yang terisolasi.
- **`TabMcpScope` (`Default`, `Workspace(String)`, `DetachedLocal`)**: Ketika akses workspace dicabut di Settings, tab terkait berubah menjadi `DetachedLocal` dan chunk store-nya dibersihkan, sehingga tidak pernah dapat diakses oleh klien MCP default (`workspace_id` kosong).
- **Multi-Tab `Save & Quit`**: Menutup aplikasi dengan beberapa tab kotor (*dirty*) merangkai prompt/penyimpanan berurutan hingga seluruh tab aman tersimpan.
