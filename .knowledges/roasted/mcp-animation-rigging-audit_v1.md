# Audit Friksi MCP: Animasi Low-Poly & Custom Bone Rigging (146 Tool)

Severity: P2
Class: DEBT

Tanggal: 2026-11-26. Sumber: observasi langsung pemakaian `tessel-mcp` (`http://127.0.0.1:38421/mcp`, `protocolVersion: 2024-11-05`, total 146 tool) saat membangun scene low-poly animasi kincir angin + ayam ber-rig (`WindmillSpin`, 910 triangles, export `.gif` & `.glb`). Semua temuan di bawah terverifikasi langsung dari respons tool MCP pada sesi ini.

## Temuan 1 — Ruang Koordinat Tidak Dijelaskan di Schema (`local` vs `world`, `delta` vs `absolut`)

- **`character_add_bone`**: Parameter `position` pada `inputSchema` hanya didefinisikan sebagai array 3 angka tanpa keterangan bahwa nilainya bersifat **parent-relative (`local_rest_position`)** ketika `parent_bone_id` diisi. Saat diisi koordinat world, posisi child bone terganda (contoh: `Chicken_Root` di `[0.85, 0.30, 0.75]` + `Chicken_Head` di `[0.85, 0.48, 0.88]` menghasilkan `world_rest_position: [1.70, 0.78, 1.63]`), menyebabkan kepala ayam terlepas dari badan saat dianimasikan. Fakta ini baru diketahui setelah memanggil `character_list_bones` (`"coordinate_space": "local_rest_position is parent-relative; world_rest_position is rig world space"`).
- **`scene_set_node_keyframe`**: Parameter `translation` pada `inputSchema` tidak menjelaskan bahwa nilainya adalah **offset/delta relatif terhadap `position` dasar node**, bukan posisi absolut. Saat diisi posisi dasar node (`[0, 1.95, 0.44]`), `RotorPivot` dan `CloudMain` berpindah ke posisi ganda (`[0, 3.90, 0.88]`) hingga keluar dari frame kamera.

## Temuan 2 — Inkonsistensi Pembuatan Clip (`character_create_clip` vs `scene_set_node_keyframe`)

- Memanggil `character_create_clip` pada scene yang hanya berisi mesh (belum memiliki bone) gagal dengan:
  `INTERNAL_ERROR: core engine error: character rig is not initialized`
- Sebaliknya, `scene_set_node_keyframe` dengan `clip_name` baru langsung membuat clip (`clip_index: 0`) secara otomatis tanpa memerlukan inisialisasi rig karakter. Kontrak antar-tool animasi tidak seragam untuk scene non-biped / animasi node biasa.

## Temuan 3 — `camera_set_pose` Menggagalkan Seluruh `scene_batch` di Mode Headless

- `camera_set_pose` hanya bekerja di live GUI viewport dan mengembalikan `INVALID_ARGUMENTS` di sesi MCP headless (`camera tools need the live GUI viewport (HTTP bridge); this headless session has no camera`).
- Karena `scene_batch` bersifat atomik, menyertakan `camera_set_pose` di akhir batch menyebabkan seluruh 32+ call sebelumnya ikut di-rollback. Padahal `viewport_screenshot` dan `viewport_render_turntable_gif` tetap mendukung parameter kamera (`target`, `yaw_deg`, `pitch_deg`, `distance`) di mode headless.

## Temuan 4 — Format Output `viewport_screenshot` Tidak Seragam JSON

- Mayoritas tool MCP mengembalikan JSON terstruktur pada `content[0].text` (`{"ok": true, ...}`), sedangkan `viewport_screenshot` mengembalikan teks biasa (`"viewport 512x512 sRGB PNG"`) disertai blok terpisah bertipe `image` (base64). Client otomasi yang mengasumsikan `content[0].text` selalu JSON akan gagal parsing jika tidak menangani blok `image` secara khusus.

## Arah Solusi

1. **Perjelas deskripsi schema di titik keputusan**:
   - Tambahkan keterangan eksplisit pada `character_add_bone.position` bahwa nilai bersifat *parent-relative* jika `parent_bone_id != null` (atau sediakan parameter opsional `space: "local" | "world"`).
   - Tambahkan keterangan eksplisit pada `scene_set_node_keyframe.translation` bahwa nilai bersifat *delta offset* dari rest/base position node.
2. **Pisahkan atau samakan inisialisasi clip**: Izinkan `character_create_clip` (atau sediakan `scene_create_clip`) untuk membuat clip animasi node tanpa mensyaratkan character rig terlebih dahulu.
3. **Peringatan/guard `camera_set_pose` di `scene_batch` atau deskripsi schema**: Tandai jelas di schema bahwa `camera_set_pose` memerlukan live GUI viewport (HTTP bridge) dan tidak kompatibel dengan sesi headless.
4. **Dokumentasikan format respons `viewport_screenshot`** pada deskripsi tool bahwa output berupa blok `image` (base64 PNG) dan teks ringkasan non-JSON.

## Evidence Pointer (Sesi Observasi)

- Total tool terdaftar via `tools/list`: `146` tool (`tessel-mcp v0.1.0`).
- Artefak uji yang dihasilkan di `/home/natadana/rahman-project/tessel/exports/`:
  - `lowpoly_windmill_anim.gif` (384x384, 24 frames, 12 fps)
  - `lowpoly_windmill_anim.glb` (910 triangles, 174,060 bytes)
