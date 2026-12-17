# Roast: Pemisahan Entitas 4 Tier Poly (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) v1 (2026-12-17)

Audit arsitektur terkait pencampuradukan 4 tier poligonal (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) di `tessel-core`, `tessel-ai`, `tessel-io`, dan `tessel-app`.

**Prinsip Inti:**
> Keempat tier (`low-poly`, `low-mid-poly`, `mid-poly`, `mid-high-poly`) adalah **entitas berbeda** dan tidak boleh dicampuradukkan. Fungsi utilitas/algoritma internal boleh dibagi bersama untuk menghindari duplikasi (DRY), tetapi **secara entitas, `type_file`, report (`scene_inspect`, `inspect`, `preflight`), dan result geometri** setiap tier harus tegas, eksplisit, dan terpisah.

---

## Ringkasan Klasifikasi

| ID | Area | Ringkasan | Severity | Class |
| :--- | :--- | :--- | :---: | :--- |
| `PE-01` | `tessel-core`, `tessel-ai` | Pencampuradukan identitas entitas: `AppMode::LowPoly` dan `NodeKind::LowPolyMesh` dipakai untuk seluruh 4 tier (`low-poly` s/d `mid-high-poly`) tanpa pembedaan entitas/label tier pada node & mode | `P1` | `BUG` |
| `PE-02` | `tessel-ai` | Report MCP (`scene_inspect`, `mesh_inspect`, `mesh_preflight`, `project_new` / `open`) mencampuradukkan label `"Low-Poly"`/`"LowPolyMesh"` dengan `type_file` sebenarnya (`mid-high-poly`, dll.) | `P1` | `BUG` |
| `PE-03` | `tessel-core`, `tessel-ai` | Result geometri & default generator (`primitive`, `surface_deform`, `segments`, `smooth_shading`, `auto_smooth_angle_deg`, `MIN_PRIMITIVE_SIZE`) seragam low-poly untuk semua tier | `P1` | `BUG` |
| `PE-04` | `tessel-core`, `tessel-app`, `tessel-ai` | `GroupTypeFile` hanya dipakai sebagai batas atas (ceiling) pasif, belum menjadi kontrak entitas penuh yang menentukan identitas, default tessellation, dan report hasil | `P2` | `DEBT` |
| `PE-05` | `tessel-core`, `tessel-ai`, `tessel-app` | **Batasan triangles ikut terseret cap `low-poly` (`10_000`)**: `mesh_preflight` MCP (`10_000`), `inspector_s4` (`preflight_max_tris: 10_000`), dan fallback `single_asset_type_file()` ketika `render_refs` kosong memaksa seluruh tier terkena cap `low-poly` alih-alih `10k` / `30k` / `100k` / `250k` sesuai entitas tier | `P1` | `BUG` |

---

## Detail Temuan

### 1. `PE-01` — Identitas Entitas 4 Tier Dicampuradukkan ke `AppMode::LowPoly` & `NodeKind::LowPolyMesh`
- **Severity:** `P1`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-core/src/scene/nano.rs:10-16` (`AppMode` hanya punya `Pixel`, `Voxel`, `LowPoly`, `Character`)
  - `crates/tessel-core/src/scene/types.rs` / `NodeKind::LowPolyMesh`
  - `crates/tessel-ai/src/translator/project.rs:87` (`Some(tf) if tf.is_poly() => AppMode::LowPoly`)
- **Temuan:**
  Seluruh proyek bertipe `low-poly`, `low-mid-poly`, `mid-poly`, dan `mid-high-poly` dipaksa memakai identitas `AppMode::LowPoly` dan `NodeKind::LowPolyMesh`. Akibatnya secara entitas tidak ada pembeda eksplisit antara objek `low-poly` dan objek `mid-high-poly` di level scene/node maupun UI/MCP.

### 2. `PE-02` — Report & Tool Result MCP Ambigu (`"Low-Poly"` vs `type_file`)
- **Severity:** `P1`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-ai/src/translator/mod.rs:602, 638` (`"active_mode": scene.active_mode.label()`, `"kind": format!("{:?}", n.kind)`)
  - `crates/tessel-ai/src/translator/mesh.rs` (`mesh_inspect`, `mesh_preflight`)
