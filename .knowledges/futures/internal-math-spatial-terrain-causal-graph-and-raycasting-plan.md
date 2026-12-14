# Internal Math, 2D/3D Spatial, Terrain Math, Causal Graph & Ray Casting Plan

- **Status:** `DONE` *(`M1–M6: DONE`; diaudit di [`roasted/phase-m1-internal-math-engine-audit_v1.md`](../roasted/phase-m1-internal-math-engine-audit_v1.md), [`roasted/phases-m2-m3-internal-math-engine-audit_v1.md`](../roasted/phases-m2-m3-internal-math-engine-audit_v1.md), & [`roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md`](../roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md) — dipromosikan ke roadmap bertahap [`post-v5-9-internal-math-engine-plan.md`](../roadmap/post-v5-9-internal-math-engine-plan.md): `M1: hydrogen`, `M2–M6: neon`)*
- **When:** `roadmap` (antrean aktif `M1–M6` setelah perbaikan GUI/Audit)
- **Scope Boundary:** 100% internal **Pure Rust** di `tessel-core` (headless, zero external DB/daemon). Batasan graph & kalkulasi bersifat **per-file / per-project** (mengikuti siklus hidup `.tessel` / `.tesselstudio`).

---

## 1. Latar Belakang & Prinsip Arsitektur

- **No External Graph/Math Daemon**: Tidak menggunakan adapter eksternal (seperti AnchorDB) agar Tessel tetap self-contained, deterministik, bebas *sync drift*, dan ringan sesuai prinsip **SRP, KISS, YAGNI**.
- **Manfaat Langsung untuk MCP & Direct AI**:
  1. **Hemat Token**: MCP cukup mengirim query ringkas dan menerima hasil matang (polycount, clearance, titik placement, blast radius) tanpa dump raw scene besar ke konteks LLM.
  2. **Presisi Deterministik**: Menutup kelemahan LLM dalam geometri 3D (quaternion, normal, bounding box, cone/framing) menggunakan engine math Rust (`glam`).
  3. **Kurangi Round-Trip**: Validasi grounded, overlap, visibility, dan polyguard dilakukan internal dalam 1 panggilan tool.
  4. **Impact Analysis Instan**: Graph internal per-file langsung menjawab relasi terdampak (`in`/`out`) sebelum mutasi atau penghapusan.

---

## 2. Ruang Lingkup 5 Pilar Internal

### 2.1 Core & Transform Math (`math`)
- **Orientation & Aiming**: `quat_from_direction` / `look_at` bebas-roll (kamera, Spot/Rim light, decal, bone), konversi aman Euler ↔ Quaternion, `slerp` / `nlerp`.
- **Space & Pivot Math**: konversi `Local ↔ World ↔ Parent`, *normal matrix* (aman untuk non-uniform scale), re-centering pivot standar (`center`, `bottom-center`, `min-corner`).
- **Curves & Procedural**: Bezier & Catmull-Rom spline (camera path, jalan, kabel, sweep), *easing functions*, deterministic seeded PRNG/hash, dan noise (`Value` / `Simplex` / `Worley` + `fBM`).
- **Numeric Guards**: standar epsilon, `is_finite` validation, clamping, dan grid/angle snapping.
- **Surface Deformation / Spherify Math (Cube → Quad Sphere)**:
  - **Subdivision**: bagi tiap sisi kubus satuan `[-1, 1]³` menjadi grid `N × N` (`6 × N²` quads, `12 × N²` triangles).
  - **Analytical Cube-to-Sphere Mapping** (distribusi quad merata, bebas *pole pinching*):
    - $x' = x \sqrt{1 - y^2/2 - z^2/2 + y^2 z^2/3}$ (dan simetris untuk $y', z'$), lalu skala $\mathbf{p}_{final} = \mathbf{c} + (x', y', z') \cdot R$.
  - **Morph / Blend Factor**: $\mathbf{p}(t) = \text{lerp}(\mathbf{p}_{cube}, \mathbf{p}_{sphere}, t)$ untuk transisi kotak → *rounded cube* → bola ($t \in [0, 1]$).
  - **Analytic Smooth Normals**: $\mathbf{n} = (\mathbf{p}_{final} - \mathbf{c}) / \|\mathbf{p}_{final} - \mathbf{c}\|$ agar shading mulus tanpa harus *High-Poly*.
  - **Referensi Poly Tier & LOD**:
    - `N = 4` (`192` tris): **Low-Poly** (prop kecil / LOD2)
    - `N = 8` (`768` tris): **Mid-Poly** (bundar halus untuk jarak kamera standar / LOD1)
    - `N = 12` (`1.728` tris): **Mid-Poly atas / Mid-High-Poly** (siluet mulus untuk *hero prop*)
    - `N = 16` (`3.072` tris): **Mid-High-Poly** (bundar mulus saat *close-up* / LOD0)
    - `N = 32+` (`12.288+` tris): **High-Poly** (khusus *sculpting* / offline render)
