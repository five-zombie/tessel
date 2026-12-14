# Roadmap Plan — Internal Math, Spatial, Terrain, Causal Graph, Ray Casting & Physics Engine

**Status:** `DONE` (`M1–M6: DONE`)

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: high
risk: high
required_model: neon
```

> **Catatan Routing per Sub-Fase (`plan-model-routing-v1`)**:
> - **`M1`**: Cukup **`hydrogen`** (`crates_touched: 1` [`tessel-core`], `contract_change: false`, `complexity: medium`, `risk: low` — helper *math* internal, *spatial metrics*, *terrain sampling*, dan *ray primitives* murni tanpa mengubah `Command` bus atau skema MCP).
> - **`M2`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-ai`], `contract_change: true`, `complexity: high`, `risk: medium` — deformasi permukaan `Cube→Sphere`/`Half-Cylinder`/`Bevel`, *SDF cutouts*, *Knife-Cut Ribbon*, *Raised Relief/Veins/Roots*, dan *Parametric Blade*).
> - **`M3`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-ai`], `contract_change: true`, `complexity: high`, `risk: medium` — *file-scoped Causal Graph*, *multi-hop traversal* `in`/`out`/`both`, deteksi siklus, *dirty propagation*, dan ekspos query blast-radius ke MCP).
> - **`M4`**: Wajib **`neon`** (`crates_touched: 2` [`tessel-core`, `tessel-ai`], `contract_change: true`, `complexity: high`, `risk: medium` — *Bend/Twist/Taper/FFD Lattice*, *Shell/Solidify*, *Catenary/Helix/Phyllotaxis*, *Mean Curvature*, *UV Texel Density*, *Analytic 2-Bone IK*, dan *3-Point Studio Light Solver*).
> - **`M5`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-ai`, `tessel-app`], `contract_change: true`, `complexity: high`, `risk: high` — *Swing–Twist* sendi humanoid/quadruped/avian, *Support Polygon*, *Distance-Driven Gait* Walk/Jog/Sprint + *Froude Number*, dan *Jump/Side-Hop/Slide/Parkour*).
> - **`M6`**: Wajib **`neon`** (`crates_touched: 3` [`tessel-core`, `tessel-render`, `tessel-ai`], `contract_change: true`, `complexity: high`, `risk: high` — *Verlet/XPBD Rope & Capstan*, *Foliage Sway*, *Facial Micro-Motion*, *Gerstner Buoyancy*, *Voronoi Fracture*, dan *Blondel/Socket Architectural Snap*).

---

## 1. Sumber Spesifikasi & Batasan Arsitektur

- **Spesifikasi Lengkap:** Seluruh rumus, parameter, dan profil geometri mengacu pada [`.knowledges/futures/internal-math-spatial-terrain-causal-graph-and-raycasting-plan.md`](../futures/internal-math-spatial-terrain-causal-graph-and-raycasting-plan.md) (`§2.1`–`§2.10`).
- **Headless Core:** `tessel-core` tetap 100% *Pure Rust* (`glam`/`serde`/`thiserror`), tanpa `wgpu`, `winit`, `egui`, `tokio`, `reqwest`, atau database eksternal.
- **Anchoring Object Type & Single Command Bus:** Setiap modul baru dipisahkan menjadi value object / algoritma murni (`ops.rs`) dan mutasi deterministik melalui `Command` bus.
- **Yang Tetap `PENDING` di Luar Roadmap Ini:** Produk premium terpisah (`multi-agent-premium-plan.md`, `remote-web-adapter-premium-plan.md`) dan `Bake GPU` (`texturing-interop-strategy.md`) tetap berstatus `PENDING`.

---

## 2. Matriks Fase & Routing Model

