# Post-v5.9 MCP Workspaces, GUI Multi-Tab & Sandboxed Organize Plan

**Status:** `DONE` (`W1, W2, W3a, W3b, W4: DONE` — diaudit penuh di [`roasted/phase-w-mcp-workspaces-audit_v1.md`](../roasted/phase-w-mcp-workspaces-audit_v1.md), 30/30 temuan diselesaikan)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Routing per Fase**:
> - **`W1`**: Cukup **`hydrogen`** (`crates_touched: 1` di `tessel-io`, `contract_change: false`, `complexity: medium`, `risk: low` — model `WorkspaceEntry` & helper *path sandbox*).
> - **`W3a`**: Cukup **`hydrogen`** (`crates_touched: 1` di `tessel-app`, `contract_change: false`, `complexity: low`, `risk: low` — GUI Workspace Picker `rfd`, generator `workspace_id`, tombol Copy ID, & batas `3` workspace aktif).
> - **`W2`, `W3b`, `W4`**: Wajib **`neon`** (`crates_touched >= 2`, `contract_change: true` — mengubah kontrak MCP header/body `workspace_id`, error codes, refactor `StudioState` → Multi-Tab `TabSession` + `workspace_load_to_gui`, dan test isolasi lintas crate).

---

## 1. Tujuan & Prinsip Keamanan

Menambahkan sistem **MCP Workspaces** agar user dapat memberikan akses folder tertentu di drive kepada agent AI melalui GUI, tanpa mengorbankan keamanan maupun kompatibilitas mode default:

1. **User-Side Authority & Blind ID**: Workspace dibuat/dipilih oleh user lewat GUI (native folder picker). Setiap workspace memiliki `workspace_id` acak (opaque token). MCP **buta** terhadap daftar workspace—**tidak ada** tool `workspace_list` atau resource daftar workspace. User memberikan `workspace_id` secara manual ke agent AI, dan agent hanya dapat memverifikasi ID yang dipegangnya (`workspace_verify`).
2. **Header + Body Resolution**: Setiap request MCP dapat menyertakan `workspace_id` di body/arguments, atau melalui HTTP header (`X-Tessel-Workspace-Id` pada Live HTTP `/mcp`) sehingga `workspace_id` di body menjadi opsional. Jika keduanya dikirim dan tidak cocok, request ditolak. *(Pada `stdio` MCP yang tidak memiliki HTTP headers, `workspace_id` dikirim di body/arguments).*
3. **Kemampuan di Dalam Workspace**: Ketika `workspace_id` valid, MCP diizinkan melakukan:
   - `export` (`project_export` ke dalam `workspace.root_dir`)
   - `save` (`project_save` ke dalam `workspace.root_dir`)
   - `organize` (`workspace_mkdir`, `workspace_move_file`, `workspace_list_files` — **hanya** di dalam `workspace.root_dir`)
   - `load` (`workspace_load_to_gui` — membuka file `.tessel` ke GUI **hanya** pada tab milik workspace tersebut)
4. **Mode Default Tetap Utuh (`undefined workspace`)**: Jika `workspace_id` tidak disertakan di header maupun body, seluruh perilaku default saat ini tetap berjalan (`project_export` hanya ke `allowed_export_dir` / `exports/` yang sudah disetting user), dan seluruh akses `mkdir`, `move`, maupun `load_to_gui` **ditolak** (`WORKSPACE_REQUIRED`).
5. **GUI Multi-Tab ala VS Code (Maks 3 Workspace Aktif)**: User dapat membuka dan berpindah antar workspace (maksimal `3` workspace aktif) serta membuka file `.tessel` lain ke tab baru di GUI.

---

## 2. Matriks Roadmap, Model & Effort

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **W1** | Workspace Registry (`settings.json`) & Path Sandbox (`canonicalize` + anti-escape) | 1 (`io`) | `false` | **`hydrogen`** | **`medium`** (`DONE`) |
| **W2** | MCP `workspace_id` Header/Body Resolver, `workspace_verify`, Organize Tools & Default Guard | 2 (`io`, `ai`) | `true` | **`neon`** | **`high`** (`DONE`) |
| **W3a** | GUI Workspace Manager (`rfd` folder picker, opaque `workspace_id`, Copy ID, maks 3 workspace aktif) | 1 (`app`) | `false` | **`hydrogen`** | **`low`** (`DONE`) |
| **W3b** | VS Code-Style Multi-Tab `TabSession` Refactor (`tessel-app`) & Workspace-Scoped `workspace_load_to_gui` | 3 (`core`, `ai`, `app`) | `true` | **`neon`** | **`high`** (`DONE`) |
| **W4** | Security, Isolation (`undefined` vs `workspace_id`), & Multi-Tab Regression Tests | 3 (`io`, `ai`, `app`) | `false` | **`neon`** | **`medium`** (`DONE`) |

---

## 3. Rincian Eksekusi per Fase

