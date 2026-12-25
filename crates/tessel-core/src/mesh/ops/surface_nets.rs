use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glam::Vec3;

use crate::mesh::face::Face;
use crate::mesh::poly::PolyMesh;
use crate::palette::PaletteIndex;

/// Local corner offsets of a unit voxel cell (`c = dx | (dy << 1) | (dz << 2)`).
pub(crate) const CELL_CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [0, 1, 0],
    [1, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [0, 1, 1],
    [1, 1, 1],
];

/// Local 12 edges of a unit voxel cell (`0..4` X-axis, `4..8` Y-axis, `8..12` Z-axis).
pub(crate) const CELL_EDGES: [(usize, usize); 12] = [
    (0, 1), // 0: X (y=0, z=0)
    (2, 3), // 1: X (y=1, z=0)
    (4, 5), // 2: X (y=0, z=1)
    (6, 7), // 3: X (y=1, z=1)
    (0, 2), // 4: Y (x=0, z=0)
    (1, 3), // 5: Y (x=1, z=0)
    (4, 6), // 6: Y (x=0, z=1)
    (5, 7), // 7: Y (x=1, z=1)
    (0, 4), // 8: Z (x=0, y=0)
    (1, 5), // 9: Z (x=1, y=0)
    (2, 6), // 10: Z (x=0, y=1)
    (3, 7), // 11: Z (x=1, y=1)
];

/// The 6 faces of a unit voxel cell.
///
/// Opposite face pairs `(-X, +X)`, `(-Y, +Y)`, `(-Z, +Z)` intentionally share identical cyclic
/// corner ordering so two neighboring cells always evaluate the exact same bilinear face-saddle
/// Asymptotic Decider pairing on their shared grid face.
const CELL_FACES: [([usize; 4], [usize; 4]); 6] = [
    // -X (x=0) and +X (x=1): corners (0,0),(0,1),(1,1),(1,0) in (y,z) -> [0,4,6,2] / [1,5,7,3]
    ([0, 4, 6, 2], [8, 6, 10, 4]),
    ([1, 5, 7, 3], [9, 7, 11, 5]),
    // -Y (y=0) and +Y (y=1): corners [0,1,5,4] / [2,3,7,6]
    ([0, 1, 5, 4], [0, 9, 2, 8]),
    ([2, 3, 7, 6], [1, 11, 3, 10]),
    // -Z (z=0) and +Z (z=1): corners [0,1,3,2] / [4,5,7,6]
    ([0, 1, 3, 2], [0, 5, 1, 4]),
    ([4, 5, 7, 6], [2, 7, 3, 6]),
];

/// Input scalar grid for [`extract_manifold_surface_nets`].
///
/// Values `< 0.0` are inside the solid, `>= 0.0` are outside. Outer boundary corners must be
/// strictly `>= 0.0` so the extracted surface is guaranteed watertight.
pub(crate) struct SurfaceNetsGrid<'a> {
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub phi: &'a [f32],
    pub mat_grid: &'a [PaletteIndex],
    pub origin: Vec3,
    pub step: Vec3,
}

/// Non-uniform rectilinear scalar grid for [`extract_manifold_surface_nets_rectilinear`].
///
/// Values `< 0.0` are inside the solid, `>= 0.0` are outside. Outer boundary corners must be
/// strictly `>= 0.0` so the extracted surface is guaranteed watertight.
pub(crate) struct RectilinearSurfaceNetsGrid<'a> {
    pub xs: &'a [f32],
    pub ys: &'a [f32],
    pub zs: &'a [f32],
    pub phi: &'a [f32],
    pub mat_grid: &'a [PaletteIndex],
}

enum GridCoords<'a> {
    Uniform {
        nx: usize,
        ny: usize,
        nz: usize,
        origin: Vec3,
        step: Vec3,
    },
    Rectilinear {
        xs: &'a [f32],
        ys: &'a [f32],
        zs: &'a [f32],
    },
}

impl<'a> GridCoords<'a> {
    #[inline]
    fn dims(&self) -> (usize, usize, usize) {
        match *self {
            Self::Uniform { nx, ny, nz, .. } => (nx, ny, nz),
            Self::Rectilinear { xs, ys, zs } => (xs.len(), ys.len(), zs.len()),
        }
    }

    #[inline]
    fn idx(&self, x: usize, y: usize, z: usize) -> usize {
        let (nx, ny, _) = self.dims();
        (z * ny + y) * nx + x
    }

    #[inline]
    fn point(&self, x: usize, y: usize, z: usize) -> Vec3 {
        match *self {
            Self::Uniform { origin, step, .. } => Vec3::new(
                origin.x + (x as f32) * step.x,
                origin.y + (y as f32) * step.y,
                origin.z + (z as f32) * step.z,
            ),
            Self::Rectilinear { xs, ys, zs } => Vec3::new(xs[x], ys[y], zs[z]),
        }
    }
}

/// Evaluates the exact bilinear Asymptotic Decider on a quad face `[v0, v1, v2, v3]` with edges
/// `e0=(0,1), e1=(1,2), e2=(2,3), e3=(3,0)`.
///
/// Returns `0`, `1`, or `2` edge-slot pairs `(slot_a, slot_b)` connecting sign-changing face edges.
#[inline]
fn face_sign_arcs(v: [f32; 4]) -> ([(usize, usize); 2], usize) {
    let s = [v[0] < 0.0, v[1] < 0.0, v[2] < 0.0, v[3] < 0.0];
    let mut active = [0usize; 4];
    let mut n = 0usize;
    for slot in 0..4 {
        if s[slot] != s[(slot + 1) % 4] {
            active[n] = slot;
            n += 1;
        }
    }
    match n {
        0 => ([(0, 0); 2], 0),
        2 => ([(active[0], active[1]), (0, 0)], 1),
        4 => {
            // Checkerboard saddle: s[0] == s[2] != s[1] == s[3].
            // Bilinear saddle value: (v0*v2 - v1*v3) / (v0 + v2 - v1 - v3).
            let prod_02 = f64::from(v[0]) * f64::from(v[2]);
            let prod_13 = f64::from(v[1]) * f64::from(v[3]);
            // Separate corners 1 & 3 (arcs (0,1) and (2,3)) iff corners 0 & 2 are connected.
            let connect_02 = if s[0] {
                prod_02 > prod_13
            } else {
                prod_13 <= prod_02
            };
            if connect_02 {
                ([(0, 1), (2, 3)], 2)
            } else {
                ([(3, 0), (1, 2)], 2)
            }
        }
        _ => ([(0, 0); 2], 0),
    }
}

