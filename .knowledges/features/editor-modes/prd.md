# PRD — Editor Modes (Pixel, Voxel, Low-Poly, Character)

## 1. Tujuan
Menyatukan 4 gaya produksi aset yang paling populer untuk game indie dan desain *stylized* dalam satu project dengan konversi mulus antar mode.

## 2. Kebutuhan per Mode

### 2.1 Pixel Mode (2D)
- Kanvas dengan ukuran fleksibel (mis. `16x16`, `32x32`, `64x64`, `128x128`, custom).
- Multi-layer (visibility, opacity, reorder, merge down).
- Tool: Pencil, Eraser, Paint Bucket (contiguous/global), Line, Rectangle, Circle, Selection, Eyedropper, Symmetry (X, Y).
- Animasi frame-by-frame dengan *onion skinning* (previous/next frame tint).

### 2.2 Voxel Mode (3D Blocky)
- Volume 3D berbasis grid tanpa batas kaku (chunked sparse volume).
- Tool: Place, Erase, Paint, Box Fill, Face Extrude, Eyedropper, Mirror Symmetry (X, Y, Z).
- Konversi **Pixel → Voxel**: Mengubah layer/frame pixel menjadi blok voxel dengan ketebalan (*depth*) yang dapat diatur.

### 2.3 Low-Poly Mode (3D Mesh Ringan)
- Seleksi Vertex, Edge, dan Face.
- Operasi inti: Translate/Rotate/Scale (gizmo + numeric input), Extrude Face, Inset Face, Bevel Edge, Loop Cut, Merge Vertices, Flip Normals, Flat Shading.
- Primitif starter: Cube, Sphere (Icosphere/UV), Cylinder, Cone, Plane.
- Konversi **Voxel → Low-Poly**: Menghasilkan mesh optimal dari voxel (*greedy meshing* + *vertex welding*).

### 2.4 Character Mode (Modular Rig & Pose)
- Perakitan karakter dari bagian Voxel atau Low-Poly (Head, Torso, Arms, Legs, Accessories).
- Template skeleton standar (Biped/Humanoid, Quadruped, Custom Bone).
- Pengikatan bagian tubuh ke tulang (*rigid part binding* & *basic skin weights*).
- Pose mode dengan rotasi gizmo per sendi + preset animasi starter (*Idle, Walk, Run*) yang dapat diedit di timeline.