### Fase W1 — Workspace Registry & Path Sandbox (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: medium`
- **Deliverables**:
  1. Tambah `WorkspaceEntry { id, name, root_dir }` pada konfigurasi `settings.json` (`#[serde(default)]`, tanpa menyentuh `allowed_export_dir` default).
  2. Tambah helper sandbox `resolve_workspace_path(root_dir, target_path)` di `tessel-io` yang memverifikasi `canonicalize`, menolak `..` traversal & symlink escape (`WORKSPACE_ACCESS_DENIED`), serta mendukung pembuatan subdirektori dan pemindahan file yang tetap berada di dalam `root_dir`.

### Fase W2 — MCP `workspace_id` Contract & Organize Tools (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: high`
- **Deliverables**:
  1. **Header & Body Resolver (`tessel-ai/src/mcp/http.rs`, `mod.rs`)**: Baca `X-Tessel-Workspace-Id` dari HTTP header; jadikan `workspace_id` di body/arguments opsional bila header terisi, tolak bila header dan body bertentangan.
  2. **Blind ID & Verifikasi**: Tambah `workspace_verify` (mengembalikan validitas + nama workspace untuk `workspace_id` yang dikirim; **tanpa** endpoint/tool list workspace).
  3. **Scoped Tools & Default Guard**:
     - Saat `workspace_id` **undefined**: pertahankan mode default (`exports/`), tolak `workspace_mkdir`, `workspace_move_file`, `workspace_list_files`, dan `workspace_load_to_gui` dengan error `WORKSPACE_REQUIRED`.
     - Saat `workspace_id` **valid**: arahkan `project_export` & `project_save` ke `workspace.root_dir`, serta aktifkan `workspace_mkdir`, `workspace_move_file`, `workspace_list_files`, dan `workspace_load_to_gui` (`.tessel` hanya di dalam `workspace.root_dir`).

### Fase W3a — GUI Workspace Manager & Copy ID (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: low`
- **Deliverables**:
  1. Pemilihan folder via native dialog (`rfd`) di `tessel-app`, generate opaque `workspace_id`, simpan ke `AppSettings.workspaces`.
  2. Tombol **Copy ID** di panel/bar workspace untuk diberikan user ke agent AI, dan penegakan batas maksimal `3` workspace aktif.

### Fase W3b — VS Code-Style Multi-Tab `TabSession` & Scoped GUI Load (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: high`
- **Deliverables**:
  1. **Tab Bar ala VS Code (`tessel-app`)**: Refactor state editor tunggal menjadi `TabManager` (maks 16 tab, `TabSession` dengan `tab_id`, `TabMcpScope::{Default, Workspace(String), DetachedLocal}`, `SceneState`, `HistoryStack`, `ProjectFileManager`, `ScreenshotChunkStore`, kamera, serta file crash-recovery per tab `tab_<id>.tessel`) dan multi-tab `Save & Quit` chaining.
  2. **Workspace-Scoped GUI Load**: `workspace_load_to_gui` hanya membuka/menampilkan `.tessel` pada tab milik `workspace_id` pengirim, tanpa menyentuh atau membajak tab workspace lain; tab yang workspace-nya dicabut otomatis beralih ke `DetachedLocal`.

### Fase W4 — Security & Isolation Test Suite (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: medium`
- **Deliverables**:
  1. Uji `undefined workspace`: `project_export` ke `exports/` sukses; `workspace_mkdir`/`move`/`load_to_gui` ditolak `WORKSPACE_REQUIRED`.
  2. Uji header `X-Tessel-Workspace-Id` vs body vs mismatch (`WORKSPACE_MISMATCH`) vs ID tidak dikenal (`WORKSPACE_NOT_FOUND`), plus `stdio` per-workspace isolation & dynamic `settings.json` reload.
  3. Uji *path traversal* (`..`), *symlink escape*, dan kontrol karakter ditolak (`WORKSPACE_ACCESS_DENIED`), `0o600` `settings.json` atomik, serta 206 MCP tools / 201 Direct AI parity.
  4. Uji batas `3` workspace aktif di GUI, tab switching, `TabMcpScope::DetachedLocal` revoke isolation, serta isolasi mutasi antar `workspace_id`.

---

## 4. Verification Gates (Lulus di Akhir Fase W4 & Audit v1)

1. `cargo fmt --check` — **PASS**
2. `cargo clippy --workspace --all-targets -- -D warnings` — **PASS (0 warnings)**
3. `cargo test --workspace` — **PASS (428 passed; 0 failed; 0 ignored)** (`tessel-core`: 130, `tessel-render`: 27, `tessel-io`: 56, `tessel-ai`: 108, `tessel-app`: 107)
4. `cargo tree -p tessel-core` — **PASS** (*headless invariant* terverifikasi)
5. Laporan audit adversarial (30/30 temuan diselesaikan): [`roasted/phase-w-mcp-workspaces-audit_v1.md`](../roasted/phase-w-mcp-workspaces-audit_v1.md)