- **Surface Deformation / Half-Cylinder Math (Cube → All-Quad Half-Cylinder)**:
  - Kubus satuan $(x, y, z) \in [-1, 1]^3$ dengan sumbu tinggi $y$ (tinggi $H$) dan penampang setengah lingkaran pada $(x, z)$ (radius $R$, bidang belahan datar di $z' = 0$, lengkungan ke $z' \ge 0$).
  - **Normalisasi sumbu belahan**: $z_{norm} = (z + 1) / 2 \in [0, 1]$.
  - **Analytical Elliptical Half-Disk Mapping** (100% all-quad, bebas *pole pinching* di tutup & bidang belahan rata eksak):
    - $x' = R \cdot x \sqrt{1 - z_{norm}^2 / 2}$
    - $z' = R \cdot z_{norm} \sqrt{1 - x^2 / 2}$
    - $y' = y \cdot (H / 2)$
    - Properti eksak: pada $z_{norm} = 0$ menghasilkan bidang lurus $x' \in [-R, +R], z' = 0$; pada batas $z_{norm} = 1$ atau $|x| = 1$ selalu memenuhi $(x'/R)^2 + (z'/R)^2 = 1$ (busur $180^\circ$ sempurna).
  - **Morph / Blend Factor**: $\mathbf{p}(t) = \text{lerp}(\mathbf{p}_{cube}, \mathbf{p}_{half\_cyl}, t)$ untuk $t \in [0, 1]$.
  - **Split Normals (Smooth + Hard Edge)**:
    - Dinding lengkung: smooth radial normal $\mathbf{n} = \text{normalize}(x', 0, z')$.
    - Bidang belahan datar: flat normal $\mathbf{n} = (0, 0, -1)$ (*hard edge* di tepi belahan).
    - Tutup atas/bawah: flat normal $\mathbf{n} = (0, \pm 1, 0)$ (*hard edge* di pinggir tutup).
  - **Referensi Poly Tier**: sumbu tinggi $Y$ cukup `1` segmen bila lurus; grid penampang `N = 4..6` (**Low-Poly**, ~80–160 tris), `N = 8..12` (**Mid-Poly**, ~250–500 tris, sudah sangat mulus).
- **Surface Deformation / Bevel of Cube Math (Inner-Core Clamp Projection)**:
  - Parameter: half-extents $\mathbf{e} = (e_x, e_y, e_z)$, radius bevel aman $r_{safe} = \text{clamp}(r, 0, \min(e_x, e_y, e_z) - \epsilon)$, dan inti dalam $\mathbf{c} = \mathbf{e} - (r_{safe}, r_{safe}, r_{safe})$.
  - Untuk setiap vertex $\mathbf{p}$: hitung titik terdekat di inti $\mathbf{q} = \text{clamp}(\mathbf{p}, -\mathbf{c}, +\mathbf{c})$ dan offset $\mathbf{d} = \mathbf{p} - \mathbf{q}$.
  - Bila $\|\mathbf{d}\| > 0$, proyeksikan dengan profil $L_k$ *Superellipse*:
    - $\mathbf{p}' = \mathbf{q} + \mathbf{d} \cdot r_{safe} / (|d_x|^k + |d_y|^k + |d_z|^k)^{1/k}$
    - $k = 1$: **Flat Chamfer $45^\circ$**; $k = 2$: **Round Fillet** lingkaran sempurna; $k > 2$: *squircle* tegas; $0 < k < 1$: bevel **cekung** (*concave*).
  - **Analytic Weighted Normals**: wajah rata ($\mathbf{d} = \mathbf{0}$) memakai normal sumbu ($\pm X, \pm Y, \pm Z$); zona bevel ($\mathbf{d} \ne \mathbf{0}$) memakai $\mathbf{n} = \text{normalize}(\mathbf{d})$ sehingga *specular edge highlight* bersih tanpa menggembungkan wajah rata.
  - **Hemat Poligon (Edge-Only Subdivision)**: cukup pasang `s` segmen di pita tepi $r_{safe}$ sementara 6 wajah tengah tetap 1 quad — `s = 1` (**Low-Poly**, ~44 tris), `s = 2..3` (**Low/Mid-Poly**, ~150–300 tris), `s = 4..6` (**Mid-Poly**, ~400–850 tris).
- **Parameterized SDF Subtraction & Localized Cutouts (Kubus Besar $10\times$ → 5 Kondisi Lengkungan/Lubang)**:
  - **Operasi Dasar**: Hard cut $d_{final} = \max(d_{box}, -d_{cut})$; Smooth bevel cut (blend $k$): $h = \text{clamp}(0.5 - 0.5(d_{box} + d_{cut})/k, 0, 1)$, $d_{final} = \text{lerp}(d_{box}, -d_{cut}, h) + k\,h(1-h)$.
  - **1. Lubang $1\times$ Cube Kotak**: $d_{cut}(\mathbf{p}) = d_{box}(\mathbf{p} - \mathbf{c}, \mathbf{e}_{cut} - r_c) - r_c$ ($r_c = 0$ tajam, $r_c > 0$ sudut melengkung).
  - **2. Lengkungan Fraksi $f$ (`1/2`, `1/3`, bebas) → Silinder**: offset pusat dari wajah kubus $z_c = z_{face} + R(1 - 2f)$, lebar bukaan eksak $W_{open} = 4R\sqrt{f(1-f)}$, SDF $d_{cut} = \sqrt{(p_x - c_x)^2 + (p_z - z_c)^2} - R$.
  - **3. Lengkungan Fraksi $f$ (`1/2`, `1/3`, bebas) → Bola**: offset pusat sama $z_c = z_{face} + R(1 - 2f)$, radius bukaan $r_{open} = 2R\sqrt{f(1-f)}$, SDF $d_{cut} = \|\mathbf{p} - (c_x, c_y, z_c)\|_2 - R$ ($f < 0.5$ dangkal, $f = 0.5$ setengah bola, $f > 0.5$ *undercut*).
  - **4. Lengkungan Tidak Beraturan (Organik / Bebas)**: *Noise-Displaced SDF* $d_{cut} = d_{base}(\mathbf{p}) + A \cdot \text{fBM}(\omega\,\mathbf{p} + \text{seed})$ atau *Spline-Swept Variable Radius* $d_{cut} = \min_{t \in [0,1]}(\|\mathbf{p} - \gamma(t)\|_2 - R(t))$.
  - **5. Lengkungan Tipis (Alur Sempit / *Thin Groove / Slit*)**: *Shell/Onioning SDF* $d_{thin}(\mathbf{p}) = |d_{arc\_or\_spline}(\mathbf{p})| - w/2$; wajib **adaptive local CSG/Dual Contouring** (resolusi sel $\le w/2$ hanya di dalam AABB pemotong agar bebas *aliasing* sementara sisa kubus $10\times$ tetap Low-Poly).
