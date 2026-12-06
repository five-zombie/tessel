# Viewport Rendering & WGSL Shader Spec (`tessel-render`)

Dokumen ini mengunci kontrak GPU (`wgpu`), struktur vertex `#[repr(C)]`, dan daftar shader WGSL minimal agar tampilan viewport 2D/3D konsisten dengan mockup di `design/` dan tidak perlu ditulis ulang di tengah jalan.

---

## 1. Struktur Vertex GPU (`bytemuck::Pod + Zeroable`)

### 1.1 `StudioVertex3D` (Voxel & Low-Poly Statis — 36 bytes)
```rust
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct StudioVertex3D {
    pub position: [f32; 3],      // World/local coords (Right-Handed, Y-Up)
    pub normal: [f32; 3],        // Flat/smooth normal (CCW front-face)
    pub palette_uv: [f32; 2],    // Sampling 256x1 palette texture (nearest)
    pub ao: f32,                 // Per-vertex Ambient Occlusion (0.4..=1.0)
}
```
- Untuk **Character Mode (Skinned)**, tambahkan buffer terpisah (`SkinVertexAttr { joints: [u16; 4], weights: [f32; 4] }`) hanya pada node yang memiliki `SkinBinding` agar objek statis tidak membayar memori ekstra (*YAGNI & cache-friendly*).

### 1.2 Uniform Buffers (`@group(0)`)
- `CameraUniform`: `view_proj: Mat4`, `camera_pos: Vec4`, `viewport_size: Vec2`.
- `LightingUniform`: `key_dir: Vec4`, `key_color: Vec4`, `ambient_sky: Vec4`, `ambient_ground: Vec4`.

---

## 2. Daftar Shader WGSL Minimal (`assets/shaders/`)

| Shader | Mode | Tanggung Jawab Tunggal |
| --- | --- | --- |
| `grid.wgsl` | 3D | Infinite ground plane grid dengan fade jarak + highlight sumbu `X` (merah lembut) dan `Z` (biru lembut) di atas `#0B0E14` |
| `pixel_2d.wgsl` | Pixel | Quad canvas nearest-neighbor, checkerboard transparan, pixel grid overlay (aktif saat zoom ≥ 8x), dan *onion-skin* tint (prev/next frame) |
| `mesh_3d.wgsl` | Voxel / Low-Poly / Character | Stylized flat/PBR shading (hemisphere ambient + directional key light + rim tipis) + multiplikasi per-vertex `ao` + optional skinning matrix palette |
| `overlay.wgsl` | Semua 3D | Line & solid overlay untuk transform gizmo (`X/Y/Z`), ghost voxel preview, wireframe seleksi, dan bone/joint octahedron (depth-tested atau X-ray toggle) |

---

## 3. Offscreen Target & Thumbnail Renderer
- **Main Viewport Target**: `TextureFormat::Rgba8UnormSrgb` + depth `Depth32Float`, ukuran dinamis mengikuti area panel tengah `egui`, di-bind langsung via `egui_wgpu::Renderer::register_native_texture`.
- **Snapshot / Thumbnail Pass**: Menggunakan pipeline `mesh_3d.wgsl` / `pixel_2d.wgsl` yang sama ke offscreen texture kecil (`256×256` untuk `.tessel` `thumbnail.png`, `512×512` untuk `tessel://viewport/preview`) dengan preset kamera (`front_iso`, `front`, `side`, `back`).
- **MSAA**: `4x MSAA` opsional untuk 3D (fallback otomatis ke `1x` pada software adapter).
