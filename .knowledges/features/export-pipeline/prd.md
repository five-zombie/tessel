# PRD — Export Pipeline

## 1. Tujuan
Memastikan setiap aset yang dibuat di Tessel dapat langsung digunakan di game engine populer (Godot, Unity, Unreal, Three.js) maupun pipeline 2D/3D printing tanpa perlu langkah konversi tambahan di software lain.

## 2. Format yang Didukung
| Kategori | Format | Cakupan Data |
| --- | --- | --- |
| 3D Utama | **`.glb`** / `.gltf` | Mesh teroptimasi, palet warna (1D/2D palette texture atau vertex colors), PBR material, hierarchy, skeleton/skinning, dan animation clips |
| 3D Umum | **`.obj`** (+ `.mtl`) | Static mesh, normals, UVs, material palet |
| 3D Printing | **`.stl`** (binary) | Watertight / manifold triangulated mesh |
| Voxel Native | **`.vox`** | Volume voxel + palet (kompatibel MagicaVoxel) |
| 2D Sprite | **`.png`**, **`.gif`** | Single frame, horizontal/grid sprite sheet, animasi GIF, + `.json` frame metadata |
| Project File | **`.tessel`** | Seluruh scene, semua mode, palet, dan pengaturan |

## 3. Engine Presets (One-Click Export)
- **Godot 4**: `.glb`, Y-up, scale `1.0`, forward `-Z`, embed palette texture.
- **Unity**: `.glb`, Y-up, scale `1.0`, baked flat normals.
- **Unreal Engine**: `.glb`, scale `100.0` (cm), flat/smooth normal option.
- **Web / Three.js**: `.glb`, mesh compact + minimal texture payload.
- **3D Print**: `.stl`, unit mm, auto-check manifold/watertight.

## 4. Kriteria Penerimaan
- File `.glb` lolos validasi standar glTF 2.0 (*glTF-Validator* tanpa error).
- Warna, orientasi, dan animasi karakter tampil identik saat di-import ke Godot dan Three.js.
- Export dapat dipicu baik dari UI maupun secara terprogram lewat **MCP Server**.