- **Knife Scratch / V-Groove Engraving Math (Goresan Pisau Lurus, `S` / Polyline Tersambung & Kedalaman)**:
  - **1. Jalur Lurus ($\mathbf{a} \rightarrow \mathbf{b}$)**: $t = \text{clamp}((\mathbf{p}-\mathbf{a})\cdot(\mathbf{b}-\mathbf{a})/\|\mathbf{b}-\mathbf{a}\|^2, 0, 1)$, jarak samping $d_{\perp} = \|\mathbf{p} - (\mathbf{a} + t(\mathbf{b}-\mathbf{a}))\|_2$, $u = t$.
  - **2. Jalur `S` / Tidak Beraturan Tersambung (*Connected Polyline / Cubic Bezier / Catmull-Rom*)**: rangkaian titik $\mathbf{P}_0 \dots \mathbf{P}_m$ dengan $d_{\perp}(\mathbf{p}) = \min_i \text{dist\_to\_segment}(\mathbf{p}, \mathbf{P}_i, \mathbf{P}_{i+1})$ dan *arc-length* ternormalisasi $u \in [0, 1]$.
  - **3. Kedalaman & Profil Pisau**: kedalaman maksimum $D$, setengah lebar $w$ (atau $w = D \cdot \tan(\alpha/2)$ dari sudut mata pisau $\alpha$), kedalaman meruncing di ujung $D(u) = D \cdot \text{smoothstep}(0, \tau, u) \cdot \text{smoothstep}(0, \tau, 1 - u)$.
    - `V-Groove` tajam: $\Delta h = -D(u)(1 - r)$; `U-Groove` tumpul: $\Delta h = -D(u)\sqrt{1 - r^2}$ dengan $r = \text{clamp}(d_{\perp}/w, 0, 1)$; opsional *micro-ridge* kecil di bibir $r \approx 1.0$.
  - **Strategi Topologi Hemat Poligon (*Localized Knife-Cut Ribbon*)**: potong langsung wajah kubus di sepanjang polyline sebagai *center crease* + 2 *offset curve* kiri/kanan ($\pm w$ dengan *miter clamp / bevel join* di tikungan `S`), turunkan *center crease* sejauh $-D(u)\,\mathbf{n}_{face}$, dan beri *hard edge / split normal* di dasar V & bibir atas (`~6 × segmen` tris, 100% Low/Mid-Poly bebas *aliasing*; fallback ke SDF V-Wedge Subtraction hanya bila menembus sisi kubus).
- **Raised Surface Relief, Veins, Creeping Roots & Emboss Math (Fitur Timbul di Permukaan Objek)**:
  - **1. Urat pada Permukaan (*Veins, Wood Grain, Ridges*)**:
    - *Branching Spline + Murray's Law*: pohon polyline/spline terproyeksi ke permukaan $(\mathbf{s}_i, \mathbf{n}_i)$ dengan radius cabang $r_{parent}^3 = r_{child1}^3 + r_{child2}^3$ (atau taper $r(u) = r_0(1-u)^\gamma$); profil penampang timbul $\Delta h = +H(u)\frac{1 + \cos(\pi r)}{2}$ atau $+H(u)\sqrt{1-r^2}$ sepanjang $+\mathbf{n}_{surface}$.
    - *Ridged Noise Prosedural*: $\text{vein}(\mathbf{p}) = (1 - |\text{noise}(\omega\,\mathbf{p} + \text{seed})|)^p$ ($p \in [4, 12]$) untuk urat kayu/batu otomatis di seluruh bidang.
  - **2. Akar / Sulur Merayap (*Roots, Vines, Tendrils*)**:
    - *Surface-Crawling Walk*: proyeksi arah tumbuh $\mathbf{g}$ ke bidang tangen $\mathbf{t} = \text{normalize}(\mathbf{g} - (\mathbf{g}\cdot\mathbf{n}_i)\mathbf{n}_i)$, maju $\Delta s\,\mathbf{t}$, lalu *re-project* ke permukaan terdekat (*closest-point / raycast*) agar otomatis membelok melewati sudut $90^\circ$ tanpa tembus/melayang; pecah cabang $\pm\theta_{branch}$ dengan *Murray's Law*.
    - *Geometri Low/Mid-Poly*: **Tapered Sweep Tube** (6–8 sisi, radius $R(u)$, ditanam $-0.25\,R(u)\,\mathbf{n}$ agar mencengkeram rapat) atau **Smooth Union SDF (`smin`)** $h = \text{clamp}(0.5 + 0.5(d_{root} - d_{obj})/k, 0, 1)$, $d_{final} = \text{lerp}(d_{root}, d_{obj}, h) - k\,h(1-h)$ agar pangkal melebur organik ke objek.
  - **3. Timbulan Lainnya (`dll`)**: *Weld Seam* (sweep tube dengan modulasi periodik $R(u) = R_0(1 + a\sin(2\pi f u))$), *Rivets/Barnacles* (*Poisson-disk / curve-spaced* instance berorientasi $\mathbf{n}_{surface}$), *Moss/Bark Lumps* (`smin` blobs terfilter slope $\mathbf{n}\cdot\mathbf{Y} > \cos\theta_{slope}$), dan *Emboss Logo/Ornamen* ($+H \cdot \text{mask}(u, v)$).
