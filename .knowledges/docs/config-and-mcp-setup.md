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
