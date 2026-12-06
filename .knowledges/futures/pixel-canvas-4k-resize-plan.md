# Pixel Canvas 4K Support (up to 4096×4096) & GUI/MCP Resize

**Status:** DONE (2026-11-27)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: medium
risk: low
required_model: neon
```

---

## 1. Latar Belakang & Tujuan

Saat ini `PixelCanvas` memiliki batasan dimensi yang tidak seragam dan kontrol ukuran yang terbatas di GUI:
- Pembuatan project Pixel baru ([app.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/app.rs#L121-L128)), Outliner `+` ([inspector.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/inspector.rs#L1677-L1683)), Command Palette ([command_palette.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/command_palette.rs#L358-L362)), dan `Command::CreateNode` ([scene_cmd.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/command/bus/scene_cmd.rs#L32-L33)) membuat canvas default `32×32`.
- Form `W`/`H` di Inspector ([inspector.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/inspector.rs#L440-L491)) hanya muncul saat `scene.active_pixel_node()` kosong (`None`) dan dibatasi `.range(8..=256)`.
- Batas maksimal di `tessel-core`, `tessel-io`, dan `tessel-ai` saat ini adalah `512×512`.

Target perubahan:
- Menaikkan batas maksimal dimensi `PixelCanvas` menjadi **4096×4096 (4K)** secara seragam di seluruh workspace.
- Memastikan **GUI dan MCP sama-sama mendukung** pembuatan maupun pengubahan ukuran (*resize*) canvas hingga **4096×4096** melalui Single Command Bus (`Command`).

---

## 2. Kebutuhan Fitur (GUI & MCP Parity)

### A. Batas Maksimal Seragam `4096×4096`
1. **`tessel-core`**:
   - Konstanta tunggal `MAX_PIXEL_CANVAS_DIM: u32 = 4096` digunakan oleh `PixelCanvas::new` ([canvas.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/pixel/canvas.rs#L51)), `MAX_COMPOSITE_DIM` ([canvas.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/pixel/canvas.rs#L110)), dan `MAX_FLOOD_FILL_DIM` ([ops.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-core/src/pixel/ops.rs#L96)).
2. **`tessel-io`**:
   - `MAX_PIXEL_CANVAS_DIM` ([project.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-io/src/project.rs#L73)) dan `MAX_SPRITE_DIM` ([sprite.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-io/src/sprite.rs#L36)) diselaraskan ke `4096` agar save/load `.tessel` dan export sprite 4K diterima.
3. **`tessel-ai` (MCP)**:
   - Schema JSON tool `pixel_create_canvas` ([tools/pixel.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-ai/src/tools/pixel.rs#L12-L13)) dan validasi translator ([translator/pixel.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-ai/src/translator/pixel.rs#L39)) dinaikkan ke `1..=4096`.

### B. Command Bus (`tessel-core`)
- Tambahkan `Command::ResizePixelCanvas { node_id: NodeId, width: u32, height: u32 }` beserta `UndoDelta` untuk mengembalikan ukuran & piksel seluruh frame/layer saat Undo/Redo.
- Validasi `1..=4096` untuk `width` dan `height`.
- Saat resize, piksel yang masih berada dalam batas `(width, height)` baru dipertahankan pada koordinatnya, sedangkan area baru terisi transparan (`None`).

### C. Dukungan GUI (`tessel-app`)
- Naikkan range input `W`/`H` di Inspector ([inspector.rs](file:///home/natadana/rahman-project/tessel/crates/tessel-app/src/ui/inspector.rs#L450-L466)) menjadi `1..=4096` (atau `8..=4096` sesuai UX input).
- Saat `active_pixel_node()` aktif (`Some(node_id)`), tampilkan ukuran canvas saat ini serta kontrol `W`/`H` + tombol **Resize** yang mengeksekusi `Command::ResizePixelCanvas`.
- Modal **New Project → Pixel** / pembuatan canvas baru juga tetap dapat di-resize langsung dari Inspector tanpa harus menghapus node terlebih dahulu.

### D. Dukungan MCP (`tessel-ai`)
- Tambahkan MCP tool `pixel_resize_canvas` (input: `node_id`, `width` `1..=4096`, `height` `1..=4096`) yang diterjemahkan ke `Command::ResizePixelCanvas`.
- Pastikan `pixel_create_canvas` dan `pixel_resize_canvas` sama-sama terdaftar di `tools/pixel.rs` dan `translator/pixel.rs`.

---

## 3. Catatan Performa & Risiko
- Ukuran `4096×4096` memerlukan buffer RGBA8 ~64 MB per frame saat `composite_frame_rgba` (atau ~128 MB jika `onion_skin` aktif) dan ~64 MB VRAM tekstur GPU.
- Tambahkan unit test batas `4096×4096` dan penolakan `> 4096` di `tessel-core`, `tessel-io`, dan `tessel-ai`.