- **Parametric Blade / Knife Construction Math (Bilah Tajam, Ujung Runcing & Komponen Pisau)**:
  - **Parametric Cross-Section Loft ($u \in [0, 1]$ dari pangkal ke ujung)**: dikendalikan oleh kurva punggung $y_{spine}(u)$, kurva mata pisau $y_{edge}(u)$, dan *distal taper* $T(u) = T_0(1 - u)^\beta$.
  - **1. Bilah Tajam (*Grind Profile*, $v = 0$ mata tajam → $v = 1$ punggung)**:
    - *Flat/Saber Grind*: $z(u, v) = \pm \frac{T(u)}{2}\,\text{clamp}(v / v_{bevel}, 0, 1)$.
    - *Hollow Grind* (cekung): pangkat $p \in (1.3, 2.2)$; *Convex Grind* (cembung): $p \in (0.4, 0.8)$; *Double-Edge/Dagger*: tebal maksimum di $v = 0.5$ dan $z = 0$ di $v = 0, 1$.
    - *Hard edge / split normal* wajib di garis mata pisau ($v = 0$) dan *grind line* ($v = v_{bevel}$) agar refleksi logam tajam.
  - **2. Ujung Runcing (*Tip Convergence*)**: $y_{spine}(1) = y_{edge}(1) = y_{tip}$, $T(1) = 0$; variasi *Drop Point*, *Clip Point*, *Tanto* (patah *yokote*), dan *Spear/Dagger* ditentukan oleh tangen kurva di $u \in [0.7, 1]$.
  - **3. Komponen Lain (`dll`)**: *Fuller* (tapered U-Groove simetris di kedua sisi bilah), *Serration* (modulasi $\Delta y = A_{tooth}|\sin(\pi k u)|$ atau *sawtooth* di pangkal edge), *Guard/Bolster* (**Bevel of Cube** $k = 2$ di $u = 0$), dan *Gagang Ergonomis* (loft penampang *Superellipse* $(x/a)^k + (z/b)^k = 1$, $k \approx 2.2\text{–}2.8$ + *finger choil* + rivets). Total poly budget **~300–900 tris** (**Low/Mid-Poly**).

### 2.2 2D & 3D Spatial Math (`2d & 3d spatial`)
- **2D Spatial (Pixel, UV, & Top-Down XZ Studio Layout)**:
  - 2D AABB / Circle / Polygon intersection & *point-in-polygon*.
  - *Poisson-disk sampling* 2D untuk sebaran prop natural tanpa saling menumpuk.
  - Footprint *anti-overlap / packing* di bidang XZ (`TesselStudio`) serta UV island packing.
  - 2D Convex Hull & jarak terdekat ke segmen/poligon.
- **3D Spatial (LowPoly, Voxel, Character, `TesselStudio`)**:
  - Bounding volumes: AABB, OBB (objek terotasi & `DecalNode`), Bounding Sphere, Frustum culling.
  - Spatial queries: *closest point*, *overlap / penetration check*, *grounded snap* (menurunkan objek tepat menyentuh permukaan bawahnya), dan *auto-framing* kamera optimal untuk MCP screenshot & UI focus.
  - Broad-phase acceleration: BVH & Spatial Hash Grid untuk scene ribuan objek.
- **Distance, Density & Spatial Distribution Metrics**:
  - **Distance**: 3D Euclidean ($\|\mathbf{b}-\mathbf{a}\|_2$, gunakan $d^2$ saat komparasi), 2D XZ ground distance, Manhattan/grid (Voxel & Pixel), dan **Object-to-Object AABB Clearance** ($\Delta_i = \max(0, a_{min,i}-b_{max,i}, b_{min,i}-a_{max,i})$, $d_{clearance} = \|\mathbf{\Delta}\|_2$, plus *penetration depth* bila $d_{clearance} = 0$).
  - **Density (Kepadatan)**:
    - Global area/volume density: $\rho_{2D} = N / A_{region}$, $\rho_{3D} = N / V_{region}$, serta konversi otomatis ke jarak minimum *Poisson-disk scatter* $r_{min} \approx \sqrt{0.65 / \rho_{2D}}$.
    - Local neighborhood density dalam radius $R$ ($\text{count} / (\pi R^2)$ 2D atau $\text{count} / (\frac{4}{3}\pi R^3)$ 3D) untuk deteksi *hotspot* dan *void*.
    - Geometry density (*PolyGuard*): $\rho_{poly} = N_{tris} / A_{surface}$; Voxel fill/occupancy ratio: $\phi_{voxel} = N_{filled} / (W \cdot H \cdot D)$.
  - **Coverage, Volume & Distribusi**:
    - Footprint coverage ratio XZ ($\sum A_{footprint} / A_{region}$) untuk *auto-layout* MCP.
    - Nearest-Neighbor Index $R_{NN} = \bar{d}_{obs} / (0.5 / \sqrt{\rho_{2D}})$ ($<1$ *clustered*, $\approx 1$ acak, $>1$ *uniform*).
    - Signed Mesh Volume $V = \frac{1}{6}\sum \mathbf{v}_0 \cdot (\mathbf{v}_1 \times \mathbf{v}_2)$ (estimasi volume, *center of mass*, deteksi normal terbalik $V < 0$).
    - Screen-space projected coverage ($\propto r_{bound} / (d_{cam}\cdot\tan(\text{fov}/2))$) untuk pemilihan **Auto-LOD**.

