# Post-v5.9 MCP Action-Dispatched Domain Grouping Plan

**Status:** `IN PROGRESS` (`MG1–MG4: DONE`, `MG5: PENDING`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 1
contract_change: true
complexity: medium
risk: low
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`MG1`**: Wajib **`neon`** (`crates_touched: 1` [`tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — fondasi action-dispatch router, normalisasi argumen `action`, dan registrasi 16 domain tools di `tools/grouped.rs` + `translator/dispatch.rs`).
> - **`MG2`**: Wajib **`neon`** (`crates_touched: 1` [`tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — konsolidasi 9 tool domain: `project`, `workspace`, `camera`, `viewport`, `palette`, `scene_node`, `scene_lighting`, `scene_spatial`, dan `tessel_change`).
> - **`MG3`**: Wajib **`neon`** (`crates_touched: 1` [`tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — konsolidasi 5 tool domain: `pixel`, `voxel`, `mesh_create`, `mesh_edit`, dan `mesh_material`).
> - **`MG4`**: Wajib **`neon`** (`crates_touched: 1` [`tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — konsolidasi 2 tool domain: `character_rig` dan `character_anim`, switch default `tools/list` & Direct AI ke 16 grouped tools, serta paritas guard `View Renderer`, `type_file`, dan `node_name`).
> - **`MG5`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-ai`], `contract_change: false`, `complexity: low`, `risk: low` — unit test paritas 1:1 seluruh 257 legacy tool -> `(tool, action)`, batas ukuran payload `tools/list`, guard parity, Undo/Redo parity, dan seluruh quality gates).

---

## 1. Latar Belakang & Masalah

Saat ini `tessel-ai` mendaftarkan **257 MCP tools** flat di `crates/tessel-ai/src/tools/` (`character.rs`: 54, `mesh.rs`: 93, `pixel.rs`: 15, `project.rs`: 38, `scene.rs`: 50, `voxel.rs`: 7). Meskipun filter `--modes=...` (`ToolMode`) sudah tersedia, mengekspos ratusan skema JSON tool terpisah pada `tools/list`:

1. Membebani konteks LLM secara masif setiap sesi (~puluhan ribu token hanya untuk daftar tool).
2. Menurunkan akurasi pemilihan tool (*tool-selection accuracy*) ketika banyak tool memiliki nama mirip.
3. Membuat ekspansi fitur baru terus memperbesar ukuran `tools/list`.

---

## 2. Desain Arsitektur (Single Deterministic Path)

**Action-Dispatched Domain Grouping** mengonsolidasikan **257** tool flat menjadi **16 tool domain utama** pada permukaan publik `tools/list` (reduksi ~94% jumlah tool dan ~85% ukuran payload skema), dengan tetap mempertahankan **100% kompatibilitas mundur**:

- **Permukaan Publik (`tools/list` & Direct AI)**: Hanya mengekspos **16 tool domain** di bawah ini, masing-masing menerima parameter wajib `action` (enum aksi yang valid) serta argumen spesifik aksi tersebut.
- **Alias Mundur Tersembunyi (`tools/call`, `tessel_change`, `scene_batch`)**: Seluruh 257 nama tool lama (mis. `mesh_create_primitive`, `scene_create_studio_group`, `project_new`) tetap diterima secara transparan di `translator/mod.rs` dan dipetakan langsung ke handler yang sama, tanpa muncul di `tools/list`.
- **Satu Jalur Deterministik**: Tidak ada flag redundan seperti `--tool-surface=legacy|grouped`; `tools/list` selalu mengembalikan 16 tool domain (tetap menghormati filter `--modes=...` berdasarkan `ToolMode`), dan `tools/call` selalu menyelesaikan baik nama grouped maupun alias lama ke `Command` bus yang sama.

### Pemetaan 16 Tool Domain (`257` Legacy Tools -> `16` Grouped Tools)

| # | Grouped Tool | `ToolMode` | Cakupan Legacy Tools | Jumlah |
| :-: | :--- | :--- | :--- | :-: |
| 1 | `project` | `Project` | `project_new`, `project_save`, `project_open`, `project_import_module`, `project_convert_legacy`, `project_export`, `project_checkpoint`, `project_restore`, `project_prefab_save`, `project_prefab_load`, `project_prefab_list`, `history_undo`, `history_redo` | 13 |
| 2 | `workspace` | `Project` | `workspace_verify`, `workspace_mkdir`, `workspace_move_file`, `workspace_list_files`, `workspace_load_to_gui` | 5 |
| 3 | `camera` | `Camera` | Seluruh `camera_*` (`get`, `set_pose`, `list_bookmarks`, `apply_bookmark`, `focus`, `look_at`, `zoom`, `orbit`, `pan`, `reset`, `preset`) | 11 |
| 4 | `viewport` | `Viewport` | Seluruh `viewport_*` (`set_shading_mode`, `set_grid`, `set_view_renderer`, `set_background`, `set_preview`, `screenshot`, `screenshot_grid`, `render_bookmarks`, `screenshot_read_chunk`, `render_turntable_gif`) | 10 |
| 5 | `palette` | `Scene` | Seluruh `palette_*` (`set_color`, `set_material`, `remap`, `prune`, `list_presets`) | 5 |
| 6 | `scene_node` | `Scene` | `scene_set_mode`, `scene_inspect`, `scene_delete_node`, `scene_rename_node`, `scene_clear`, `scene_select_node`, `scene_duplicate_node`, `scene_instance_node`, `scene_set_node_transform`, `scene_set_parent`, `scene_set_node_visibility`, `scene_set_node_metadata`, `scene_set_node_tint`, `scene_set_node_shading`, `scene_diff`, `scene_create_group`, `scene_create_studio_group`, `scene_set_group_type_file` | 18 |
| 7 | `scene_lighting` | `Scene` | `scene_set_lighting`, `scene_add_light`, `scene_update_light`, `scene_list_lights`, `scene_add_decal`, `scene_set_environment`, `scene_set_lookdev`, `scene_set_post_process`, `scene_set_sumie_settings`, `scene_apply_three_point_lighting` | 10 |
| 8 | `scene_spatial` | `Scene` | `scene_raycast`, `scene_snap_to_surface`, `scene_ground_node`, `scene_align_to_node`, `scene_check_overlaps`, `scene_scatter`, `scene_causal_trace`, `scene_causal_impact`, `scene_snap_modular_socket`, `scene_evaluate_environment_dynamics` | 10 |
| 9 | `tessel_change` | `Scene` | `tessel_change` (`action: "apply"`, default saat `action` dihilangkan), `tessel_change_history` (`action: "history"`), `scene_batch` (`action: "batch"`) | 3 |
| 10 | `pixel` | `Pixel` | Seluruh 15 `pixel_*` tools | 15 |
| 11 | `voxel` | `Voxel` | Seluruh 7 `voxel_*` tools | 7 |
| 12 | `mesh_create` | `Poly` | Seluruh `mesh_create_*`, `mesh_import`, dan `mesh_simulate_rope_whip` | ~20 |
| 13 | `mesh_edit` | `Poly` | Operasi geometri, topologi, sculpt, CSG, remesh, modifier, deform, array, dan seleksi vertex/face | ~40 |
| 14 | `mesh_material` | `Poly` | Operasi UV, seams, unwrap, paint, layer, texture, smart material, pattern, bake, shading, inspect, validate, dan preflight | ~33 |
| 15 | `character_rig` | `Character` | Operasi skeleton, bone, biped/humanoid rig, weights/skinning, constraints, sockets, rig IO, cloth/spring, dan balance | ~28 |
| 16 | `character_anim` | `Character` | Operasi clips (`scene_create_clip` + `character_*`), keyframes (`scene_set_node_keyframe`, `scene_remove_node_keyframe`), pose/IK, mirror, retarget, grounding, dan playback | ~29 |

> **Catatan**: `scene_set_node_keyframe`, `scene_remove_node_keyframe`, dan `scene_create_clip` dikelompokkan ke `character_anim` agar seluruh siklus animasi terpusat pada 1 domain tool (total tetap tepat **257** legacy tools).

---

## 3. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **MG1** | Action-dispatch resolver (`resolve_grouped_tool_call`), tabel pemetaan kanonik, & fondasi `tools/grouped.rs` | 1 (`ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **MG2** | Skema & dispatch 9 tool domain: `project`, `workspace`, `camera`, `viewport`, `palette`, `scene_node`, `scene_lighting`, `scene_spatial`, `tessel_change` | 1 (`ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **MG3** | Skema & dispatch 5 tool domain: `pixel`, `voxel`, `mesh_create`, `mesh_edit`, `mesh_material` | 1 (`ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **MG4** | Skema & dispatch `character_rig` & `character_anim`, switch `tools/list` + Direct AI ke 16 grouped tools, & paritas guard (`guards.rs`, `mcp/mod.rs`) | 1 (`ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **MG5** | Unit test paritas 257/257 legacy <-> grouped, batas ukuran payload `tools/list`, guard/undo parity, & quality gates | 1 (`ai`) | `false` | `low` | `low` | **`hydrogen`** | Low | `PENDING` |

---

## 4. Rincian Eksekusi per Fase

### Fase MG1 — Fondasi Action-Dispatch Router (`tessel-ai`, `DONE`)
1. Tambah modul `crates/tessel-ai/src/translator/dispatch.rs`:
   - `resolve_grouped_tool_call(name: &str, args: &Value) -> Result<Option<(&'static str, Value)>, AiError>`: menerjemahkan `(grouped_name, { "action": "...", ...params })` menjadi `(legacy_tool_name, params_without_action)` **sebelum** `maybe_resolve_node_name_arg`, `enforce_view_renderer_guard`, dan `enforce_type_file_guard` dijalankan.
   - Menolak `action` kosong/tidak dikenal dengan `AiError::InvalidArguments` yang mencantumkan daftar aksi valid untuk domain tersebut.
   - Khusus `tessel_change`: jika `action` tidak diberikan dan `targets` ada, otomatis diselesaikan sebagai `"tessel_change"` agar pemanggilan existing tetap kompatibel 100%.
2. Tambah modul `crates/tessel-ai/src/tools/grouped.rs` sebagai sumber tunggal definisi 16 skema tool domain + fungsi `grouped_tool_definitions()` dan `tool_mode_for_name` yang mendukung 16 nama grouped maupun 257 alias legacy.

### Fase MG2 — 9 Domain Tools (`project`, `workspace`, `camera`, `viewport`, `palette`, `scene_*`, `tessel_change`) (`DONE`)
1. Definisikan skema ringkas (deskripsi per aksi + properti gabungan yang bersih) untuk 9 domain tool pertama di `tools/grouped.rs`.
2. Daftarkan tabel pemetaan lengkap di `translator/dispatch.rs` serta integrasikan dengan `mcp/mod.rs` (khususnya live GUI camera/viewport bridge yang memeriksa nama tool — pastikan resolusi `resolve_grouped_tool_call` terjadi di pintu masuk MCP sehingga live camera & viewport screenshot bridge otomatis mendukung `camera` dan `viewport`).

### Fase MG3 — 5 Domain Tools (`pixel`, `voxel`, `mesh_create`, `mesh_edit`, `mesh_material`) (`DONE`)
1. Definisikan skema ringkas untuk `pixel`, `voxel`, `mesh_create`, `mesh_edit`, dan `mesh_material` di `tools/grouped.rs`.
2. Daftarkan pemetaan 100% seluruh tool di `tools/pixel.rs` (15), `tools/voxel.rs` (7), dan `tools/mesh.rs` (93) ke dalam `translator/dispatch.rs`.

### Fase MG4 — `character_rig` & `character_anim` + Aktivasi `tools/list` (`DONE`)
1. Definisikan skema ringkas untuk `character_rig` dan `character_anim` (mencakup seluruh 54 tool `tools/character.rs` + 3 tool animasi dari `scene.rs`).
2. Ubah `tool_definitions()` di `crates/tessel-ai/src/tools/mod.rs` agar mengembalikan **16 grouped tools** (tetap melalui `enrich_node_name_schemas` dan `enrich_workspace_id_schemas`, serta terfilter oleh `tool_definitions_for_modes`).
3. Pastikan `is_known_tool_name()` mengenali baik 16 grouped tools maupun seluruh 257 legacy tool names (+ alias `scene_list_nodes`, `set_node_transform`).
4. Pastikan `tessel_change` dan `scene_batch` juga menyelesaikan grouped tool calls di dalam `targets` / `calls`.

### Fase MG5 — Pengujian Paritas & Quality Gates (`PENDING`)
1. Unit test di `crates/tessel-ai/src/tools/mod.rs` & `translator/tests.rs`:
   - `tools/list` mengembalikan tepat **16** tool unik, tanpa `workspace_list`, dan ukuran JSON `tools/list` turun >75% dibanding 257 flat schemas.
   - Setiap 1 dari 257 legacy tool names memiliki tepat 1 pemetaan `(grouped_tool, action)` yang valid (uji exhaustiveness 100%).
   - Pemanggilan via grouped tool (`project`, `scene_node`, `mesh_create`, `mesh_edit`, `viewport`, `camera`, `character_rig`, dll.) menegakkan `View Renderer` read-only guard, `type_file` poly-tier guard, `node_name` resolution, dan `Undo`/`Redo` secara identik dengan alias legacy.
2. Jalankan seluruh verification gates:
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace -- --test-threads=1`
   - `cargo tree -p tessel-core --depth 1`
   - `knl-view sources sync`
