# Strategi Texturing — Interop dengan TextureCraft, Bukan Reimplementasi

Tanggal: 2026-11-24. Sumber: perbandingan [TextureCraft](https://getartcraft.com/apps/texturecraft) (Pure Rust 3D texture painting: layer stack, mask, generator, smart material, bake GPU, 8K, UDIM; open source, in development, agent-ready via CLI/JSON/MCP) vs Tessel.

## Keputusan

Material adalah **konsumen** Tessel, bukan **kerjaan** Tessel. Authoring (layer, mask, smart material, bake) milik TextureCraft; aplikasi + export milik Tessel. Batas bersih: paint/bake di sana, assign + `.glb` di sini. Pipeline ideal: Tessel (model → rig → animasi → `.glb`) → TextureCraft (paint + bake PBR) → engine.

## Yang sudah jalan (interop hari ini)

`mesh_load_texture` / `mesh_load_normal_map` (`.png`/`.jpg`/`.tga`/`.tiff`/`.exr` dengan batas `image::Limits` anti-decompression-bomb — v4.7/v4.8) + PBR per-mesh (metallic/roughness/emissive) + slot `ao_map` yang diekspor sebagai glTF `occlusionTexture` (v4.2) + impor `.glb` preservasi UV/TEXCOORD_0.

## Yang diadopsi (urut nilai-per-biaya — SELURUHNYA DONE v4.2–v4.6)

1. **Bake map CPU dulu** (`mesh_bake_maps`: AO/curvature/thickness) — **DONE (v4.2)**.
2. **Paint across seams** — visibility check kamera di `mesh_paint_spot` via raycast existing; sapuan tak bocor ke belakang model — **DONE (v4.3)**.
3. **Smart material lite** — generator prosedural dari data existing (edge wear ← curvature, kotoran ← AO) via `mesh_fill_smart_material` — **DONE (v4.4)**.
4. **Paint layer non-destruktif** — base + N layer + opacity via `mesh_layer_*` — **DONE (v4.5)**.
5. **CLI batch headless** — `tessel batch` (`open → script → save/export`) untuk otomasi build aset — **DONE (v4.6)**.

## Yang jangan

Viewport path-traced, UDIM, format FBX/USD — biaya raksasa, nilai kecil untuk target indie/Godot.

## Bake GPU: PENDING (ditunda, bukan dibatalkan)

Keputusan 2026-11-24: bake map jalan dulu versi CPU (`mesh_bake_maps`, DONE v4.2). Observability dispatch MCP (`GET /health` latency metrics + slow-dispatch logging) sudah dibereskan di v4.7. GPU baking tetap PENDING hingga bake CPU terbukti dipakai intensif di produksi.
