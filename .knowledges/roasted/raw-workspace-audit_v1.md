# Raw Audit: Tessel, seluruh workspace (2026-11-26)

Audit read-only langsung terhadap kode sumber (`tessel-core`, `tessel-io`, `tessel-ai`, `tessel-render`, `tessel-app`, `assets/shaders/`, `packaging/`) tanpa `knl-view` dan tanpa template `audit.md`. Tidak ada file yang diubah.

## Validasi Build & Test
- `cargo build --workspace`: sukses.
- `cargo test -p tessel-core -p tessel-io`: 83 + 29 test lulus.
- `cargo test -p tessel-ai`: 61 unit test + 3 E2E test lulus.

---

## High

1. **Unconditional `request_redraw()` memicu busy-loop CPU/GPU 100% saat idle**
   - `crates/tessel-app/src/app.rs:1529-1538`
   - `WindowEvent::RedrawRequested` selalu memanggil `gpu.window.request_redraw()` di akhir setiap frame meski tidak ada animasi, input, atau trafik MCP.

2. **Penanganan `SurfaceError` / device-lost tidak bisa pulih & mismatch `pixels_per_point`**
   - `crates/tessel-app/src/app.rs:697-704`, `1394`, `1402`, `1530-1538`
   - Tidak ada callback device-lost/uncaptured-error pada `wgpu::Device`. Error `get_current_texture()` hanya di-log lalu langsung `request_redraw()` (infinite error loop). `PixelPass` dan `ScreenDescriptor` memakai `window.scale_factor()` alih-alih `full_output.pixels_per_point`.

3. **Rekreasi penuh buffer & tekstur GPU setiap edit/drag gizmo dan perubahan hover voxel**
   - `crates/tessel-render/src/viewport.rs:158-459`, `crates/tessel-render/src/overlay_pass.rs:333-339`
   - Setiap perubahan `hover_voxel` mengalokasikan `wgpu::Buffer` baru; setiap `scene.revision` bump (termasuk tiap frame drag gizmo) membangun ulang semua mesh, greedy voxel mesh, buffer, dan tekstur custom.

4. **Animasi playback memanggil `scene.mark_modified()` tiap frame**
   - `crates/tessel-app/src/ui/timeline.rs:56-64`, `crates/tessel-app/src/project_files.rs:126-143`
   - Saat `rig.playing == true`, `revision` naik terus tiap frame — proyek bersih dianggap `Unsaved*` (memicu close guard) dan timer debounce 5 detik autosave tidak pernah tercapai.

5. **Pembatalan drag gizmo/sun di tengah jalan meninggalkan mutasi permanen tanpa `Command`**
   - `crates/tessel-app/src/ui/viewport.rs:88-90`, `106-109`
   - Jika `free_view` atau `render_preview` di-toggle saat drag, state drag dibuang tanpa me-restore nilai awal atau mengirim `Command`.

6. **Bug glTF export animasi `scale` (`CUBICSPLINE` + `Step` mismatch & tangent nol)**
   - `crates/tessel-io/src/gltf.rs:874-888`
   - Saat `is_cubic && has_mixed_step`, `scale` mengiterasi `&ch.keyframes` bukan `kf_indices` sehingga jumlah elemen output != `times.len() * 3` (melanggar glTF 2.0), dan tangent selalu di-hardcode `[0.0, 0.0, 0.0]`.

7. **Bug glTF export menghasilkan `primitives: []` yang tidak valid**
   - `crates/tessel-io/src/gltf.rs:603`, `723`, `1828-1831`
   - Scene yang hanya berisi mesh morphed/visibility-animated/group-parented tetap memancarkan `meshes[0]` dengan `"primitives": []` (melanggar glTF 2.0).

8. **Panic indexing & propagasi `NaN` pada operasi mesh dan VAT**
   - `crates/tessel-core/src/mesh/ops.rs:1479-1548` (`extrude_face`, `inset_face`): indexing langsung `mesh.vertices[face.vertices[0..2]]` dan tanpa cek `is_finite()`.
   - `crates/tessel-core/src/mesh/ops.rs:1142-1143` (`decimate_mesh`): indexing `vert_to_cell[vi]` tanpa bounds check.
   - `crates/tessel-core/src/mesh/vat.rs:233-259` (`sample_vat_position`): panic jika `position_rgba` terpotong dan mengembalikan `NaN` jika `frame_f` bernilai `NaN`.

9. **Alokasi tak terbatas / potensi overflow pada `PixelCanvas` / `PixelLayer` untrusted**
   - `crates/tessel-io/src/sprite.rs:62-67`, `crates/tessel-core/src/pixel/ops.rs:110-112`
   - File `.tessel` hasil deserialisasi dapat melewati batas `<= 512`, memicu alokasi raksasa / OOM di `export_sprite_sheet_bytes` dan `flood_fill_edits`.