/// Computes the 2D arc midpoint position on a grid face for a specific checkerboard arc `(slot_a, slot_b)`.
fn face_arc_world_midpoint(
    coords: &GridCoords<'_>,
    corners: [(usize, usize, usize); 4],
    vals: [f32; 4],
    arc: (usize, usize),
) -> Vec3 {
    let sample_slot = |slot: usize| -> Vec3 {
        let a = corners[slot];
        let b = corners[(slot + 1) % 4];
        let va = vals[slot];
        let vb = vals[(slot + 1) % 4];
        let denom = vb - va;
        let t = if denom.abs() > 1e-8 {
            (-va / denom).clamp(0.1, 0.9)
        } else {
            0.5
        };
        let pa = coords.point(a.0, a.1, a.2);
        let pb = coords.point(b.0, b.1, b.2);
        pa.lerp(pb, t)
    };
    0.5 * (sample_slot(arc.0) + sample_slot(arc.1))
}

/// Canonical identifier for an undirected grid face (`axis`: 0=X-const, 1=Y-const, 2=Z-const) and
/// which of its two checkerboard arcs (`0` or `1`) a dual edge belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct GridFaceArcKey {
    axis: u8,
    fx: usize,
    fy: usize,
    fz: usize,
    arc_idx: u8,
}

#[derive(Debug, Clone, Copy)]
struct EmittedQuad {
    verts: [usize; 4],
    /// Grid face traversed by each quad side `(verts[k], verts[(k+1)%4])`.
    /// Stored as `(axis, fx, fy, fz, grid_edge_slot)` to disambiguate rare double-saddle edges.
    side_faces: [(u8, usize, usize, usize, u8); 4],
    material: PaletteIndex,
}

/// Extracts a guaranteed 2-manifold, watertight, consistently oriented dual mesh from `grid`
/// using per-cell surface-cycle vertex splitting (Manifold Surface Nets) with consistent bilinear
/// Asymptotic Decider face-saddle pairing and automatic double-saddle edge separation.
///
/// `place_cycle_vertex(cell_x, cell_y, cell_z, crossings)` receives the list of `(local_pos, outward_dir)`
/// crossings for a single disjoint surface cycle inside cell `(cell_x, cell_y, cell_z)` and returns
/// the local vertex position in `[0, 1]^3`.
pub(crate) fn extract_manifold_surface_nets<F>(
    grid: &SurfaceNetsGrid<'_>,
    mut place_cycle_vertex: F,
) -> (Vec<Vec3>, Vec<Face>)
where
    F: FnMut(usize, usize, usize, &[(Vec3, Vec3)]) -> Vec3,
{
    let coords = GridCoords::Uniform {
        nx: grid.nx,
        ny: grid.ny,
        nz: grid.nz,
        origin: grid.origin,
        step: grid.step,
    };
    extract_manifold_surface_nets_core(
        &coords,
        grid.phi,
        grid.mat_grid,
        (0.08, 0.92),
        |x, y, z, local_crossings, cell_min, cell_max| {
            let local_raw = place_cycle_vertex(x, y, z, local_crossings);
            let local = if local_raw.is_finite() {
                local_raw.clamp(Vec3::splat(0.05), Vec3::splat(0.95))
            } else {
                Vec3::splat(0.5)
            };
            cell_min + (cell_max - cell_min) * local
        },
    )
}

/// Extracts a guaranteed 2-manifold, watertight, consistently oriented dual mesh from a
/// non-uniform rectilinear scalar grid (`xs`, `ys`, `zs`), using exact per-cell cycle splitting
/// and Asymptotic Decider face-saddle pairing (`#24`).
///
/// `place_cycle_vertex(cell_x, cell_y, cell_z, world_crossings, cell_min, cell_max)` receives
/// exact interpolated edge zero-crossings in grid coordinates and returns the cycle vertex
/// position (clamped to `[cell_min, cell_max]`).
pub(crate) fn extract_manifold_surface_nets_rectilinear<F>(
    grid: &RectilinearSurfaceNetsGrid<'_>,
    mut place_cycle_vertex: F,
) -> (Vec<Vec3>, Vec<Face>)
where
    F: FnMut(usize, usize, usize, &[(Vec3, Vec3)], Vec3, Vec3) -> Vec3,
{
    let coords = GridCoords::Rectilinear {
        xs: grid.xs,
        ys: grid.ys,
        zs: grid.zs,
    };
    extract_manifold_surface_nets_core(
        &coords,
        grid.phi,
        grid.mat_grid,
        (0.0, 1.0),
        |x, y, z, local_crossings, cell_min, cell_max| {
            let cell_ext = cell_max - cell_min;
            let mut world_crossings: [(Vec3, Vec3); 12] = [(Vec3::ZERO, Vec3::ZERO); 12];
            let count = local_crossings.len().min(12);
            for i in 0..count {
                let (lp, dir) = local_crossings[i];
                world_crossings[i] = (cell_min + cell_ext * lp, dir);
            }
            let pos = place_cycle_vertex(x, y, z, &world_crossings[..count], cell_min, cell_max);
            if pos.is_finite() {
                pos.clamp(cell_min, cell_max)
            } else {
                (cell_min + cell_max) * 0.5
            }
        },
    )
}