| Fase | Ruang Lingkup (`§` Futures) | Crates | `contract_change` | `complexity` | `risk` | `required_model` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **M1** | Core Math, 2D/3D Spatial Metrics, Terrain Sampling & Ray Primitives (`§2.1` dasar, `§2.2`, `§2.3`, `§2.5`) | 1 (`core`) | `false` | `medium` | `low` | **`hydrogen`** | `DONE` |
| **M2** | Surface Deformation, SDF Cutouts, Knife-Cut Ribbon, Raised Relief/Roots & Blade (`§2.1` lanjutan) | 2 (`core`, `ai`) | `true` | `high` | `medium` | **`neon`** | `DONE` |
| **M3** | File-Scoped Causal Graph, Multi-Hop Blast Radius & Dirty Propagation (`§2.4`) | 2 (`core`, `ai`) | `true` | `high` | `medium` | **`neon`** | `DONE` |
| **M4** | Deformers (`Bend`/`Twist`/`Taper`/`FFD`), Shell, Curves, Curvature, UV Texel & 3-Point Light (`§2.6`) | 2 (`core`, `ai`) | `true` | `high` | `medium` | **`neon`** | `DONE` |
| **M5** | Anatomical Joint Limits (`Swing–Twist`), Rational Gait (`Walk`/`Jog`/`Sprint`) & Dynamic Actions (`§2.7`–`§2.9`) | 3 (`core`, `ai`, `app`) | `true` | `high` | `high` | **`neon`** | `DONE` |
| **M6** | Environment Dynamics (`Verlet Rope`/`Sway`), Facial Blink, Gerstner Buoyancy, Voronoi Shatter & Modular Snap (`§2.10`) | 3 (`core`, `render`, `ai`) | `true` | `high` | `high` | **`neon`** | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase M1 — Core Math, Spatial Metrics, Terrain Sampling & Ray Primitives (`hydrogen`, `DONE` — `crates/tessel-core/src/math/`, diaudit di [`roasted/phase-m1-internal-math-engine-audit_v1.md`](../roasted/phase-m1-internal-math-engine-audit_v1.md))
1. **Core & Transform Math (`§2.1` dasar):** `quat_from_direction` / `look_at` bebas-roll, `Local ↔ World ↔ Parent`, *normal matrix* aman non-uniform scale, re-centering pivot (`center`, `bottom-center`, `min-corner`), spline Bezier/Catmull-Rom, PRNG/noise (`Value`/`Simplex`/`Worley`/`fBM`), dan *numeric guards*.
2. **2D/3D Spatial & Density (`§2.2`):** 2D AABB/Circle/Polygon, *Poisson-disk* 2D, OBB/AABB *clearance* & *penetration depth*, $\rho_{2D}/\rho_{3D}$, *Nearest-Neighbor Index*, *Signed Mesh Volume*, dan proyeksi coverage layar untuk Auto-LOD.
3. **Terrain & Ray Primitives (`§2.3`, `§2.5`):** `sample_height`/`sample_normal`, *terrace quantization*, 2D/3D DDA, Möller–Trumbore, Ray-OBB/Capsule/Sphere, dan *nearest/any/multi-hit*.

### Fase M2 — Surface Deformation, SDF Cutouts, Knife-Cut, Raised Relief & Blade (`neon`, `DONE` — `crates/tessel-core/src/math/{surface_deform,sdf_cutout,knife_cut,surface_relief,blade}.rs` & `crates/tessel-ai/src/translator/mesh_m2.rs`, diaudit di [`roasted/phases-m2-m3-internal-math-engine-audit_v1.md`](../roasted/phases-m2-m3-internal-math-engine-audit_v1.md))
1. **Analytic Cube Deformations (`§2.1`):** `Cube → Quad Sphere`, `Cube → All-Quad Half-Cylinder` (*split normals*), dan `Bevel of Cube` ($L_k$ *Superellipse* + *Edge-Only Subdivision*).
2. **Localized Cutouts & Engraving (`§2.1`):** *Parameterized SDF Subtraction* (kotak, fraksi silinder/bola, organik *noise/spline*, *thin slit* lokal) dan *Localized Knife-Cut Ribbon* (`V-Groove`/`U-Groove` jalur lurus & `S`).
3. **Relief & Parametric Blade (`§2.1`):** *Murray's Law* veins, *Surface-Crawling* roots/vines (`smin`), *Weld Seam*/emboss, serta *Parametric Cross-Section Loft* bilah tajam (*Flat/Hollow/Convex/Dagger* + tip + gagang).