10. **[Kalibrasi: Medium] Bypass pengecekan `Origin` pada server HTTP MCP**
    - `crates/tessel-ai/src/mcp/http.rs:289-296`
    - `origin.starts_with("http://localhost")` / `"http://127.0.0.1"` lolos untuk `http://localhost.attacker.example`. `GET /health` (212-236) merespons sebelum parsing header. Diturunkan ke Medium karena `POST /mcp` tetap mewajibkan `Authorization: Bearer`.

11. **Accept loop HTTP MCP single-threaded & `recv_timeout` memblokir server dan `Drop`**
    - `crates/tessel-ai/src/mcp/http.rs:72-88`, `384-415`
    - Satu koneksi lambat (hingga 8s baca header) atau 1 tool call lambat (hingga 120s) membekukan seluruh HTTP server dan `LiveMcpServerHandle::drop()`.

12. **Parameter `fps`/`samples`/`max_frames`/`duration_secs` di handler MCP melampaui batas skema → OOM / hang**
    - `crates/tessel-ai/src/translator.rs:4871-4899`, `4933-4938`, `5105-5109`, `5169`, `5697-5700`, `5891-5894`
    - Handler tidak meng-clamp nilai sesuai batas `tools.rs` (mis. `character_create_bone_grid` baru meng-clamp variabel lokal respons setelah `Command` dikirim).

13. **Pemotongan integer (`as i32` / `as u32`) di `translator.rs` melewati validasi batas**
    - `crates/tessel-ai/src/translator.rs:1164-1179` (`voxel_set_voxels` `i64 as i32`), `2081-2088` (`mesh_create_terrain` `u64 as u32`).

14. **Direct AI: SSRF via redirect, pengiriman API key via `http://` plaintext, dan prompt injection dari nama node**
    - `crates/tessel-ai/src/direct/mod.rs:103-113`, `184-203`, `327-372`
    - `reqwest::Client::builder()` dibuat ulang tiap prompt dengan redirect default (10 hop), `base_url` memperbolehkan `http://` non-loopback, dan nama node/clip/warna dari `.tessel` disisipkan mentah ke system prompt tanpa gerbang konfirmasi untuk tool destruktif/penulis file (`scene_clear`, `project_save`, `project_export`).

---

## Medium

- **Crash recovery & Open state desync** (`crates/tessel-app/src/project_files.rs:75-79`, `crates/tessel-app/src/app.rs:1144-1172`): `RecoverSession` menyetel `last_saved_revision = loaded.revision` sehingga hasil recovery tidak ditandai unsaved; target kamera/drag state juga tidak di-reset saat `RecoverSession` / `OpenRecent`.
- **Kamera orthographic diabaikan oleh proyeksi UI & voxel ground-plane click** (`crates/tessel-app/src/ui/viewport.rs:889-900`, `1040-1042`, `1156-1158`): `project_bounds_to_screen_rect` & `project_world_point` memaksa `Mat4::perspective_rh`; `t < 80.0` menolak klik di ortho karena origin ray berada di `-100`.
- **Mutasi langsung di Inspector/Timeline & banjir Undo saat drag slider** (`crates/tessel-app/src/ui/inspector.rs:1229-1243`, `crates/tessel-app/src/ui/timeline.rs:304-317`, `crates/tessel-app/src/ui/viewport.rs:248-252`, `324-325`).
- **Error UI ditelan diam-diam dengan `let _ =`** (`top_bar.rs:72`, `toolbar.rs:348-598`, `command_palette.rs:303-477`, `inspector.rs:144-1213`, `timeline.rs:122-560`, `viewport.rs:204-933`).
- **Direct AI worker: Tokio runtime baru per prompt, stall UI hingga 200ms, dan race cancel** (`crates/tessel-app/src/ui/inspector.rs:1320-1348`).
- **Operasi sinkron memblokir main thread & Live MCP** (`project_files.rs:95`, `112`; `app.rs:1182-1211`, `1224`, `1266-1270`): `rfd::FileDialog`, `TurntableGif`, dan `capture_png_bytes` saat `Ctrl+S`.
- **Clipboard Linux memblokir UI & fallback `wl-copy` rusak** (`crates/tessel-app/src/ui/mcp_dialog.rs:75-131`): `child.wait()` di UI thread; jika `wl-copy` exit non-zero, `break;` menghentikan fallback ke `xclip`/`xsel`.
- **Keyring error diam-diam jadi string kosong & fallback token non-Unix tanpa proteksi** (`crates/tessel-app/src/settings.rs:198-203`, `250-280`; `crates/tessel-ai/src/mcp/http.rs:59-64`, `101-108`, `139-144`).
- **Bug parsing HTTP di MCP server** (`crates/tessel-ai/src/mcp/http.rs:161-194`, `280-297`): Host `[::1]` ditolak `split(':')`, duplikat `Content-Length` tidak ditolak, `Transfer-Encoding` diabaikan, header > 8 KiB terpecah menjadi baris header baru.
- **Gemini & Anthropic di Direct AI tidak pernah mengirim `tools` atau mem-parse `tool_calls`** (`crates/tessel-ai/src/direct/mod.rs:347-371`, `411-428`).
- **Input float tanpa `is_finite()` & koersi diam-diam `unwrap_or(0.0)`** (`translator.rs:2079-2096` dkk; `crates/tessel-core/src/command/bus.rs:787-798`, `2365-2376`, `2520-2544`).
- **Alokasi array vertex/edit tanpa batas di beberapa tool modeling** (`translator.rs:2453-2536`, `1743-1753`, `3706-3815`, `4161-4359`, `4949-5002`).
- **Rollback `scene_batch` / `run_batch` tidak membatalkan file yang sudah ditulis ke disk** (`translator.rs:686-725`, `crates/tessel-ai/src/batch.rs:145-167`).
- **Export OBJ/STL & group visibility bug di `gltf.rs`** (`crates/tessel-io/src/gltf.rs:261-346`, `153-170`, `628-633`, `1872-1879`).
- **`DeleteNode` meninggalkan referensi menggantung; `AddPixelLayer` membocorkan ID saat error; Voxel DDA/bounds overflow pada koordinat ekstrem** (`bus.rs:760-776`, `900-906`; `crates/tessel-core/src/voxel/ops.rs:150-257`; `crates/tessel-core/src/voxel/volume.rs:177-218`).