fn extract_manifold_surface_nets_core<F>(
    coords: &GridCoords<'_>,
    phi: &[f32],
    mat_grid: &[PaletteIndex],
    edge_t_bounds: (f32, f32),
    mut place_world_vertex: F,
) -> (Vec<Vec3>, Vec<Face>)
where
    F: FnMut(usize, usize, usize, &[(Vec3, Vec3)], Vec3, Vec3) -> Vec3,
{
    let (nx, ny, nz) = coords.dims();
    if nx < 3 || ny < 3 || nz < 3 {
        return (Vec::new(), Vec::new());
    }
    let cx_len = nx - 1;
    let cy_len = ny - 1;
    let cz_len = nz - 1;
    let cell_idx = |x: usize, y: usize, z: usize| -> usize { (z * cy_len + y) * cx_len + x };

    let mut cell_slot: Vec<u32> = vec![u32::MAX; cx_len * cy_len * cz_len];
    let mut active_edge_verts: Vec<[u32; 12]> = Vec::new();
    let mut vertices: Vec<Vec3> = Vec::new();

    // Step 1: Decompose every sign-changing cell into disjoint simple surface cycles using
    // consistent face-saddle arcs, placing 1 dual vertex per cycle.
    for z in 0..cz_len {
        for y in 0..cy_len {
            for x in 0..cx_len {
                let mut vals = [0.0_f32; 8];
                let mut mask = 0u8;
                for (ci, &[dx, dy, dz]) in CELL_CORNERS.iter().enumerate() {
                    let v = phi[coords.idx(x + dx, y + dy, z + dz)];
                    vals[ci] = v;
                    if v < 0.0 {
                        mask |= 1 << ci;
                    }
                }
                if mask == 0 || mask == 0xFF {
                    continue;
                }

                // Build 2-regular adjacency among the cell's sign-changing local edges.
                let mut adj = [[u8::MAX; 2]; 12];
                let mut deg = [0u8; 12];
                let mut active_edge_mask = 0u16;
                for &(fcorners, fedges) in &CELL_FACES {
                    let fvals = [
                        vals[fcorners[0]],
                        vals[fcorners[1]],
                        vals[fcorners[2]],
                        vals[fcorners[3]],
                    ];
                    let (arcs, arc_count) = face_sign_arcs(fvals);
                    for &(sa, sb) in &arcs[..arc_count] {
                        let ea = fedges[sa];
                        let eb = fedges[sb];
                        active_edge_mask |= (1u16 << ea) | (1u16 << eb);
                        if (deg[ea] as usize) < 2 {
                            adj[ea][deg[ea] as usize] = eb as u8;
                            deg[ea] += 1;
                        }
                        if (deg[eb] as usize) < 2 {
                            adj[eb][deg[eb] as usize] = ea as u8;
                            deg[eb] += 1;
                        }
                    }
                }

                let cell_min = coords.point(x, y, z);
                let cell_max = coords.point(x + 1, y + 1, z + 1);
                let mut edge_verts = [u32::MAX; 12];
                let mut visited = 0u16;
                let mut cell_cycle_vids = [0usize; 4];
                let mut cycle_count = 0usize;

                for start_e in 0..12 {
                    if (active_edge_mask & (1u16 << start_e)) == 0
                        || (visited & (1u16 << start_e)) != 0
                    {
                        continue;
                    }
                    // Walk the simple cycle containing `start_e`.
                    let mut cycle_edges = [0usize; 12];
                    let mut c_len = 0usize;
                    let mut curr = start_e;
                    let mut prev = usize::MAX;
                    while c_len < 12 && (visited & (1u16 << curr)) == 0 {
                        visited |= 1u16 << curr;
                        cycle_edges[c_len] = curr;
                        c_len += 1;
                        let n0 = adj[curr][0] as usize;
                        let n1 = adj[curr][1] as usize;
                        let next = if n0 != usize::MAX
                            && n0 != prev
                            && (visited & (1u16 << n0)) == 0
                        {
                            n0
                        } else if n1 != usize::MAX && n1 != prev && (visited & (1u16 << n1)) == 0 {
                            n1
                        } else {
                            break;
                        };
                        prev = curr;
                        curr = next;
                    }

                    let mut crossings: [(Vec3, Vec3); 12] = [(Vec3::ZERO, Vec3::ZERO); 12];
                    for (ci, &e) in cycle_edges[..c_len].iter().enumerate() {
                        let (c0, c1) = CELL_EDGES[e];
                        let v0 = vals[c0];
                        let v1 = vals[c1];
                        let denom = v1 - v0;
                        let t = if denom.abs() > 1e-8 {
                            (-v0 / denom).clamp(edge_t_bounds.0, edge_t_bounds.1)
                        } else {
                            0.5
                        };
                        let o0 = CELL_CORNERS[c0];
                        let o1 = CELL_CORNERS[c1];
                        let p0 = Vec3::new(o0[0] as f32, o0[1] as f32, o0[2] as f32);
                        let p1 = Vec3::new(o1[0] as f32, o1[1] as f32, o1[2] as f32);
                        let pos = p0.lerp(p1, t);
                        let dir = if v0 < 0.0 { p1 - p0 } else { p0 - p1 }.normalize_or_zero();
                        crossings[ci] = (pos, dir);
                    }

                    let world_p =
                        place_world_vertex(x, y, z, &crossings[..c_len], cell_min, cell_max);
                    let vid = vertices.len();
                    vertices.push(world_p);
                    if cycle_count < 4 {
                        cell_cycle_vids[cycle_count] = vid;
                        cycle_count += 1;
                    }
                    for &e in &cycle_edges[..c_len] {
                        edge_verts[e] = vid as u32;
                    }
                }

                // If a cell has 2+ cycles, nudge coincident vertices slightly apart to prevent zero-area slivers.
                if cycle_count >= 2 {
                    let center = (cell_min + cell_max) * 0.5;
                    let min_step = (cell_max - cell_min).min_element().max(1e-5);
                    let min_sep_sq = (min_step * 0.05).powi(2);
                    for i in 0..cycle_count {
                        for j in (i + 1)..cycle_count {
                            let va = vertices[cell_cycle_vids[i]];
                            let vb = vertices[cell_cycle_vids[j]];
                            if va.distance_squared(vb) < min_sep_sq {
                                let dir = (va - center).normalize_or_zero();
                                let shift = if dir.length_squared() > 1e-6 {
                                    dir
                                } else {
                                    Vec3::X
                                } * (min_step * 0.05);
                                vertices[cell_cycle_vids[i]] =
                                    (va + shift).clamp(cell_min, cell_max);
                                vertices[cell_cycle_vids[j]] =
                                    (vb - shift).clamp(cell_min, cell_max);
                            }
                        }
                    }
                }

                let slot = active_edge_verts.len() as u32;
                active_edge_verts.push(edge_verts);
                cell_slot[cell_idx(x, y, z)] = slot;
            }
        }
    }

    if vertices.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let lookup_vert = |x: usize, y: usize, z: usize, local_edge: usize| -> Option<usize> {
        let slot = cell_slot[cell_idx(x, y, z)];
        if slot == u32::MAX {
            return None;
        }
        let vid = active_edge_verts[slot as usize][local_edge];
        (vid != u32::MAX).then_some(vid as usize)
    };

    // Step 2: Emit 1 outward CCW quad per sign-changing interior grid edge, tagging each quad side
    // with the exact grid face and face-edge slot it corresponds to.
    let mut quads: Vec<EmittedQuad> = Vec::new();

    // X-directed grid edges `(x, y, z) -> (x+1, y, z)`
    for z in 1..cz_len {
        for y in 1..cy_len {
            for x in 0..cx_len {
                let d0 = phi[coords.idx(x, y, z)];
                let d1 = phi[coords.idx(x + 1, y, z)];
                if (d0 < 0.0) == (d1 < 0.0) {
                    continue;
                }
                let (Some(v0), Some(v1), Some(v2), Some(v3)) = (
                    lookup_vert(x, y - 1, z - 1, 3),
                    lookup_vert(x, y, z - 1, 2),
                    lookup_vert(x, y, z, 0),
                    lookup_vert(x, y - 1, z, 1),
                ) else {
                    continue;
                };
                let mat = if d0 < 0.0 {
                    mat_grid[coords.idx(x, y, z)]
                } else {
                    mat_grid[coords.idx(x + 1, y, z)]
                };
                let sf_fwd = [
                    (1u8, x, y, z - 1, 2u8),
                    (2u8, x, y, z, 0u8),
                    (1u8, x, y, z, 0u8),
                    (2u8, x, y - 1, z, 2u8),
                ];
                if d0 < 0.0 {
                    quads.push(EmittedQuad {
                        verts: [v0, v1, v2, v3],
                        side_faces: sf_fwd,
                        material: mat,
                    });
                } else {
                    quads.push(EmittedQuad {
                        verts: [v0, v3, v2, v1],
                        side_faces: [sf_fwd[3], sf_fwd[2], sf_fwd[1], sf_fwd[0]],
                        material: mat,
                    });
                }
            }
        }
    }

    // Y-directed grid edges `(x, y, z) -> (x, y+1, z)`
    for z in 1..cz_len {
        for y in 0..cy_len {
            for x in 1..cx_len {
                let d0 = phi[coords.idx(x, y, z)];
                let d1 = phi[coords.idx(x, y + 1, z)];
                if (d0 < 0.0) == (d1 < 0.0) {
                    continue;
                }
                let (Some(v0), Some(v1), Some(v2), Some(v3)) = (
                    lookup_vert(x - 1, y, z - 1, 7),
                    lookup_vert(x - 1, y, z, 5),
                    lookup_vert(x, y, z, 4),
                    lookup_vert(x, y, z - 1, 6),
                ) else {
                    continue;
                };
                let mat = if d0 < 0.0 {
                    mat_grid[coords.idx(x, y, z)]
                } else {
                    mat_grid[coords.idx(x, y + 1, z)]
                };
                let sf_fwd = [
                    (2u8, x - 1, y, z, 1u8),
                    (0u8, x, y, z, 3u8),
                    (2u8, x, y, z, 3u8),
                    (0u8, x, y, z - 1, 1u8),
                ];
                if d0 < 0.0 {
                    quads.push(EmittedQuad {
                        verts: [v0, v1, v2, v3],
                        side_faces: sf_fwd,
                        material: mat,
                    });
                } else {
                    quads.push(EmittedQuad {
                        verts: [v0, v3, v2, v1],
                        side_faces: [sf_fwd[3], sf_fwd[2], sf_fwd[1], sf_fwd[0]],
                        material: mat,
                    });
                }
            }
        }
    }

    // Z-directed grid edges `(x, y, z) -> (x, y, z+1)`
    for z in 0..cz_len {
        for y in 1..cy_len {
            for x in 1..cx_len {
                let d0 = phi[coords.idx(x, y, z)];
                let d1 = phi[coords.idx(x, y, z + 1)];
                if (d0 < 0.0) == (d1 < 0.0) {
                    continue;
                }
                let (Some(v0), Some(v1), Some(v2), Some(v3)) = (
                    lookup_vert(x - 1, y - 1, z, 11),
                    lookup_vert(x, y - 1, z, 10),
                    lookup_vert(x, y, z, 8),
                    lookup_vert(x - 1, y, z, 9),
                ) else {
                    continue;
                };
                let mat = if d0 < 0.0 {
                    mat_grid[coords.idx(x, y, z)]
                } else {
                    mat_grid[coords.idx(x, y, z + 1)]
                };
                let sf_fwd = [
                    (0u8, x, y - 1, z, 2u8),
                    (1u8, x, y, z, 3u8),
                    (0u8, x, y, z, 0u8),
                    (1u8, x - 1, y, z, 1u8),
                ];
                if d0 < 0.0 {
                    quads.push(EmittedQuad {
                        verts: [v0, v1, v2, v3],
                        side_faces: sf_fwd,
                        material: mat,
                    });
                } else {
                    quads.push(EmittedQuad {
                        verts: [v0, v3, v2, v1],
                        side_faces: [sf_fwd[3], sf_fwd[2], sf_fwd[1], sf_fwd[0]],
                        material: mat,
                    });
                }
            }
        }
    }

    if quads.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // Step 3: Detect any rare double-saddle colliding edges (incidence > 2) where both adjacent
    // cells merged both arcs of a shared checkerboard face into one cycle, and separate each
    // arc through its own midpoint vertex on that grid face so every edge has degree == 2.
    let mut edge_counts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    for q in &quads {
        for k in 0..4 {
            let a = q.verts[k];
            let b = q.verts[(k + 1) % 4];
            let key = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }

    let has_colliding = edge_counts.values().any(|&c| c > 2);
    if !has_colliding {
        let faces = quads
            .into_iter()
            .map(|q| Face::new(q.verts.to_vec(), q.material))
            .collect();
        return (vertices, faces);
    }

    let mut arc_midpoint_vert: BTreeMap<GridFaceArcKey, usize> = BTreeMap::new();
    let mut resolve_side_arc_mid =
        |verts: &mut Vec<Vec3>, side: (u8, usize, usize, usize, u8)| -> usize {
            let (axis, fx, fy, fz, slot) = side;
            let corners = match axis {
                0 => [
                    (fx, fy, fz),
                    (fx, fy, fz + 1),
                    (fx, fy + 1, fz + 1),
                    (fx, fy + 1, fz),
                ],
                1 => [
                    (fx, fy, fz),
                    (fx + 1, fy, fz),
                    (fx + 1, fy, fz + 1),
                    (fx, fy, fz + 1),
                ],
                _ => [
                    (fx, fy, fz),
                    (fx + 1, fy, fz),
                    (fx + 1, fy + 1, fz),
                    (fx, fy + 1, fz),
                ],
            };
            let fvals = [
                phi[coords.idx(corners[0].0, corners[0].1, corners[0].2)],
                phi[coords.idx(corners[1].0, corners[1].1, corners[1].2)],
                phi[coords.idx(corners[2].0, corners[2].1, corners[2].2)],
                phi[coords.idx(corners[3].0, corners[3].1, corners[3].2)],
            ];
            let (arcs, arc_count) = face_sign_arcs(fvals);
            let slot_usize = slot as usize;
            let mut chosen_arc_idx = 0u8;
            let mut chosen_arc = arcs[0];
            for (ai, &arc) in arcs[..arc_count].iter().enumerate() {
                if arc.0 == slot_usize || arc.1 == slot_usize {
                    chosen_arc_idx = ai as u8;
                    chosen_arc = arc;
                    break;
                }
            }
            let key = GridFaceArcKey {
                axis,
                fx,
                fy,
                fz,
                arc_idx: chosen_arc_idx,
            };
            *arc_midpoint_vert.entry(key).or_insert_with(|| {
                let p = face_arc_world_midpoint(coords, corners, fvals, chosen_arc);
                let id = verts.len();
                verts.push(p);
                id
            })
        };

    let mut faces: Vec<Face> = Vec::with_capacity(quads.len());
    for q in quads {
        let mut poly: Vec<usize> = Vec::with_capacity(8);
        for k in 0..4 {
            let a = q.verts[k];
            let b = q.verts[(k + 1) % 4];
            poly.push(a);
            let key = if a < b { (a, b) } else { (b, a) };
            if edge_counts.get(&key).copied().unwrap_or(0) > 2 {
                let mid = resolve_side_arc_mid(&mut vertices, q.side_faces[k]);
                poly.push(mid);
            }
        }
        if poly.len() == 4 {
            faces.push(Face::new(poly, q.material));
        } else {
            // Fan-triangulate 5..8-gon from its centroid vertex so every edge remains strictly 2-manifold.
            let mut sum = Vec3::ZERO;
            for &vi in &poly {
                sum += vertices[vi];
            }
            let center_id = vertices.len();
            vertices.push(sum / (poly.len() as f32));
            let n = poly.len();
            for i in 0..n {
                faces.push(Face::new(
                    vec![poly[i], poly[(i + 1) % n], center_id],
                    q.material,
                ));
            }
        }
    }

    (vertices, faces)
}

/// Computes the same triangle aspect-quality metric `area / perim^2` used by `validate_mesh_topology`.
#[inline]
pub(crate) fn tri_quality(a: Vec3, b: Vec3, c: Vec3) -> f32 {
    let area2 = (b - a).cross(c - a).length();
    if !area2.is_finite() || area2 <= 1e-12 {
        return 0.0;
    }
    let perim = a.distance(b) + b.distance(c) + c.distance(a);
    if perim > 1e-9 {
        (0.5 * area2) / (perim * perim)
    } else {
        0.0
    }
}

/// Rotates quad vertex ordering `[v0, v1, v2, v3] -> [v1, v2, v3, v0]` whenever the alternate
/// triangulation diagonal yields strictly higher minimum triangle quality, eliminating sliver
/// fan-triangulation diagonals while preserving exact quad topology and outward CCW winding.
pub(crate) fn optimize_quad_diagonals(mesh: &mut PolyMesh) {
    let verts = &mesh.vertices;
    for face in &mut mesh.faces {
        if face.vertices.len() != 4 {
            continue;
        }
        let (v0, v1, v2, v3) = (
            face.vertices[0],
            face.vertices[1],
            face.vertices[2],
            face.vertices[3],
        );
        let (Some(&p0), Some(&p1), Some(&p2), Some(&p3)) =
            (verts.get(v0), verts.get(v1), verts.get(v2), verts.get(v3))
        else {
            continue;
        };
        let qa = tri_quality(p0, p1, p2).min(tri_quality(p0, p2, p3));
        let qb = tri_quality(p1, p2, p3).min(tri_quality(p1, p3, p0));
        if qb > qa + 1e-6 {
            face.vertices.rotate_left(1);
            if face.uvs.len() == 4 {
                face.uvs.rotate_left(1);
            }
        }
    }
}

/// Returns vertex-connected face components of `mesh`.
pub(crate) fn mesh_connected_face_components(mesh: &PolyMesh) -> Vec<Vec<usize>> {
    let fcount = mesh.faces.len();
    if fcount == 0 {
        return Vec::new();
    }
    let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); mesh.vertices.len()];
    for (fi, face) in mesh.faces.iter().enumerate() {
        for &vi in &face.vertices {
            if let Some(list) = vert_faces.get_mut(vi) {
                list.push(fi);
            }
        }
    }
    let mut visited = vec![false; fcount];
    let mut components = Vec::new();
    let mut queue = VecDeque::new();
    for seed in 0..fcount {
        if visited[seed] || mesh.faces[seed].vertices.len() < 3 {
            continue;
        }
        visited[seed] = true;
        queue.push_back(seed);
        let mut comp = Vec::new();
        while let Some(fi) = queue.pop_front() {
            comp.push(fi);
            for &vi in &mesh.faces[fi].vertices {
                if let Some(adj) = vert_faces.get(vi) {
                    for &nfi in adj {
                        if !visited[nfi] && mesh.faces[nfi].vertices.len() >= 3 {
                            visited[nfi] = true;
                            queue.push_back(nfi);
                        }
                    }
                }
            }
        }
        components.push(comp);
    }
    components
}

