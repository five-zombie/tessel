# Post-v5.9 MCP Cloudflare-Safe Timeout, SSE Progress & Chunked Screenshot Plan

**Status:** `PARTIAL` (`B3a: DONE; B3b: PENDING`)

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
| **B3b** | Screenshot Format/Quality/Scale (`png`/`jpeg`/`webp`, `quality`, `render_scale`, `draft_mode`) & `viewport_screenshot_read_chunk` | 3 (`render`, `ai`, `app`) | `true` | **`neon`** | **`high`** | `PENDING` |

---

## 3. Rincian Eksekusi

### Fase B3a — Timeout Terstruktur & SSE Keepalive (`DONE`)
1. Turunkan hard timeout Live HTTP MCP di bawah batas ~100s Cloudflare (`< 75s` untuk render/export berat, `10–12s` untuk operasi standar).
2. Kembalikan JSON-RPC error terstruktur dengan kode `TIMEOUT` dan field `hint` (mis. saran `draft_mode: true` atau `render_scale: 0.5`).
3. Kirim SSE keepalive / `notifications/progress` selama render/export jangka panjang berlangsung.

### Fase B3b — Kompresi & Chunked Transfer Screenshot (`PENDING`)
1. Tambah parameter opsional pada `viewport_screenshot`: `format` (`"png" | "jpeg" | "webp"`), `quality` (`1..=100`), `render_scale`, dan `draft_mode`.
2. Tambah mekanisme chunked transfer (`viewport_screenshot_read_chunk` berdasarkan `job_id`, `chunk_index`, `total_chunks`) untuk payload gambar besar.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core`
5. `knl-view sources sync`