---

## Low

- **Outline shader `outline_hull.wgsl` memecah sudut tajam pada voxel/flat-shaded mesh** (`assets/shaders/outline_hull.wgsl:34-42`, `crates/tessel-render/src/viewport.rs:187`, `342`).
- **`tessel.desktop` meng-hardcode `Exec=/usr/bin/tessel`** (`packaging/linux/tessel.desktop:5`).
- **`PixelPass::upload_canvas` diam-diam melewati upload jika ukuran di-clamp** (`crates/tessel-render/src/pixel_pass.rs:203-241`).
- **Unchecked `Mat4::inverse()` pada matriks skala nol** (`bus.rs:1424`, `cloth.rs:147`, `rig.rs:627`) & `greedy_mesh_volume` diam-diam kosong jika ukuran `> 513` (`mesher.rs:40`).
- **Fallback default argumen di `headless.rs` / `mcp/mod.rs`**, error code `project_export` map ke `INTERNAL_ERROR` (`translator.rs:7231-7239`), `character_apply_biped_rig` `append: true` di rig kosong mengabaikan `preset: "starter"` (`translator.rs:5293-5295`), dan `tools.rs:1510, 1533` memakai `minimum: 1` untuk `contact_chains` padahal bone `0` valid.

---

## Kalibrasi (vs `full-workspace-audit_v3.md`)

- **Spot-check kode sumber (semua terkonfirmasi):** `app.rs:1529-1538` (idle redraw loop), `timeline.rs:56-64` (`rig.playing` `mark_modified()`), `gltf.rs:874-888` (`scale` `CUBICSPLINE` & tangent nol), `gltf.rs:603` (`primitives: []`), `ops.rs:1488-1548` (`extrude_face`/`inset_face` panic & `NaN`), `translator.rs:1164-1179` (`as i32` truncation), `project_files.rs:75-79` (`RecoverSession` `last_saved_revision`), dan `http.rs:289-296` (`Origin` `starts_with`).
- **Rekalibrasi severity & status `v3`:**
  - `Origin` bypass di `http.rs:289-296`: High → **Medium** (karena `POST /mcp` masih dilindungi `Authorization: Bearer`).
  - Alokasi GPU per-frame (`viewport.rs:158-459`, `overlay_pass.rs:333-339`) & panic indexing/overflow (`ops.rs`, `vat.rs`, `translator.rs`): `UNKNOWN` di `v3` → terkonfirmasi **High**.
  - Pelanggaran `Command` bus: UI state (`pixel_tool`, `active_mode`, `selected_face`) dipisahkan dari mutasi dokumen nyata (`viewport.rs:88-109` mid-drag cancel, `timeline.rs:61` `rig.playing`, `inspector.rs:1229-1243` Studio Lighting).