/// Sliver-safe volume-preserving Taubin smoothing: skips/damps per-vertex displacement whenever a
/// proposed move would invert a face normal or create a degenerate/sliver triangle (`quality < 1.2e-3`).
pub(crate) fn apply_sliver_safe_taubin_smoothing(
    mesh: &mut PolyMesh,
    mutable_verts: Option<&BTreeSet<usize>>,
    iterations: u32,
    lambda: f32,
    preserve_volume: bool,
) {
    if iterations == 0 || mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return;
    }
    let n = mesh.vertices.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut inc_faces: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (fi, face) in mesh.faces.iter().enumerate() {
        let flen = face.vertices.len();
        if flen < 3 {
            continue;
        }
        for i in 0..flen {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % flen];
            if a < n && !inc_faces[a].contains(&fi) {
                inc_faces[a].push(fi);
            }
            if a < n && b < n && a != b {
                if !adj[a].contains(&b) {
                    adj[a].push(b);
                }
                if !adj[b].contains(&a) {
                    adj[b].push(a);
                }
            }
        }
    }

    let lam = lambda.clamp(0.05, 0.9);
    let mu = -(lam + 0.03).min(0.93);
    let factors: &[f32] = if preserve_volume { &[lam, mu] } else { &[lam] };
    const MIN_SAFE_QUALITY: f32 = 1.5e-3;

    let mut next_pos = mesh.vertices.clone();
    for _ in 0..iterations {
        for &factor in factors {
            next_pos.copy_from_slice(&mesh.vertices);
            for vi in 0..n {
                if let Some(allowed) = mutable_verts {
                    if !allowed.contains(&vi) {
                        continue;
                    }
                }
                let nbrs = &adj[vi];
                if nbrs.is_empty() {
                    continue;
                }
                let mut avg = Vec3::ZERO;
                for &ni in nbrs {
                    avg += mesh.vertices[ni];
                }
                avg /= nbrs.len() as f32;
                let old_p = mesh.vertices[vi];
                let delta = (avg - old_p) * factor;
                if !delta.is_finite() || delta.length_squared() <= 1e-16 {
                    continue;
                }

                // Backtrack step scale (1.0, 0.5, 0.25) if any incident face degrades below sliver threshold.
                let mut accepted = old_p;
                for scale in [1.0_f32, 0.5, 0.25] {
                    let cand = old_p + delta * scale;
                    if !cand.is_finite() {
                        continue;
                    }
                    let mut ok = true;
                    for &fi in &inc_faces[vi] {
                        let fv = &mesh.faces[fi].vertices;
                        let flen = fv.len();
                        if flen < 3 {
                            continue;
                        }
                        let p_at = |idx: usize, use_cand: bool| -> Vec3 {
                            let id = fv[idx];
                            if use_cand && id == vi {
                                cand
                            } else {
                                mesh.vertices[id]
                            }
                        };
                        let old_q_fn = || -> f32 {
                            if flen == 4 {
                                let qa =
                                    tri_quality(p_at(0, false), p_at(1, false), p_at(2, false))
                                        .min(tri_quality(
                                            p_at(0, false),
                                            p_at(2, false),
                                            p_at(3, false),
                                        ));
                                let qb =
                                    tri_quality(p_at(1, false), p_at(2, false), p_at(3, false))
                                        .min(tri_quality(
                                            p_at(1, false),
                                            p_at(3, false),
                                            p_at(0, false),
                                        ));
                                qa.max(qb)
                            } else {
                                let mut mq = f32::INFINITY;
                                for k in 1..(flen - 1) {
                                    mq = mq.min(tri_quality(
                                        p_at(0, false),
                                        p_at(k, false),
                                        p_at(k + 1, false),
                                    ));
                                }
                                mq
                            }
                        };
                        let new_q_fn = || -> f32 {
                            if flen == 4 {
                                let qa = tri_quality(p_at(0, true), p_at(1, true), p_at(2, true))
                                    .min(tri_quality(p_at(0, true), p_at(2, true), p_at(3, true)));
                                let qb = tri_quality(p_at(1, true), p_at(2, true), p_at(3, true))
                                    .min(tri_quality(p_at(1, true), p_at(3, true), p_at(0, true)));
                                qa.max(qb)
                            } else {
                                let mut mq = f32::INFINITY;
                                for k in 1..(flen - 1) {
                                    mq = mq.min(tri_quality(
                                        p_at(0, true),
                                        p_at(k, true),
                                        p_at(k + 1, true),
                                    ));
                                }
                                mq
                            }
                        };
                        let old_q = old_q_fn();
                        let new_q = new_q_fn();
                        if new_q < MIN_SAFE_QUALITY && new_q < old_q {
                            ok = false;
                            break;
                        }
                        // Reject normal inversion against original face normal.
                        let old_n = (p_at(1, false) - p_at(0, false))
                            .cross(p_at(2, false) - p_at(0, false))
                            .normalize_or_zero();
                        let new_n = (p_at(1, true) - p_at(0, true))
                            .cross(p_at(2, true) - p_at(0, true))
                            .normalize_or_zero();
                        if old_n.length_squared() > 0.5 && new_n.dot(old_n) < 0.1 {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        accepted = cand;
                        break;
                    }
                }
                next_pos[vi] = accepted;
            }
            mesh.vertices.copy_from_slice(&next_pos);
        }
    }
    optimize_quad_diagonals(mesh);
    mesh.invalidate_bounds();
}

