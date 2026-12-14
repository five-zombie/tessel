# Post-v5.9 Poly Tier & Project Creation Plan (`tessel` & `tesselstudio`)

**Status:** `DONE` (`PT1–PT4: DONE` — `belum diaudit`, tercatat di `audit-remaining.md`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 3
contract_change: true
complexity: medium
risk: low
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`PT1`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-core`], `contract_change: false`, `complexity: medium`, `risk: low` — shared helper inisialisasi proyek `tessel` standalone & `tesselstudio` + validasi upgrade/downgrade `GroupTypeFile` terhadap polycount yang sudah ada).
> - **`PT2`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — perluasan skema & translator `project_new` agar mendukung `workspace_kind: "tessel" | "tesselstudio"` serta `type_file` [`low-poly` | `low-mid-poly` | `mid-poly` | `mid-high-poly` | `pixel` | `voxel`]).
> - **`PT3`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-ai`], `contract_change: true`, `complexity: medium`, `risk: low` — tool MCP baru `scene_create_studio_group` untuk membuat `MainGroup` / `ChildGroup` di `TesselStudio` dari nol dengan `type_file` eksplisit, plus `scene_upgrade_poly_tier` yang aman terhadap batas segitiga).
> - **`PT4`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-app`, `tessel-ai`], `contract_change: false`, `complexity: low`, `risk: low` — sinkronisasi `tabs.rs` GUI dengan helper `tessel-core`, unit test isolasi tier pada `.tessel` & `.tesselstudio`, serta quality gates).

---

## 1. Latar Belakang & Masalah

Saat ini terdapat kesenjangan antara **GUI** dan **MCP** dalam menentukan tier poligon (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) saat membuat proyek atau grup baru dari nol:

1. **Pada proyek `tessel` standalone (`.tessel`)**:
   - Di GUI (`crates/tessel-app/src/tabs.rs`), `create_project_scene` memasang `RenderRefEntry::new(GroupPath::single_asset_root(), GroupTypeFile::LowPoly | MidPoly)` sehingga aset langsung terkunci pada 1 tier.
   - Di MCP (`crates/tessel-ai/src/translator/project.rs`), `project_new` hanya menerima `mode` (`pixel | voxel | poly | character`) dan **tidak** menerima `type_file` maupun membuat `RenderRefEntry` akar. Akibatnya proyek baru dari MCP tidak memiliki kunci `type_file` awal untuk membedakan `low-poly` (10k), `low-mid-poly` (30k), `mid-poly` (100k), dan `mid-high-poly` (250k).
2. **Pada proyek `tesselstudio` (`.tesselstudio`)**:
   - `project_new` di MCP belum mendukung pembuatan workspace `TesselStudio` (`SetStudioWorkspace(true)` + `StudioRenderConfig::studio_default()`).
   - Belum ada tool MCP untuk membuat grup `TesselStudio` (`MainGroup -> ChildGroup`) baru dari nol dengan `type_file` eksplisit tanpa harus melewati `project_import_module`, sehingga AI tidak bisa langsung membuat grup terpisah untuk `low-poly`, `mid-poly`, dan `mid-high-poly` dalam satu scene studio.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup Utama | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Effort | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **PT1** | Shared project & studio-group initializer + poly-tier validation helpers di `tessel-core` | 1 (`core`) | `false` | `medium` | `low` | **`hydrogen`** | Low | `DONE` |
| **PT2** | `project_new` MCP schema & translator (`workspace_kind`: `tessel` \| `tesselstudio`, `type_file`) | 2 (`core`, `ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **PT3** | Tool MCP `scene_create_studio_group` & `scene_set_group_type_file` (`MainGroup`/`ChildGroup` + `type_file` guard) | 2 (`core`, `ai`) | `true` | `medium` | `low` | **`neon`** | Medium | `DONE` |
| **PT4** | Sinkronisasi `tessel-app` (`tabs.rs`), unit tests `tessel` & `tesselstudio` tier isolation, & quality gates | 2 (`app`, `ai`) | `false` | `low` | `low` | **`neon`** | Low | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase PT1 — Shared Core Initializer & Tier Validation (`tessel-core`, `DONE`)
1. Helper murni di `crates/tessel-core/src/scene/studio.rs`:
   - `default_type_file_for_mode(mode: AppMode) -> GroupTypeFile`
   - `validate_type_file_for_mode(mode: AppMode, type_file: GroupTypeFile) -> Result<(), CoreError>`: memastikan `AppMode::Pixel` cocok dengan `Pixel`, `AppMode::Voxel` dengan `Voxel`, dan `AppMode::LowPoly` (`poly`) / `Character` dengan salah satu dari 4 tier `is_poly()` (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`).
   - `validate_group_type_file_transition(scene: &SceneState, group_path: &GroupPath, target: GroupTypeFile) -> Result<(), CoreError>`: memastikan seluruh node anggota grup kompatibel dengan `allows_node_kind(kind)` dan tidak ada mesh yang melampaui `target.max_triangles_per_mesh()`.
2. Helper pembangun command di `crates/tessel-core/src/command/bus/scene_cmd.rs`:
   - `build_standalone_project_init_command`
   - `build_studio_project_init_command`
   - `build_studio_group_init_commands`
3. Verifikasi `tessel-core`: `263 passed`.

### Fase PT2 — `project_new` untuk `tessel` & `tesselstudio` (`tessel-ai`, `DONE`)
1. Perbarui skema `project_new` di `crates/tessel-ai/src/tools/project.rs`:
   - Tambah `workspace_kind`: `enum ["tessel", "tesselstudio"]` (default `"tessel"`).
   - Tambah `type_file`: `enum ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"]` (opsional; default mengikuti `mode`, mis. `poly` -> `low-poly`).
   - Tambah `group_name` & `child_group_name` opsional (khusus saat `workspace_kind == "tesselstudio"` ingin langsung menyiapkan grup awal).
2. Perbarui translator `project_new` di `crates/tessel-ai/src/translator/project.rs`:
   - Untuk `workspace_kind == "tessel"`: set `active_mode` dan pasang `RenderRefEntry::new(GroupPath::single_asset_root(), resolved_type_file)` via `Command::Transaction` sehingga `standalone_asset_type_file_lock()` langsung aktif.
   - Untuk `workspace_kind == "tesselstudio"`: aktifkan `SetStudioWorkspace(true)` + `SetStudioRenderConfig(StudioRenderConfig::studio_default())`, dan jika `group_name` / `type_file` diberikan, buat `MainGroup -> ChildGroup` awal dengan `type_file` tersebut.
   - Kembalikan `workspace_kind`, `active_mode`, dan `type_file` / `group_path` pada respons JSON `project_new`.

### Fase PT3 — Tool MCP Pembuatan & Pengaturan Grup `TesselStudio` (`tessel-ai`, `DONE`)
1. Tambah tool **`scene_create_studio_group`** di `crates/tessel-ai/src/tools/scene.rs` & `translator/scene.rs`:
   - Parameter: `main_group_name`, `child_group_name`, `type_file` (`pixel | voxel | low-poly | low-mid-poly | mid-poly | mid-high-poly`), serta opsional `zone_id` / `occluder_role` / `collision_profile`.
   - Menegakkan kontrak ketat 3-level `TesselStudio` (`group-scenes/<main>/<child>`), menolak pembuatan grup studio pada proyek `.tessel` standalone, dan mengembalikan `main_group_path`, `child_group_path`, `type_file`, dan `max_triangles_per_mesh`.
2. Tambah tool **`scene_set_group_type_file`** (atau aksi upgrade tier):
   - Mengubah `type_file` grup (`group_path` di `TesselStudio` atau root di `.tessel` standalone) melalui `Command::UpsertRenderRef` setelah lolos `validate_group_type_file_transition`.

### Fase PT4 — Sinkronisasi GUI, Pengujian & Quality Gates (`tessel-app`, `tessel-ai`, `DONE`)
1. Sinkronkan `crates/tessel-app/src/tabs.rs` (`NewProjectKind` + `create_project_scene`) agar opsi `LowMidPoly` dan `MidHighPoly` konsisten dengan helper `tessel-core`.
2. Tambah unit test di `tessel-ai`:
   - `project_new` mode `poly` dengan `type_file: "mid-poly"` pada `tessel` standalone menolak `mesh_smooth_subdivide` melebihi 100k dan mengizinkan sculpt/subdivide di atas 10k.
   - `project_new` `workspace_kind: "tesselstudio"` + `scene_create_studio_group` membuat 2 grup terpisah (`low-poly` vs `mid-poly`) yang tidak saling mencampur dan masing-masing tunduk pada plafon tier-nya.
3. Jalankan seluruh verification gates & verifikasi hasil:
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace -- --test-threads=1` (**753/753 passed**, **36/36 `gpu_smoke`**, `tessel-core`: 263, `tessel-ai`: 140 [257 MCP tools], `tessel-app`: 168, `tessel-io`: 81, `tessel-render`: 101)
   - `cargo tree -p tessel-core --depth 1` (headless)
   - `knl-view sources sync`