### 2.3 Terrain Math (`terrain math`)
- **Sampling & Surface Frame**: `sample_height(x, z)` (bilinear/bicubic) dan `sample_normal(x, z)` agar prop, pohon, bangunan, dan decal otomatis menempel & miring mengikuti kontur tanah.
- **Slope & Walkability**: sudut kemiringan (*slope angle*), *height band* (air/pantai/rumput/tebing/salju), serta deteksi tebing/step-up (sinkron dengan `View Renderer` walkthrough & rule *procedural scatter*).
- **Shaping & Stylization**: brush falloff (*raise / lower / flatten / smooth / ramp*), **terrace/step quantization** (untuk gaya Low-Poly & Voxel), *spline road/river flattening*, dan erosi ringan berbasis seed (*thermal / hydraulic*).

### 2.4 Causal Graph, Multi-Hop & Lineage (`Causal graph & multi hop & lineage`)
- **File-Scoped Internal Graph**: relasi antar entitas di dalam satu file/proyek (`MainGroup → ChildGroup → Object`, `uses_material`, `instances_prefab`, `attached_to_bone`, `projects_onto`, `illuminates`).
- **Multi-Hop Traversal**: query `in` / `out` / `both` dengan batas `max_hops` untuk *impact analysis* / *blast radius* (khususnya bagi MCP sebelum delete/refactor/re-bake).
- **Causal Dirty Propagation**: *topological sort* + *cycle detection* untuk menandai rantai node/group/cache/bake yang *dirty* saat satu sumber berubah (transform, material, rig, prefab) tanpa re-compute seluruh scene.
- **Lineage**: pelacakan asal-usul mutasi dan dependensi per node secara deterministik di atas `Command` bus.

### 2.5 Ray Casting (`Ray casting`)
- **2D Ray Casting**: 2D DDA / Bresenham grid traversal untuk `PixelCanvas`, *line-of-sight* top-down XZ, dan cek halangan placement.
- **3D Ray Casting**:
  - Primitives: Ray-Triangle (Möller–Trumbore), Ray-AABB, Ray-OBB, Ray-Sphere, Ray-Plane, Ray-Capsule (bone/gizmo).
  - 3D Voxel DDA (Amanatides–Woo) per-voxel.
  - BVH-accelerated queries: *nearest hit*, *any-hit* (cepat untuk visibility/shadow/occlusion), dan *multi-hit* (tembus beberapa lapisan).
  - **Utility MCP & GUI**: *surface placement + normal alignment*, *camera visibility / line-of-sight check*, dan *sky/ambient occlusion sampling*.

### 2.6 Extended Geometry, Look-Dev, UV & Kinematics Math
- **Non-Linear Deformers (*Bend, Twist, Taper, & 3D Lattice / FFD*)**:
  - *Bend* (busur radius $R = L/\theta$), *Twist* (rotasi $\theta(y) = \theta_{max}\cdot y/H$), *Taper* (skala sepanjang sumbu $s(y)$), dan *3D Lattice / FFD* (polinomial Bernstein *trilinear/tricubic*).
- **Shell / Solidify Math (*Uniform Wall Thickness*)**:
  - Dinding berongga ketebalan seragam $t$: $\mathbf{p}_{inner} = \mathbf{p} - t\cdot\mathbf{n}_{angle\_weighted}$ dengan *miter-clamped normal* agar sudut tajam tidak menipis/menembus (gelas, helm, armor, peti, pipa, ruangan).
- **Natural & Structural Curves**:
  - *Catenary Curve* ($y = a\cosh(x/a)$) untuk tali/rantai/kabel melendut alami karena gravitasi.
  - *Helix / Spiral* ($\mathbf{p}(t) = (R\cos\omega t, ht, R\sin\omega t)$) untuk pegas, ulir, tangga spiral, dan sulur melilit tiang.
  - *Golden Angle / Phyllotaxis* ($137.508^\circ$) untuk sebaran daun, kelopak, sisik, dan duri organik.
- **Surface Curvature & Cavity Math (*Convexity / Concavity*)**:
  - *Mean Curvature* lokal per-vertex untuk masker otomatis **Smart Materials** (*convex* → *edge wear / metal scratch*; *concave* → *dirt / rust / moss / cavity AO*).
- **UV Texel Density & Stretch Math**:
  - $\text{texels/meter} = \sqrt{A_{uv} / A_{world}}\cdot\text{tex\_res}$ dan deteksi distorsi UV per-face agar kepadatan tekstur seragam sebelum export `.glb`.