/// Relaxes ONLY vertices incident to sliver/degenerate triangles (`quality < min_quality`) toward
/// their 1-ring neighbor centroid whenever doing so strictly improves minimum incident triangle
/// quality while preserving outward normal orientation, leaving all clean regions completely intact (`#24`).
pub(crate) fn relax_sliver_vertices(mesh: &mut PolyMesh, min_quality: f32, max_passes: usize) {
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return;
    }
    optimize_quad_diagonals(mesh);

    let n = mesh.vertices.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut inc_faces: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (fi, face) in mesh.faces.iter().enumerate() {
        let flen = face.vertices.len();
        if flen < 3 {
            continue;
        }
        for i in 0..flen {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % flen];
            if a < n && !inc_faces[a].contains(&fi) {
                inc_faces[a].push(fi);
            }
            if a < n && b < n && a != b {
                if !adj[a].contains(&b) {
                    adj[a].push(b);
                }
                if !adj[b].contains(&a) {
                    adj[b].push(a);
                }
            }
        }
    }

    let face_min_quality =
        |verts: &[Vec3], fv: &[usize], override_v: Option<(usize, Vec3)>| -> f32 {
            let flen = fv.len();
            if flen < 3 {
                return 1.0;
            }
            let get_p = |idx: usize| -> Vec3 {
                let id = fv[idx];
                if let Some((ov, op)) = override_v {
                    if id == ov {
                        return op;
                    }
                }
                verts[id]
            };
            if flen == 4 {
                let qa = tri_quality(get_p(0), get_p(1), get_p(2)).min(tri_quality(
                    get_p(0),
                    get_p(2),
                    get_p(3),
                ));
                let qb = tri_quality(get_p(1), get_p(2), get_p(3)).min(tri_quality(
                    get_p(1),
                    get_p(3),
                    get_p(0),
                ));
                qa.max(qb)
            } else {
                let mut mq = f32::INFINITY;
                for k in 1..(flen - 1) {
                    mq = mq.min(tri_quality(get_p(0), get_p(k), get_p(k + 1)));
                }
                mq
            }
        };

    for _ in 0..max_passes {
        let mut sliver_verts: BTreeSet<usize> = BTreeSet::new();
        for face in &mesh.faces {
            if face.vertices.len() < 3 {
                continue;
            }
            if face_min_quality(&mesh.vertices, &face.vertices, None) < min_quality {
                for &vi in &face.vertices {
                    if vi < n {
                        sliver_verts.insert(vi);
                    }
                }
            }
        }
        if sliver_verts.is_empty() {
            break;
        }

        let mut moved_any = false;
        for vi in sliver_verts {
            let nbrs = &adj[vi];
            if nbrs.is_empty() {
                continue;
            }
            let mut avg = Vec3::ZERO;
            for &ni in nbrs {
                avg += mesh.vertices[ni];
            }
            avg /= nbrs.len() as f32;
            let old_p = mesh.vertices[vi];

            let mut old_min_q = f32::INFINITY;
            for &fi in &inc_faces[vi] {
                old_min_q = old_min_q.min(face_min_quality(
                    &mesh.vertices,
                    &mesh.faces[fi].vertices,
                    None,
                ));
            }

            let mut best_p = old_p;
            let mut best_q = old_min_q;
            for w in [0.15_f32, 0.30, 0.50, 0.70, 0.85, 1.0] {
                let cand = old_p.lerp(avg, w);
                if !cand.is_finite() {
                    continue;
                }
                let mut cand_min_q = f32::INFINITY;
                let mut oriented_ok = true;
                for &fi in &inc_faces[vi] {
                    let fv = &mesh.faces[fi].vertices;
                    let flen = fv.len();
                    if flen < 3 {
                        continue;
                    }
                    let q = face_min_quality(&mesh.vertices, fv, Some((vi, cand)));
                    cand_min_q = cand_min_q.min(q);

                    let p_at = |idx: usize, use_cand: bool| -> Vec3 {
                        let id = fv[idx];
                        if use_cand && id == vi {
                            cand
                        } else {
                            mesh.vertices[id]
                        }
                    };
                    let mut old_n = Vec3::ZERO;
                    let mut new_n = Vec3::ZERO;
                    for k in 1..(flen - 1) {
                        old_n += (p_at(k, false) - p_at(0, false))
                            .cross(p_at(k + 1, false) - p_at(0, false));
                        new_n += (p_at(k, true) - p_at(0, true))
                            .cross(p_at(k + 1, true) - p_at(0, true));
                    }
                    let old_len_sq = old_n.length_squared();
                    let new_len_sq = new_n.length_squared();
                    if old_len_sq > 1e-12
                        && (new_len_sq <= 1e-14 || old_n.normalize().dot(new_n.normalize()) < 0.05)
                    {
                        oriented_ok = false;
                        break;
                    }
                }
                if oriented_ok && cand_min_q > best_q + 1e-6 {
                    best_q = cand_min_q;
                    best_p = cand;
                }
            }

            if best_q > old_min_q + 1e-6 {
                mesh.vertices[vi] = best_p;
                moved_any = true;
            }
        }
        optimize_quad_diagonals(mesh);
        if !moved_any {
            break;
        }
    }
    mesh.invalidate_bounds();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::npr::validate_mesh_topology;
    use crate::mesh::ops::topology::count_mesh_boundary_edges;

    fn extract_and_validate(nx: usize, ny: usize, nz: usize, phi: &[f32]) -> PolyMesh {
        let mat_grid = vec![PaletteIndex::DEFAULT_ACTIVE; nx * ny * nz];
        let grid = SurfaceNetsGrid {
            nx,
            ny,
            nz,
            phi,
            mat_grid: &mat_grid,
            origin: Vec3::ZERO,
            step: Vec3::splat(0.1),
        };
        let (verts, faces) = extract_manifold_surface_nets(&grid, |_, _, _, crossings| {
            let sum: Vec3 = crossings.iter().map(|(p, _)| *p).sum();
            sum / (crossings.len().max(1) as f32)
        });
        let mut mesh = PolyMesh::from_geometry(verts, faces);
        optimize_quad_diagonals(&mut mesh);
        let rep = validate_mesh_topology(&mesh);
        let bnd = count_mesh_boundary_edges(&mesh);
        assert_eq!(
            rep.non_manifold_edges, 0,
            "expected 0 non-manifold edges: {rep:?}"
        );
        assert_eq!(bnd, 0, "expected 0 boundary edges");
        assert_eq!(
            rep.inconsistent_winding_edges, 0,
            "expected 0 inconsistent winding: {rep:?}"
        );
        assert_eq!(
            rep.inverted_shell_count, 0,
            "expected 0 inverted shells: {rep:?}"
        );
        assert_eq!(
            rep.degenerate_normals, 0,
            "expected 0 degenerate normals: {rep:?}"
        );
        assert_eq!(
            rep.sliver_triangles, 0,
            "expected 0 sliver triangles: {rep:?}"
        );
        assert!(rep.is_clean, "expected clean manifold mesh: {rep:?}");
        mesh
    }

    #[test]
    fn manifold_surface_nets_handles_checkerboard_and_diagonal_saddle_configurations() {
        // 6x6x6 grid with two diagonally touching cubes forming checkerboard face saddles AND
        // a double-saddle tunnel configuration (classic failure modes for Naive Surface Nets).
        let (nx, ny, nz) = (7, 7, 7);
        let idx = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
        let mut phi = vec![1.0_f32; nx * ny * nz];
        // Diagonal touching corners in XY plane (creates checkerboard face on z=2 and z=3)
        phi[idx(2, 2, 2)] = -1.0;
        phi[idx(3, 3, 2)] = -1.0;
        // Opposite diagonal in Z (3D body saddle)
        phi[idx(2, 3, 3)] = -0.8;
        phi[idx(3, 2, 3)] = -0.8;
        // Double-saddle bridge connecting two opposite corners through adjacent slices
        phi[idx(4, 2, 2)] = -1.0;
        phi[idx(4, 3, 2)] = -1.0;
        phi[idx(4, 2, 3)] = -1.0;
        phi[idx(4, 3, 3)] = -1.0;
        phi[idx(3, 3, 4)] = -0.9;
        phi[idx(2, 2, 4)] = -0.9;

        let mesh = extract_and_validate(nx, ny, nz, &phi);
        assert!(mesh.faces.len() >= 24);
    }

    #[test]
    fn manifold_surface_nets_handles_hollowed_thin_ellipsoid_shell_zero_non_manifold() {
        // Mirrors hollowed 1-voxel-thick spherical shell (the exact reproduction for #12 & #17).
        let (nx, ny, nz) = (15, 15, 15);
        let idx = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
        let mut phi = vec![1.0_f32; nx * ny * nz];
        let center = Vec3::splat(7.0);
        for z in 1..(nz - 1) {
            for y in 1..(ny - 1) {
                for x in 1..(nx - 1) {
                    let r = Vec3::new(x as f32, y as f32, z as f32).distance(center);
                    if (3.5..=4.5).contains(&r) {
                        phi[idx(x, y, z)] = -1.0;
                    }
                }
            }
        }
        let mesh = extract_and_validate(nx, ny, nz, &phi);
        assert!(mesh.faces.len() > 200);
    }
}