### Fase M3 — File-Scoped Causal Graph, Multi-Hop & Dirty Propagation (`neon`, `DONE` — `crates/tessel-core/src/math/causal_graph.rs` & `crates/tessel-ai/src/translator/causal.rs`, diaudit di [`roasted/phases-m2-m3-internal-math-engine-audit_v1.md`](../roasted/phases-m2-m3-internal-math-engine-audit_v1.md))
1. **Graph & Lineage (`§2.4`):** Bangun graph internal per-proyek (`MainGroup → ChildGroup → Object`, `uses_material`, `instances_prefab`, `attached_to_bone`, `projects_onto`, `illuminates`).
2. **Query & Cache (`§2.4`):** Traversal `in`/`out`/`both` dengan `max_hops`, *topological sort* + deteksi siklus untuk *dirty propagation*, dan ekspos *impact analysis* ke MCP (`scene_causal_trace`, `scene_causal_impact`).

### Fase M4 — Deformers, Shell, Curves, Curvature, UV Texel & 3-Point Light (`neon`, `DONE` — `crates/tessel-core/src/math/{deform,curves_lookdev}.rs` & `crates/tessel-ai/src/translator/mesh_m4.rs`, diaudit di [`roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md`](../roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md))
1. **Deformers & Shell (`§2.6`):** *Bend*, *Twist*, *Taper*, *3D Lattice / FFD*, dan *Shell / Solidify* dengan *miter-clamped weighted normals*.
2. **Curves, Curvature & Look-Dev (`§2.6`):** *Catenary*, *Helix*, *Golden Angle Phyllotaxis*, *Mean Curvature* masker wear/cavity, *UV Texel Density* validator, *Analytic 2-Bone IK*, *Damped Harmonic Spring*, dan *3-Point Studio Light Solver*.

### Fase M5 — Anatomical Bone Physics, Rational Gait & Dynamic Actions (`neon`, `DONE` — `crates/tessel-core/src/math/{anatomy,locomotion}.rs`, `crates/tessel-ai/src/translator/character_m5.rs`, & `crates/tessel-app/src/app.rs`, diaudit di [`roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md`](../roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md))
1. **Joint Constraints (`§2.7`):** *Swing–Twist Decomposition*, *Elliptical Cone* + 15% *soft-limit resistance*, profil batas rasional Humanoid, Quadruped (kucing/anjing), Avian (ayam/burung), dan *Center of Mass / Support Polygon*.
2. **Locomotion & Actions (`§2.8`, `§2.9`):** *Distance-driven phase* anti-foot-sliding, *Froude Number* (`Walk`/`Jog`/`Sprint`), *Arm Counter-Momentum*, *Jump Ballistics*, *Lateral Side-Hop*, *Power Slide* ($\mu$ permukaan), *Landing Roll*, dan *Vault/Mantle*.

### Fase M6 — Environment Dynamics, Facial, Buoyancy, Fracture & Modular Snap (`neon`, `DONE` — `crates/tessel-core/src/math/{dynamics,fracture_arch}.rs`, `crates/tessel-render/src/dynamic_visuals.rs`, & `crates/tessel-ai/src/translator/dynamics_m6.rs`, diaudit di [`roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md`](../roasted/phases-m4-m5-m6-internal-math-engine-audit_v1.md))
1. **Physics & Dynamics (`§2.10`):** *Verlet/XPBD Rope & Whip* (*Capstan friction* + bake ke *Bone Chain*), *Foliage Sway*, *Verlet Cloth + Capsule Collision*, *Natural Blink & Micro-Saccades*, *Gerstner Wave + Archimedes Buoyancy*, dan *3D Voronoi Shatter*.
2. **Modular Architecture (`§2.10`):** *Blondel's Law* tangga ergonomis dan *Socket/Port Snapping* presisi di `TesselStudio` & MCP.

---

## 4. Verification Gates

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core --depth 1` (verifikasi *headless invariant*)
5. `knl-view sources sync`