- **Analytic 2-Bone IK, Damped Spring & 3-Point Studio Light Solver**:
  - *Analytic 2-Bone IK* (*Law of Cosines*) untuk *foot planting* eksak di atas *Terrain Math* & genggaman senjata/alat.
  - *Damped Harmonic Spring* ($\ddot{x} + 2\zeta\omega\dot{x} + \omega^2(x - x_{target}) = 0$) untuk *secondary motion* (jubah, rambut, ekor, rantai).
  - *3-Point Studio Light Solver*: posisi & arah *Key*, *Fill*, dan *Rim Light* otomatis dari AABB objek + sudut kamera untuk look-dev & MCP screenshot instan.

### 2.7 Anatomical Bone Physics & Rational Joint Constraints (Humanoid & Hewan)
- **Fondasi Matematika Sendi (Anti-Patah & Anti-Gimbal Lock)**:
  - **Swing–Twist Quaternion Decomposition** ($\mathbf{q} = \mathbf{q}_{swing} \cdot \mathbf{q}_{twist}$): clamp twist $\phi \in [\phi_{min}, \phi_{max}]$ dan batasi swing $(\theta_x, \theta_y)$ dengan *Elliptical / Asymmetric Cone* $(\theta_x/\alpha_x)^2 + (\theta_y/\alpha_y)^2 \le 1$.
  - **Soft-Limit Resistance**: redaman pegas pada 15% terakhir mendekati batas sudut agar sendi melambat alami.
  - **Tipe Sendi**: *Hinge* (1-DOF), *Saddle* (2-DOF), dan *Ball-and-Socket* (3-DOF).
