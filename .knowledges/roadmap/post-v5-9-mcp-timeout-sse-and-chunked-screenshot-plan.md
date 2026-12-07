# Post-v5.9 MCP Cloudflare-Safe Timeout, SSE Progress & Chunked Screenshot Plan

**Status:** `DONE` (`B3a–B3b: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Sumber**: Pecahan Fase `B3` dari [`post-v5-9-external-feedback-plan.md`](./post-v5-9-external-feedback-plan.md) (`3.txt`, `5.txt`, `7.txt`).

---

## 1. Tujuan

Mencegah klien MCP cloud mengalami *loading forever* atau terputus di belakang batas ~100s Cloudflare Tunnel saat mengeksekusi operasi berat atau mengunduh screenshot resolusi tinggi.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **B3a** | HTTP Hard Timeout (`<75s` berat / `10–12s` standar), JSON-RPC `TIMEOUT` error + hint, & SSE `notifications/progress` | 2 (`ai`, `app`) | `true` | **`neon`** | **`medium`** | `DONE` |
| **B3b** | Screenshot Format/Quality/Scale (`png`/`jpeg`/`webp`, `quality`, `render_scale`, `draft_mode`) & `viewport_screenshot_read_chunk` | 3 (`render`, `ai`, `app`) | `true` | **`neon`** | **`high`** | `DONE` |

---

## 3. Rincian Eksekusi

### Fase B3a — Timeout Terstruktur & SSE Keepalive (`DONE`)
1. **Cloudflare-safe HTTP hard timeouts** (`crates/tessel-ai/src/mcp/http.rs`): `HEAVY_MCP_TIMEOUT = 70s` (`< 75s`, mencakup tool render/export/batch/studio/bundle berat: `viewport_screenshot`, `viewport_screenshot_grid`, `viewport_render_bookmarks`, `viewport_render_turntable_gif`, `project_export`, `project_open`, `project_save`, `project_import_module`, `project_convert_legacy`, `scene_batch`, `tessel_change`, `mesh_bake_maps`, `mesh_bake_vat`, `mesh_fill_smart_material`, serta `resources/read` `tessel://viewport/preview`) dan `STANDARD_MCP_TIMEOUT = 12s` untuk operasi standar.
2. **Unified JSON-RPC `-32001` `TIMEOUT` error + actionable `hint`**: diseragamkan di jalur HTTP timeout (`build_timeout_jsonrpc_error`), render-worker queue/readback timeout (`crates/tessel-app/src/mcp_render_worker.rs`, `crates/tessel-app/src/app.rs`), dan stdio MCP (`crates/tessel-ai/src/mcp/mod.rs`), lengkap dengan `data.code = "TIMEOUT"` serta field `data.hint` yang spesifik per tool.
3. **SSE keepalive (`3s`) & `notifications/progress`**: `DEFAULT_SSE_KEEPALIVE_INTERVAL = 3s` saat menunggu eksekusi panjang, disertai pengiriman MCP `notifications/progress` pada `viewport_screenshot`, `viewport_screenshot_grid`, `viewport_render_bookmarks`, dan `viewport_render_turntable_gif`.

### Fase B3b — Kompresi & Chunked Transfer Screenshot (`DONE`)
1. **Opsi kompresi & skala pada `viewport_screenshot`** (`crates/tessel-ai/src/tools/project.rs`, `crates/tessel-ai/src/headless.rs`, `crates/tessel-render`): parameter opsional `format` (`"png"` / `"jpeg"` / `"webp"`), `quality` (`1..=100`), `render_scale` (`0.25..=1.0`), dan `draft_mode`.
2. **Workspace-isolated TTL chunked transfer**: `viewport_screenshot_read_chunk` via `ScreenshotChunkStore` (`crates/tessel-ai/src/chunk_store.rs`, `crates/tessel-app/src/tabs.rs`, `crates/tessel-app/src/mcp_render_worker.rs`) dengan isolasi per `workspace_id`, TTL `300s`, batas kapasitas job/memori (`MAX_CHUNK_JOBS = 16`, `MAX_CHUNK_JOBS_PER_OWNER = 4`, `MAX_CHUNK_PAYLOAD_BYTES = 8 MiB`, `MAX_TOTAL_CHUNK_STORE_BYTES = 32 MiB`), serta transfer bertahap berdasarkan `job_id`, `chunk_index`, dan `total_chunks`.

---

## 4. Verification Gates

1. `cargo fmt --check`: **PASS**
2. `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
3. `cargo test --workspace`: **PASS** (**562/562 passed**)
4. `cargo tree -p tessel-core --depth 1`: **PASS** (`glam`, `serde`, `thiserror` only)
5. `knl-view sources sync`: **PASS** (`74951 files, 3401 symbols, 8689 edges`)