- **Temuan:**
  `scene_inspect` selalu melaporkan `"active_mode": "Low-Poly"` dan node `"kind": "LowPolyMesh"` meskipun proyek/grup bertipe `"mid-high-poly"`. `type_file` hanya terselip di `groups[].type_file` (atau hilang jika `render_refs` kosong / `include_groups: false`), sehingga klien MCP membaca proyek sebagai `low-poly`.

### 3. `PE-03` — Result Geometri Tidak Membedakan Tier (`segments`, `shading`, `MIN_PRIMITIVE_SIZE`)
- **Severity:** `P1`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-core/src/mesh/ops/primitives.rs:14, 265-309` (`MIN_PRIMITIVE_SIZE = 0.005`, `Cylinder` 8-sisi, `Cone` 8-sisi, `Sphere` 8×12, `Torus` 12×8, `Capsule` 4×12, `smooth_shading: false`)
  - `crates/tessel-ai/src/translator/mesh.rs:34-140` (`mesh_create_primitive` mengabaikan `segments`)
- **Temuan:**
  Walaupun algoritma pembentuk mesh dapat berbagi implementasi dasar (tanpa duplikasi kode), **hasil (result)** yang dikeluarkan oleh generator harus berbeda sesuai kontrak tier (`low-poly` vs `low-mid-poly` vs `mid-poly` vs `mid-high-poly`), termasuk menghormati parameter `segments`, `smooth_shading`, `auto_smooth_angle_deg`, dan presisi skala milimeter (`< 5 mm`).

### 4. `PE-04` — Kontrak `type_file` Belum Mengikat Identitas, Default, dan Report secara Penuh
- **Severity:** `P2`
- **Class:** `DEBT`
- **Lokasi:**
  - `crates/tessel-core/src/scene/studio.rs:29-197` (`GroupTypeFile`)
  - `crates/tessel-ai/src/translator/guards.rs`
- **Temuan:**
  `GroupTypeFile` saat ini baru menegakkan batas atas (`max_triangles_per_mesh`, larangan `sculpt_stroke`/`smooth_subdivide` di `low-poly`), namun belum menyediakan kontrak profil per-tier yang jelas untuk:
  - Identitas tier pada report/result (`active_tier` / `type_file` di top-level `scene_inspect`, node/mesh `inspect`, dan `preflight`),
  - Default resolusi & shading per tier (mis. default `segments`, `auto_smooth_angle_deg`, `smooth_shading`),
  - Batas skala minimum presisi sesuai kebutuhan asset mekanis/karakter pada tier menengah-tinggi.

### 5. `PE-05` — Batasan Triangles Terseret Cap `low-poly` (`10_000`)
- **Severity:** `P1`
- **Class:** `BUG`
- **Lokasi:**
  - `crates/tessel-ai/src/translator/mesh.rs:5150-5155` (`mesh_preflight` hardcode default `10_000` dan upper bound `500_000` tanpa membaca tier aktif)
  - `crates/tessel-app/src/ui/inspector_s4.rs:601` (`preflight_max_tris: 10_000` hardcoded)
  - `crates/tessel-core/src/scene/state.rs:1732-1741` (`single_asset_type_file()` fallback ke `GroupTypeFile::LowPoly` saat `render_refs` tidak berisi `group-scene`)
- **Temuan:**
  Setiap tier memiliki batas triangles yang berbeda (`LowPoly`: `10_000`, `LowMidPoly`: `30_000`, `MidPoly`: `100_000`, `MidHighPoly`: `250_000`), namun `mesh_preflight`, default UI `preflight_max_tris`, dan fallback `AppMode::LowPoly` masih menganggap default-nya `10_000` (`low-poly`). Akibatnya aset `low-mid-poly`, `mid-poly`, dan `mid-high-poly` ikut terkena batasan/peringatan `low-poly` bila `max_triangles` tidak disuplai manual atau `render_refs` belum terisi.