- **Batas Rotasi Rasional Manusia (*Humanoid Rig*)**:
  - **Leher & Kepala**: Pitch `-45°..+45°` (total `±60°`), Yaw `±70°`, Roll `±35°`.
  - **Bahu, Lengan & Siku**: *Clavicle* elevasi `-10°..+30°` (ikut naik saat lengan $>90^\circ$); *Shoulder* depan `+165°`, belakang `-45°`, samping `+150°`, dalam `-30°`, twist `-70°..+90°`; *Elbow* (Hinge) `0°..+145°` (dilarang $<0^\circ$); *Forearm Twist* `-85°..+85°` (disebar sepanjang lengan bawah).
  - **Pergelangan Tangan (*2-DOF Saddle*)**: flexi/ekstensi `-70°..+75°`, radial/ulnar `-20°..+35°`, twist `0°`.
  - **Jari-Jemari**: *MCP* (2-DOF) tekuk `-15°..+90°`, splay `±15°`; *PIP* (Hinge) `0°..+105°`; *DIP* (Hinge, terkopel $\theta_{DIP} \approx 0.65\,\theta_{PIP}$) `0°..+75°`; *Thumb CMC* 2-DOF + oposisi `-30°..+60°`.
  - **Pinggul & Spine**: *Spine* total depan `+60°`, belakang `-25°`, samping `±30°`, twist `±40°` (dibagi per vertebra); *Hip* depan `+125°`, belakang `-20°`, samping `+45°`, dalam `-20°`, rotasi `-35°..+45°`.
  - **Lutut, Pergelangan Kaki & Jari Kaki**: *Knee* (Hinge) `0°..+140°` (dilarang $<0^\circ$); *Ankle* (2-DOF) plantarflex `+45°`, dorsiflex `-20°`, inversi/eversi `-25°..+15°`; *Toes* `-25°..+65°`.
  - **Mata & Bola Mata**: Yaw `±35°`, Pitch `-30°..+25°`, Twist/Roll `0°` (*Listing's Law*), *coupled vergence* ke titik target $\mathbf{P}_{look}$, dan *eyelid follow* (`30–50%` pitch).
- **Fisika Tulang Hewan (*Quadruped & Avian*)**:
  - **Kucing / Anjing (*Digitigrade Quadruped*)**: kaki belakang 3 segmen (*Femur* → *Tibia* lutut ke depan → *Metatarsus/Hock* ke belakang → *Paw*), spine lentur `-35°..+65°`, *floating scapula*, dan ekor 5–10 ruas berbasis *Damped Spring* (`±35°`/ruas).
  - **Ayam / Burung (*Digitigrade Avian*)**: kaki 3 segmen (*Femur* horizontal → *Tibiotarsus* → *Tarsometatarsus* → cakar 3+1), leher *S-curve* 6–10 ruas dengan *world-space head stabilization* (*head bobbing*), serta *coupled Z-fold* pada sayap.
- **Keseimbangan Fisik (*Center of Mass & Support Polygon*)**:
  - $\mathbf{C} = (\sum m_i \mathbf{p}_i) / (\sum m_i)$; proyeksi XZ berada dalam *foot support polygon* untuk pose berdiri/jongkok yang seimbang.

### 2.8 Rational Locomotion & Gait Physics (Jalan, Lari Kecil & Sprint — Manusia & Hewan)
- **Hukum Fisika Universal (Anti *Foot Sliding*)**:
  - **Distance-Driven Phase**: $\Delta\phi = (v \cdot \Delta t) / L_{stride}$ ($\phi \in [0, 1)$) agar telapak terkunci di tanah selama *stance*.
  - **Froude Number** ($Fr = v^2 / (g \cdot L_{leg})$): otomatis menskalakan transisi gaya gerak untuk ukuran makhluk apa pun — $Fr < 0.5$ (**Walk**), $0.5 \le Fr < 2.0$ (**Jog / Trot**), $Fr \ge 2.0$ (**Sprint / Gallop**).
  - **Duty Factor ($\beta$)**: Walk $\beta > 0.5$ (*double support*, nol melayang); Jog/Trot $\beta \approx 0.38\text{–}0.48$ (*flight phase* singkat); Sprint/Gallop $\beta \approx 0.20\text{–}0.32$ (fase melayang dominan).
  - **Swing Foot Arc & Grounding**: $y_{swing}(u) = H_{step}\cdot\sin(\pi u)$ dari *lift-off* ke *target landing* yang di-snap via *Terrain Math / Raycast*.
  - **Banking Lean saat Berbelok**: $\theta_{bank} = \arctan(v^2 / (g \cdot R_{turn}))$ (clamp wajar `±25°` manusia, `±35°` kucing sprint).
- **Manusia (*Biped*, $L_{leg} \approx 0.9\text{m}$, beda fase kiri–kanan $\Delta\phi = 0.5$)**:
  - **Walk** (`1.2–1.6 m/s`, $L_{stride}$ `1.3–1.5 m`, $\beta$ `0.60–0.65`, lean `2°–5°`): *heel-strike → toe-off*, pinggul tertinggi di *mid-stance* (`±3–4 cm`), *counter-rotation* bahu vs pinggul `±8°`, ayunan lengan `±25°`.
  - **Jog** (`2.5–4.0 m/s`, $L_{stride}$ `1.8–2.4 m`, $\beta$ `0.38–0.45`, lean `8°–12°`): *flight phase* singkat, pinggul terendah di *mid-stance* (pegas lutut), siku `~90°`, ayunan bahu `±40°`.
  - **Sprint** (`6.5–9.5 m/s`, $L_{stride}$ `3.2–4.2 m`, $\beta$ `0.22–0.30`, lean `15°–25°`): mendarat di *forefoot*, angkat lutut `85°–100°`, dorongan penuh kaki belakang, ayunan lengan `±65°`.
- **Hewan (*Quadruped & Avian*)**:
  - **Kucing / Anjing (*Quadruped*: FL, FR, BL, BR)**:
    - *Lateral-Sequence Walk* (4-ketuk): `BL: 0.00, FL: 0.25, BR: 0.50, FR: 0.75` ($\beta \approx 0.65\text{–}0.75$).
    - *Trot* (2-ketuk diagonal): `FL+BR: 0.00, FR+BL: 0.50` ($\beta \approx 0.40\text{–}0.50$).
    - *Gallop / Sprint* (4-ketuk asimetris + melayang): `BL: 0.00, BR: 0.12, FL: 0.45, FR: 0.57` ($\beta \approx 0.22\text{–}0.30$), disertai *spine flex/extend* (`-30°..+55°` pada kucing) dan ekor penyeimbang.
  - **Ayam / Burung (*Avian Biped*, $\Delta\phi = 0.5$)**:
    - *Walk* (`0.4–0.8 m/s`, $\beta \approx 0.65$): *head-bobbing* (*world-space hold* saat *stance*, *thrust* saat *swing*).
    - *Run / Sprint* (`2.0–4.0 m/s`, $\beta \approx 0.30\text{–}0.40$): badan condong horizontal (`25°–40°`), leher memanjang ke depan, sayap sedikit terbuka saat berbelok.

### 2.9 Dynamic Action Physics (Ayunan Tangan, Lompatan, Side-Hop, Sliding & Parkour)
- **Ayunan Tangan (*Arm Swing & Action Strike*)**:
  - *Locomotion Counter-Momentum*: $\theta_{shoulder}(\phi) = A_{arm}(v)\sin(2\pi\phi + \delta_{lag})$ (beda fase $180^\circ$ dari kaki sepihak, $\delta_{lag} \approx 10^\circ\text{–}15^\circ$); siku lebih tertekuk saat ayun ke depan.
  - *Action / Weapon Kinetic Chain*: urutan pinggul → torso → bahu → siku → pergelangan (jeda $\Delta t \approx 40\text{–}70\text{ ms}$) melalui 3 fase: *Anticipation* (`0..0.30`) → *Strike* (`0.30..0.55`, $v_{tip} = \omega\cdot L$) → *Follow-Through* (`0.55..1.0`, *Damped Spring*).
- **Lompatan & Jarak Lompat (*Jump Ballistics*)**:
  - $v_{y0} = \sqrt{2gH}$, $t_{air} = 2\sqrt{2H/g}$, jarak horizontal $D = v_x \cdot t_{air}$; mendarat di kontur berbeda: $t_{land} = (v_{y0} + \sqrt{v_{y0}^2 - 2g(y_{land}-y_0)})/g$.
  - 4 fase pose: *Anticipation Crouch* (pinggul turun `15–25%`, lutut `~70°`) → *Take-Off* → *Apex/Descent* → *Landing Absorption* (kompresi proporsional terhadap $v_{impact}$ + *Damped Spring*).
  - Skala rasional: manusia vertikal `0.4–0.7 m`, lompat jauh `1.5–2.2 m` (jalan) / `3.5–5.5 m` (sprint); kucing vertikal `1.5–1.8 m` (`5–6×` tinggi badan), jarak `2.0–3.0 m`.
- **Lompatan Menyamping (*Lateral Dodge / Side-Hop*)**:
  - Dominan vektor lateral ($H_{lat} \approx 0.25\text{–}0.45\text{ m}$, $D_{lat} \approx 1.0\text{–}2.0\text{ m}$), *push-off* kaki berlawanan (*hip abduction* `40°–45°`), *counter-lean* torso `15°–25°` saat lepas landas & mengerem saat *lead leg* mendarat.
- **Sliding (*Power Slide*) & Aksi Lain (`dll`)**:
  - Percepatan/perlambatan gesek di atas *Terrain Math*: $a_{slide} = g(\sin\theta_{slope} - \mu\cos\theta_{slope})$ ($\mu$: es `0.05–0.15`, tanah `0.4–0.6`, beton `0.7–0.9`; jarak berhenti datar $S_{stop} = v_0^2/(2\mu g)$; bertambah cepat jika $\tan\theta_{slope} > \mu$).
  - Pose sliding: pelvis rendah (`0.25–0.35 m`), torso condong belakang `-30°..-45°`, 1 kaki lurus depan (*lead*), 1 kaki terlipat (*tuck*), 1 tangan penyeimbang.
  - *Landing Roll* (jatuh $> 2.0\text{ m}$, $\omega_{roll} = v_{forward}/R_{torso}$) & *Vault / Mantle* berdasar raycast tinggi rintangan $h_{obs}$ ($\le 0.45H$ *step-up*, `0.45–0.85H` *vault* via 2-Bone IK, `0.85–1.3H` *mantle*).

### 2.10 Environment Dynamics, Facial Micro-Motion, Fracture & Modular Architecture Math
- **Wind, Cloth & Foliage Sway**:
  - *Foliage / Grass Wave*: $\Delta\mathbf{p} = \mathbf{w}_{dir} \cdot w_{pin} \cdot (A_1\sin(\omega_1 t + \mathbf{k}\cdot\mathbf{p}) + A_2\sin(\omega_2 t + \phi_{noise}))$ ($w_{pin} \in [0, 1]$ dari pangkal ke ujung).
  - *Verlet Cloth / Chain + Capsule Collision*: integrasi Verlet + *distance constraint* + tolakan *capsule* tubuh/kaki agar jubah, tali, dan rambut tidak menembus badan karakter.
- **Rope, Whip & Tree-Wrapping Physics (*Verlet / XPBD Rope Chain*)**:
  - **Representasi**: rantai $N$ partikel massa ($\mathbf{p}_0 \dots \mathbf{p}_N$, `16–32` titik) dengan $\mathbf{p}_0$ di-*pin* ke tangan (`hand_socket`, $w_0 = 0$). Realtime dirender sebagai *Dynamic Swept Tube* (6–8 sisi); untuk export animasi `.glb`, hasil simulasi di-*bake* ke *Bone Chain* (`Rope_0..Rope_N`) dari vektor $(\mathbf{p}_{i+1} - \mathbf{p}_i)$.
  - **Whip Wave**: integrasi Verlet + *distance constraint* $\|\mathbf{p}_{i+1} - \mathbf{p}_i\| = L_0$ (*sub-stepping* `4–8×`), *bending constraint* ($\mathbf{p}_i \leftrightarrow \mathbf{p}_{i+2}$), dan *mass taper* $m_i = m_0(1 - i/N)^\gamma$ agar gelombang sentakan mempercepat ujung cambuk.
  - **Collision, Wrapping & Capstan Friction**: cek *segment-vs-cylinder/capsule* terhadap batang pohon ($R_{tree} + r_{rope}$); momentum sisa ujung otomatis melilitkan tali saat titik tengah tertahan; daya kunci lilitan mengikuti *Capstan Equation* $T_{hold} = T_{pull}\cdot e^{\mu\theta}$.
- **Facial Micro-Motion & Blink Math**:
  - *Natural Blink* (interval acak `3–6 detik`, tutup cepat `~70 ms`, buka `~130 ms`), *Micro-Saccades* bola mata (`0.5°–2°` saat *idle*), *Jaw Hinge* (`0°..+35°`), dan interpolasi *viseme* dasar (`A/I/U/E/O/M`) + blendshape alis/pipi.
- **Water Waves & Buoyancy**:
  - *Gerstner Wave* (puncak gelombang tajam, lembah landai) + *Archimedes Buoyancy* $F_b = \rho_{air} \cdot V_{terendam} \cdot g$ agar perahu/pelampung mengapung & miring mengikuti normal gelombang.
- **Voronoi Fracture Math (*Shatter*)**:
  - *3D Voronoi Partitioning*: tebar *seed* lebih rapat di titik tumbukan lalu belah mesh dengan bidang *bisector* antar *seed* untuk pecahan batu/kaca/kayu yang *watertight*.
- **Modular Architecture & Ergonomic Snap Math (`TesselStudio` & MCP)**:
  - *Blondel's Law* untuk tangga ergonomis: $2R + T \approx 0.63\text{ m}$ ($R \approx 0.17\text{ m}$, $T \approx 0.28\text{ m}$), sinkron dengan *step-up* karakter di `View Renderer`.
  - *Socket / Port Snapping*: penyelarasan eksak 1 matriks `Socket_A → Socket_B` (*position + forward + up*) untuk menyambung modul dinding, pipa, jalan, dan jembatan tanpa celah.

---

## 3. Catatan Implementasi (Saat Dijadwalkan Nanti)
- Tetap mematuhi **Headless Core** (`tessel-core` tidak boleh bergantung pada `wgpu`, `winit`, `egui`, `tokio`, atau `reqwest`).
- Setiap modul baru mengikuti pola **Anchoring Object Type** (`nano.rs` → sub-unit → unit anchor → `ops.rs`) dan diekspos ke MCP secara deterministik lewat `tessel-ai`.
