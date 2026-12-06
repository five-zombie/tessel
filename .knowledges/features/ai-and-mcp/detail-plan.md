# Detail Plan — AI & MCP Integration

## 1. Arsitektur Crate `tessel-ai`

```text
tessel-ai/src/
├── lib.rs              # Bridge channel (AiEvent / EngineBridge)
├── tools.rs            # Definisi schema JSON tool tunggal (dipakai Direct AI & MCP)
├── translator.rs       # Konversi ToolCall JSON -> Vec<tessel_core::Command> + validasi bounds
├── direct/
│   ├── mod.rs          # Trait AiProvider + streaming loop + tool execution loop
│   ├── openai.rs       # OpenAI & Ollama (OpenAI-compatible)
│   ├── gemini.rs       # Google Gemini API
│   └── anthropic.rs    # Anthropic Claude API
└── mcp/
    ├── mod.rs          # JSON-RPC 2.0 MCP router (initialize, tools/list, tools/call, resources/read)
    ├── stdio.rs        # Transport stdio untuk mode CLI/headless
    └── http_sse.rs     # Transport local HTTP/SSE (127.0.0.1 + bearer token) untuk GUI live
```

## 2. Satu Definisi Tool untuk Direct AI & MCP
Agar tidak ada duplikasi logika:
- Seluruh tool didefinisikan sekali di `tools.rs` menggunakan struct Rust ber-derive `serde::Deserialize` + JSON Schema generator (`schemars`).
- **Direct AI** memakai schema ini sebagai *function calling / tool definitions* ke LLM.
- **MCP Server** mengekspos schema yang sama persis pada response `tools/list`.
- Keduanya melewati `translator.rs` untuk memvalidasi batas koordinat/jumlah elemen lalu memproduksi `Command::Transaction`.

## 3. Alur Sinkronisasi Thread (GUI Live Mode)
1. `tessel-ai` berjalan di background `tokio::Runtime`.
2. Saat `tools/call` masuk (dari Direct AI atau MCP HTTP/SSE):
   - `translator.rs` memvalidasi argumen dan membuat `Command::Transaction`.
   - Mengirim `(Transaction, oneshot::Sender<ApplyResult>)` ke main thread via channel.
   - Main thread (`tessel-app`) mengeksekusi `engine.apply(tx)` di awal frame berikutnya, memicu redraw `wgpu`, dan mengirim `ApplyResult` balik lewat `oneshot`.
3. Untuk `tessel://viewport/preview`, main thread merender thumbnail offscreen ringan (mis. `512x512` PNG) dan mengirim byte PNG kembali ke `tessel-ai`.

## 4. Pengujian & Verifikasi (`cargo test -p tessel-ai`)
- Unit test `translator.rs`: validasi penolakan koordinat di luar batas, batch terlalu besar, dan path traversal (`../`) pada `project_export`.
- Integration test MCP JSON-RPC: kirim pesan `initialize` → `tools/list` → `tools/call` (`voxel_fill_box` + `project_export`) terhadap mock `EngineBridge` dan verifikasi response JSON-RPC valid serta file `.glb` terbuat.
