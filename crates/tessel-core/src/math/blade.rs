//! Parametric Blade / Knife Construction Math (`M2` / `§2.1`).
//!
//! Builds a Low/Mid-Poly (~300–900 tris) knife or blade asset via Parametric Cross-Section Loft
//! (`u ∈ [0, 1]` base → tip, `v ∈ [0, 1]` cutting edge → spine) with:
//! - Grind profiles: `Flat`, `Saber`, `Hollow`, `Convex`, `DoubleEdgeDagger`
//! - Tip convergence profiles: `DropPoint`, `ClipPoint`, `Tanto` (sharp *yokote*), `SpearDagger`
//! - Distal taper `T(u) = T0 * (1 - u)^β`
//! - Optional symmetric tapered U-Groove *Fuller*, edge *Serration*, beveled *Guard/Bolster* (`k = 2`),
//!   and ergonomic *Superellipse* handle (`k ≈ 2.2..=2.8`) with finger choil and rivets.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{check_generated_triangle_limit, Face, PolyMesh};
use crate::palette::PaletteIndex;

use super::nano::{ensure_finite_f32, ensure_finite_vec3, lerp_f32, smoothstep, MATH_EPSILON};
use super::surface_deform::{generate_beveled_cube_mesh, BeveledCubeParams};

/// Blade cross-section grind profile (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BladeGrindKind {
    /// Full flat grind from edge (`v = 0`) to spine (`v = 1`).
    Flat,
    /// Saber grind: flat bevel up to `bevel_ratio`, parallel flats above.
    #[default]
    Saber,
    /// Concave hollow grind (`power ∈ [1.3, 2.2]`).
    Hollow { power: f32 },
    /// Convex apple-seed grind (`power ∈ [0.4, 0.8]`).
    Convex { power: f32 },
    /// Symmetric double-edge dagger: peak thickness at `v = 0.5`, sharp at `v = 0` and `v = 1`.
    DoubleEdgeDagger,
}

impl BladeGrindKind {
    /// Parses a canonical grind profile string with optional `power` override for `hollow`/`convex` (`D09-08`).
    pub fn parse(raw: &str, power_override: Option<f32>) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "flat" => Some(Self::Flat),
            "saber" => Some(Self::Saber),
            "hollow" => Some(Self::Hollow {
                power: power_override.unwrap_or(1.75),
            }),
            "convex" => Some(Self::Convex {
                power: power_override.unwrap_or(0.6),
            }),
            "dagger" | "double_edge" | "double_edge_dagger" => Some(Self::DoubleEdgeDagger),
            _ => None,
        }
    }
}

/// Blade tip silhouette / convergence profile (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BladeTipKind {
    #[default]
    DropPoint,
    ClipPoint,
    Tanto,
    SpearDagger,
}

impl BladeTipKind {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "drop" | "drop_point" | "drop-point" => Some(Self::DropPoint),
            "clip" | "clip_point" | "clip-point" | "bowie" => Some(Self::ClipPoint),
            "tanto" => Some(Self::Tanto),
            "spear" | "dagger" | "spear_dagger" | "spear-dagger" => Some(Self::SpearDagger),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DropPoint => "drop_point",
            Self::ClipPoint => "clip_point",
            Self::Tanto => "tanto",
            Self::SpearDagger => "spear_dagger",
        }
    }
}

/// Optional symmetric fuller (blood groove) carved into both blade flats (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BladeFullerParams {
    pub u_start: f32,
    pub u_end: f32,
    pub v_center: f32,
    pub v_half_width: f32,
    pub depth_ratio: f32,
}

impl Default for BladeFullerParams {
    fn default() -> Self {
        Self {
            u_start: 0.08,
            u_end: 0.68,
            v_center: 0.72,
            v_half_width: 0.14,
            depth_ratio: 0.35,
        }
    }
}

/// Optional serrated teeth along the base section of the cutting edge (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BladeSerrationParams {
    pub u_start: f32,
    pub u_end: f32,
    pub tooth_count: u32,
    pub tooth_amplitude: f32,
}

impl Default for BladeSerrationParams {
    fn default() -> Self {
        Self {
            u_start: 0.05,
            u_end: 0.35,
            tooth_count: 6,
            tooth_amplitude: 0.008,
        }
    }
}

/// Complete parametric knife/blade specification (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BladeParams {
    /// Blade length along `+X` in meters (e.g. `0.22`).
    pub length: f32,
    /// Maximum blade height (edge-to-spine) along `Y` in meters (e.g. `0.045`).
    pub width: f32,
    /// Maximum spine thickness `T0` along `Z` in meters (e.g. `0.006`).
    pub spine_thickness: f32,
    /// Distal taper exponent `β` in `T(u) = T0 * (1 - u)^β` (`0.1..=3.0`, default `0.45`).
    pub distal_taper_beta: f32,
    pub grind: BladeGrindKind,
    /// Normalized grind-line height `v_bevel ∈ [0.15, 1.0]` for `Saber`/`Hollow`/`Convex`.
    pub bevel_ratio: f32,
    pub tip: BladeTipKind,
    /// Longitudinal loft stations along `u` (`6..=48`, default `16`).
    pub length_segments: u32,
    /// Cross-section stations along `v` (`4..=16`, default `6`).
    pub width_segments: u32,
    pub fuller: Option<BladeFullerParams>,
    pub serration: Option<BladeSerrationParams>,
    pub include_guard: bool,
    pub guard_half_extents: Vec3,
    pub guard_bevel_radius: f32,
    pub include_handle: bool,
    pub handle_length: f32,
    pub handle_half_height: f32,
    pub handle_half_width: f32,
    /// Superellipse cross-section exponent for ergonomic handle (`2.2..=2.8`, default `2.5`).
    pub handle_superellipse_k: f32,
    pub blade_material: PaletteIndex,
    pub guard_material: PaletteIndex,
    pub handle_material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

impl Default for BladeParams {
    fn default() -> Self {
        Self {
            length: 0.24,
            width: 0.042,
            spine_thickness: 0.006,
            distal_taper_beta: 0.45,
            grind: BladeGrindKind::Saber,
            bevel_ratio: 0.55,
            tip: BladeTipKind::DropPoint,
            length_segments: 14,
            width_segments: 6,
            fuller: None,
            serration: None,
            include_guard: true,
            guard_half_extents: Vec3::new(0.008, 0.036, 0.014),
            guard_bevel_radius: 0.003,
            include_handle: true,
            handle_length: 0.125,
            handle_half_height: 0.017,
            handle_half_width: 0.011,
            handle_superellipse_k: 2.5,
            blade_material: PaletteIndex::DEFAULT_ACTIVE,
            guard_material: PaletteIndex::new(2).unwrap_or(PaletteIndex::DEFAULT_ACTIVE),
            handle_material: PaletteIndex::new(3).unwrap_or(PaletteIndex::DEFAULT_ACTIVE),
            max_triangles: None,
        }
    }
}

/// Evaluates blade profile `(y_edge, y_spine, thickness)` at normalized longitudinal position `u ∈ [0, 1]`.
pub fn eval_blade_profile_u(params: &BladeParams, u: f32) -> (f32, f32, f32) {
    let u = u.clamp(0.0, 1.0);
    let half_w = params.width * 0.5;
    let thickness = params.spine_thickness
        * (1.0 - u)
            .max(0.0)
            .powf(params.distal_taper_beta.clamp(0.1, 3.0));

    let (mut y_edge, y_spine) = match params.tip {
        BladeTipKind::DropPoint => {
            let y_tip = half_w * 0.25;
            let drop = smoothstep(0.62, 1.0, u);
            let belly = smoothstep(0.55, 1.0, u);
            let spine = lerp_f32(half_w, y_tip, drop * drop * 0.85 + drop * 0.15);
            let edge = lerp_f32(-half_w, y_tip, belly.powf(1.4));
            (edge, spine)
        }
        BladeTipKind::ClipPoint => {
            let y_tip = half_w * 0.35;
            let spine = if u <= 0.65 {
                half_w
            } else {
                let s = (u - 0.65) / 0.35;
                // Concave clip cutout dipping down to the sharp tip.
                lerp_f32(half_w, y_tip, s) - half_w * 0.18 * (std::f32::consts::PI * s).sin()
            };
            let belly = smoothstep(0.58, 1.0, u);
            let edge = lerp_f32(-half_w, y_tip, belly.powf(1.3));
            (edge, spine)
        }
        BladeTipKind::Tanto => {
            // Sharp yokote break at u = 0.78 on the edge; straight spine until tip.
            let y_tip = half_w * 0.85;
            let spine = lerp_f32(half_w, y_tip, smoothstep(0.85, 1.0, u));
            let edge = if u <= 0.78 {
                -half_w
            } else {
                let s = (u - 0.78) / 0.22;
                lerp_f32(-half_w, y_tip, s)
            };
            (edge, spine)
        }
        BladeTipKind::SpearDagger => {
            let taper = smoothstep(0.55, 1.0, u);
            let half = half_w * (1.0 - taper.powf(1.35));
            (-half, half)
        }
    };

    if let Some(serr) = params.serration {
        if u >= serr.u_start
            && u <= serr.u_end
            && serr.tooth_count > 0
            && serr.tooth_amplitude > 0.0
        {
            let span = (serr.u_end - serr.u_start).max(MATH_EPSILON);
            let local_u = (u - serr.u_start) / span;
            let env = smoothstep(0.0, 0.08, local_u) * smoothstep(0.0, 0.08, 1.0 - local_u);
            let wave = (std::f32::consts::PI * (serr.tooth_count as f32) * local_u)
                .sin()
                .abs();
            y_edge += serr.tooth_amplitude * env * wave;
        }
    }

    (y_edge, y_spine.max(y_edge), thickness)
}

/// Evaluates half-thickness `z(u, v) >= 0` across the blade cross-section (`v = 0` cutting edge,
/// `v = 1` spine) including grind profile and optional symmetric fuller U-groove (`§2.1`).
pub fn eval_blade_half_thickness(params: &BladeParams, u: f32, v: f32) -> f32 {
    let (_, _, t_u) = eval_blade_profile_u(params, u);
    let half_t = t_u * 0.5;
    let v = v.clamp(0.0, 1.0);
    let v_bevel = params.bevel_ratio.clamp(0.15, 1.0);

    let mut z = match params.grind {
        BladeGrindKind::Flat => half_t * v,
        BladeGrindKind::Saber => half_t * (v / v_bevel).clamp(0.0, 1.0),
        BladeGrindKind::Hollow { power } => {
            let p = power.clamp(1.3, 2.2);
            half_t * (v / v_bevel).clamp(0.0, 1.0).powf(p)
        }
        BladeGrindKind::Convex { power } => {
            let p = power.clamp(0.4, 0.8);
            half_t * (v / v_bevel).clamp(0.0, 1.0).powf(p)
        }
        BladeGrindKind::DoubleEdgeDagger => {
            let s = 1.0 - (2.0 * v - 1.0).abs();
            half_t * s.clamp(0.0, 1.0)
        }
    };

    if let Some(fuller) = params.fuller {
        if u > fuller.u_start && u < fuller.u_end && fuller.v_half_width > MATH_EPSILON {
            let u_norm = (u - fuller.u_start) / (fuller.u_end - fuller.u_start).max(MATH_EPSILON);
            let u_taper = smoothstep(0.0, 0.18, u_norm) * smoothstep(0.0, 0.18, 1.0 - u_norm);
            let r_v = (v - fuller.v_center).abs() / fuller.v_half_width;
            if r_v < 1.0 {
                let u_groove = (1.0 - r_v * r_v).max(0.0).sqrt();
                let groove_depth = half_t * fuller.depth_ratio.clamp(0.0, 0.7) * u_taper * u_groove;
                z = (z - groove_depth).max(half_t * 0.08);
            }
        }
    }

    z
}

fn append_mesh_into(target: &mut PolyMesh, other: &PolyMesh) {
    let base = target.vertices.len();
    target.vertices.extend_from_slice(&other.vertices);
    for face in &other.faces {
        let remapped: Vec<usize> = face.vertices.iter().map(|&i| i + base).collect();
        target
            .faces
            .push(Face::with_uvs(remapped, face.material, face.uvs.clone()));
    }
    for &(a, b) in &other.crease_edges {
        target.crease_edges.push((a + base, b + base));
    }
}

/// Generates an ergonomic Superellipse handle loft `(y/a)^k + (z/b)^k = 1` (`k ≈ 2.2..=2.8`) with
/// finger choil contour and raised bolster rivets along `-X` (`§2.1`).
fn generate_ergonomic_handle(params: &BladeParams, x_start: f32) -> PolyMesh {
    let segs_len = 8usize;
    let segs_ring = 10usize;
    let k = params.handle_superellipse_k.clamp(1.5, 4.0);
    let inv_k = 1.0 / k;

    let mut vertices = Vec::with_capacity((segs_len + 1) * segs_ring + 2);
    let mut faces = Vec::with_capacity(segs_len * segs_ring + segs_ring * 2);

    for i in 0..=segs_len {
        let u = i as f32 / segs_len as f32;
        let x = x_start - u * params.handle_length;
        // Subtle ergonomic palm swell at u ≈ 0.55 and finger choil notch near u ≈ 0.18.
        let choil = -0.14 * (-((u - 0.18) / 0.11).powi(2)).exp();
        let palm_swell = 0.16 * (std::f32::consts::PI * u).sin();
        let pommel_flare = 0.12 * smoothstep(0.82, 1.0, u);
        let h_y = params.handle_half_height * (1.0 + palm_swell + pommel_flare);
        let h_z = params.handle_half_width * (1.0 + 0.14 * (std::f32::consts::PI * u).sin());
        let y_shift = choil * params.handle_half_height;

        for j in 0..segs_ring {
            let theta = (j as f32 / segs_ring as f32) * std::f32::consts::TAU;
            let ct = theta.cos();
            let st = theta.sin();
            // Superellipse parametric point: sign(c)|c|^(2/k), sign(s)|s|^(2/k).
            let sy = st.signum() * st.abs().powf(2.0 * inv_k);
            let sz = ct.signum() * ct.abs().powf(2.0 * inv_k);
            let local_y = sy * h_y + if sy < 0.0 { y_shift } else { 0.0 };
            let local_z = sz * h_z;
            vertices.push(Vec3::new(x, local_y, local_z));
        }
    }

    for i in 0..segs_len {
        let ring_a = i * segs_ring;
        let ring_b = (i + 1) * segs_ring;
        let mid_x = x_start - (i as f32 + 0.5) / segs_len as f32 * params.handle_length;
        let center_mid = Vec3::new(mid_x, 0.0, 0.0);
        for j in 0..segs_ring {
            let j_next = (j + 1) % segs_ring;
            let v0 = ring_a + j;
            let v1 = ring_a + j_next;
            let v2 = ring_b + j_next;
            let v3 = ring_b + j;
            let out_hint =
                ((vertices[v0] + vertices[v1] + vertices[v2] + vertices[v3]) * 0.25) - center_mid;
            let n = (vertices[v1] - vertices[v0]).cross(vertices[v2] - vertices[v0]);
            let quad = if n.dot(out_hint) >= 0.0 {
                vec![v0, v1, v2, v3]
            } else {
                vec![v0, v3, v2, v1]
            };
            faces.push(Face::new(quad, params.handle_material));
        }
    }

    // Front cap (+X) and pommel cap (-X).
    let front_center = vertices.len();
    vertices.push(Vec3::new(x_start, 0.0, 0.0));
    for j in 0..segs_ring {
        let j_next = (j + 1) % segs_ring;
        let mut tri = [front_center, j, j_next];
        if (vertices[tri[1]] - vertices[tri[0]])
            .cross(vertices[tri[2]] - vertices[tri[0]])
            .x
            < 0.0
        {
            tri.swap(1, 2);
        }
        faces.push(Face::new(tri.to_vec(), params.handle_material));
    }

    let back_center = vertices.len();
    let back_ring = segs_len * segs_ring;
    vertices.push(Vec3::new(x_start - params.handle_length - 0.004, 0.0, 0.0));
    for j in 0..segs_ring {
        let j_next = (j + 1) % segs_ring;
        let mut tri = [back_center, back_ring + j_next, back_ring + j];
        if (vertices[tri[1]] - vertices[tri[0]])
            .cross(vertices[tri[2]] - vertices[tri[0]])
            .x
            > 0.0
        {
            tri.swap(1, 2);
        }
        faces.push(Face::new(tri.to_vec(), params.handle_material));
    }

    // Two subtle low-poly tang rivets on both ±Z handle faces.
    let mut handle = PolyMesh::from_geometry(vertices, faces);
    for u_rivet in [0.32f32, 0.72f32] {
        let rx = x_start - u_rivet * params.handle_length;
        let r_ext = Vec3::new(0.003, 0.003, params.handle_half_width * 1.18);
        if let Ok(rivet) = generate_beveled_cube_mesh(&BeveledCubeParams {
            center: Vec3::new(rx, 0.0, 0.0),
            half_extents: r_ext,
            bevel_radius: 0.001,
            profile_k: 2.0,
            edge_segments: 1,
            material: params.guard_material,
            max_triangles: None,
        }) {
            append_mesh_into(&mut handle, &rivet);
        }
    }

    handle
}

/// Generates a complete parametric Low/Mid-Poly blade/knife [`PolyMesh`] (`§2.1`).
pub fn generate_blade_mesh(params: &BladeParams) -> Result<PolyMesh, CoreError> {
    ensure_finite_f32(params.length)?;
    ensure_finite_f32(params.width)?;
    ensure_finite_f32(params.spine_thickness)?;
    ensure_finite_f32(params.distal_taper_beta)?;
    ensure_finite_f32(params.bevel_ratio)?;
    if let BladeGrindKind::Hollow { power } | BladeGrindKind::Convex { power } = params.grind {
        ensure_finite_f32(power)?;
    }
    if let Some(fuller) = params.fuller {
        ensure_finite_f32(fuller.u_start)?;
        ensure_finite_f32(fuller.u_end)?;
        ensure_finite_f32(fuller.v_center)?;
        ensure_finite_f32(fuller.v_half_width)?;
        ensure_finite_f32(fuller.depth_ratio)?;
        if fuller.v_half_width < 0.0 || fuller.depth_ratio < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    if let Some(serr) = params.serration {
        ensure_finite_f32(serr.u_start)?;
        ensure_finite_f32(serr.u_end)?;
        ensure_finite_f32(serr.tooth_amplitude)?;
        if serr.tooth_amplitude < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    if params.include_guard {
        ensure_finite_vec3(params.guard_half_extents)?;
        ensure_finite_f32(params.guard_bevel_radius)?;
        if params.guard_half_extents.min_element() <= 0.0 || params.guard_bevel_radius < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    if params.include_handle {
        ensure_finite_f32(params.handle_length)?;
        ensure_finite_f32(params.handle_half_height)?;
        ensure_finite_f32(params.handle_half_width)?;
        ensure_finite_f32(params.handle_superellipse_k)?;
        if params.handle_length <= 0.0
            || params.handle_half_height <= 0.0
            || params.handle_half_width <= 0.0
        {
            return Err(CoreError::OutOfBounds);
        }
    }
    if params.length <= MATH_EPSILON
        || params.width <= MATH_EPSILON
        || params.spine_thickness <= MATH_EPSILON
        || params.length_segments < 4
        || params.length_segments > 64
        || params.width_segments < 3
        || params.width_segments > 24
    {
        return Err(CoreError::OutOfBounds);
    }

    let is_double_edge = matches!(params.grind, BladeGrindKind::DoubleEdgeDagger);
    let mut base_u_segs = params.length_segments as usize;
    if !is_double_edge && params.length / (base_u_segs as f32) > params.spine_thickness * 70.0 {
        base_u_segs = ((params.length / (params.spine_thickness * 60.0)).ceil() as usize)
            .clamp(base_u_segs, 64);
    }
    let v_segs = params.width_segments as usize;

    // Build longitudinal u-stations in `[0, 1)`, replacing coarse uniform stations inside
    // `[serr.u_start, serr.u_end]` with exact Nyquist peak/trough stations so serrated teeth
    // never alias while preserving the Low/Mid-Poly triangle budget (`IM-13`).
    let mut u_stops: Vec<f32> = (0..base_u_segs)
        .map(|i| i as f32 / base_u_segs as f32)
        .collect();
    if let Some(serr) = params.serration {
        if serr.tooth_count > 0 && serr.u_end > serr.u_start {
            // Keep `u0 <= 0.958` so `(u0 + 1e-3) <= 0.96` never panics `f32::clamp(min > max)` (`D09-01`).
            let u0 = serr.u_start.clamp(0.0, 0.958);
            let u1_min = (u0 + 1e-3).min(0.96);
            let u1 = serr.u_end.clamp(u1_min, 0.96);
            u_stops.retain(|&ex| ex <= u0 - 0.015 || ex >= u1 + 0.015);
            let n_samples = (serr.tooth_count.min(24) as usize) * 2;
            for k in 0..=n_samples {
                let u = lerp_f32(u0, u1, k as f32 / n_samples as f32);
                if u_stops.iter().all(|&ex| (ex - u).abs() > 0.004) {
                    u_stops.push(u);
                }
            }
            u_stops.sort_by(f32::total_cmp);
        }
    }

    // Build cross-section v-stations including the exact bevel grind-line `v_bevel` AND fuller
    // groove bounds/center (snapping nearby uniform stations to avoid thin slivers, `IM-13`, `#24`).
    let mut v_stops: Vec<f32> = (0..=v_segs).map(|j| j as f32 / v_segs as f32).collect();
    let v_bevel = params.bevel_ratio.clamp(0.15, 0.98);
    let mut push_v_stop = |val: f32| {
        let clamped = val.clamp(0.03, 0.97);
        if let Some(nearest) = v_stops
            .iter_mut()
            .filter(|&&mut v| v > 0.01 && v < 0.99 && (v - clamped).abs() <= 0.065)
            .min_by(|a, b| ((**a - clamped).abs()).total_cmp(&((**b - clamped).abs())))
        {
            *nearest = clamped;
        } else if v_stops.iter().all(|&v| (v - clamped).abs() > 0.025) {
            v_stops.push(clamped);
        }
    };
    if !matches!(
        params.grind,
        BladeGrindKind::Flat | BladeGrindKind::DoubleEdgeDagger
    ) {
        push_v_stop(v_bevel);
    }
    if let Some(fuller) = params.fuller {
        if fuller.v_half_width > MATH_EPSILON {
            push_v_stop(fuller.v_center - fuller.v_half_width);
            push_v_stop(fuller.v_center);
            push_v_stop(fuller.v_center + fuller.v_half_width);
        }
    }
    v_stops.sort_by(f32::total_cmp);
    v_stops.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);
    let cols = v_stops.len();

    // Prevent tip-fan slivers when extreme distal narrowing collapses `y_span` at the final station (`#24`).
    let min_dv = v_stops
        .windows(2)
        .map(|w| w[1] - w[0])
        .fold(1.0_f32, f32::min)
        .max(1e-3);
    while u_stops.len() > 4 {
        let u_last = u_stops[u_stops.len() - 1];
        let (ye, ys, _) = eval_blade_profile_u(params, u_last);
        let tip_dx = (1.0 - u_last) * params.length;
        if (ys - ye) * min_dv < tip_dx / 85.0 {
            u_stops.pop();
        } else {
            break;
        }
    }
    let u_segs = u_stops.len();

    // For single-edge blades with strong distal taper (e.g. long hollow Tanto with beta=1.5),
    // smoothly merge the flat spine into a sharp tip ridge (`kissaki` / swedge) once spine width
    // falls below `local_dx / 75.0`, eliminating sub-millimeter spine-strip sliver triangles (`#24`).
    let mut spine_merged = vec![is_double_edge; u_segs];
    if !is_double_edge {
        let mut merged = false;
        for i in 1..u_segs {
            let u_i = u_stops[i];
            let u_prev = u_stops[i - 1];
            let u_next = u_stops.get(i + 1).copied().unwrap_or(1.0);
            let local_dx = (u_next - u_i).max(u_i - u_prev) * params.length;
            let (_, _, t_u) = eval_blade_profile_u(params, u_i);
            if t_u < local_dx / 75.0 {
                merged = true;
            }
            spine_merged[i] = merged;
        }
    }

    let est_blade_tris = u_segs * cols * 4 + cols * 4;
    let est_extra = (if params.include_guard { 120 } else { 0 })
        + (if params.include_handle { 320 } else { 0 });
    check_generated_triangle_limit(
        "parametric_blade",
        est_blade_tris + est_extra,
        params.max_triangles,
    )?;

    let mut vertices: Vec<Vec3> = Vec::new();
    let mut faces: Vec<Face> = Vec::new();
    let mut crease_edges: Vec<(usize, usize)> = Vec::new();

    // Stations 0..u_segs have full cross-sections; final station u = 1.0 converges cleanly to 1 sharp tip vertex!
    struct Station {
        edge: usize,
        pos: Vec<usize>, // len = cols - 1 (indices for v_stops[1..cols])
        neg: Vec<usize>, // len = cols - 1 (indices for v_stops[1..cols])
    }

    let mut stations: Vec<Station> = Vec::with_capacity(u_segs);
    for (s_idx, &u) in u_stops.iter().enumerate() {
        let x = u * params.length;
        let (y_edge, y_spine, _) = eval_blade_profile_u(params, u);

        let edge_idx = vertices.len();
        vertices.push(Vec3::new(x, y_edge, 0.0));

        let mut pos = Vec::with_capacity(cols - 1);
        let mut neg = Vec::with_capacity(cols - 1);
        for (k, &v) in v_stops.iter().enumerate().skip(1) {
            let y = lerp_f32(y_edge, y_spine, v);
            let z = eval_blade_half_thickness(params, u, v);
            if k == cols - 1 && spine_merged[s_idx] {
                let top_idx = vertices.len();
                vertices.push(Vec3::new(x, y_spine, 0.0));
                pos.push(top_idx);
                neg.push(top_idx);
            } else {
                let p_idx = vertices.len();
                vertices.push(Vec3::new(x, y, z));
                let n_idx = vertices.len();
                vertices.push(Vec3::new(x, y, -z));
                pos.push(p_idx);
                neg.push(n_idx);
            }
        }
        stations.push(Station {
            edge: edge_idx,
            pos,
            neg,
        });
    }

    // Convergent tip vertex at u = 1.0 (`y_spine(1) = y_edge(1) = y_tip`, `T(1) = 0`).
    let (y_tip_edge, y_tip_spine, _) = eval_blade_profile_u(params, 1.0);
    let tip_idx = vertices.len();
    vertices.push(Vec3::new(
        params.length,
        (y_tip_edge + y_tip_spine) * 0.5,
        0.0,
    ));

    let mat = params.blade_material;
    let push_oriented = |faces: &mut Vec<Face>, mut vs: Vec<usize>, hint: Vec3| {
        if vs.len() < 3 {
            return;
        }
        let n = (vertices[vs[1]] - vertices[vs[0]]).cross(vertices[vs[2]] - vertices[vs[0]]);
        if n.length_squared() <= 1e-12 {
            return;
        }
        if n.dot(hint) < 0.0 {
            vs.reverse();
        }
        faces.push(Face::new(vs, mat));
    };

    // Identify grind-line index in `v_stops` for hard-edge crease recording.
    let bevel_idx = v_stops
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| ((*a - v_bevel).abs()).total_cmp(&((*b - v_bevel).abs())))
        .map(|(i, _)| i)
        .unwrap_or(1);

    // Connect stations i -> i + 1 along the blade body.
    for i in 0..(u_segs - 1) {
        let a = &stations[i];
        let b = &stations[i + 1];

        // Cutting edge hard crease.
        crease_edges.push((a.edge.min(b.edge), a.edge.max(b.edge)));

        for c in 0..(cols - 1) {
            let a_p0 = if c == 0 { a.edge } else { a.pos[c - 1] };
            let a_p1 = a.pos[c];
            let b_p0 = if c == 0 { b.edge } else { b.pos[c - 1] };
            let b_p1 = b.pos[c];
            push_oriented(&mut faces, vec![a_p0, b_p0, b_p1, a_p1], Vec3::Z);

            let a_n0 = if c == 0 { a.edge } else { a.neg[c - 1] };
            let a_n1 = a.neg[c];
            let b_n0 = if c == 0 { b.edge } else { b.neg[c - 1] };
            let b_n1 = b.neg[c];
            push_oriented(&mut faces, vec![a_n0, a_n1, b_n1, b_n0], Vec3::NEG_Z);

            if c + 1 == bevel_idx {
                crease_edges.push((a_p1.min(b_p1), a_p1.max(b_p1)));
                crease_edges.push((a_n1.min(b_n1), a_n1.max(b_n1)));
            }
        }

        // Spine flat strip (+Y) for single-edge blades, closing cleanly via a watertight
        // swedge triangle when transitioning into a sharp tip ridge (`#24`).
        let sp_a_pos = a.pos[cols - 2];
        let sp_a_neg = a.neg[cols - 2];
        let sp_b_pos = b.pos[cols - 2];
        let sp_b_neg = b.neg[cols - 2];
        if !spine_merged[i] && !spine_merged[i + 1] {
            push_oriented(
                &mut faces,
                vec![sp_a_pos, sp_b_pos, sp_b_neg, sp_a_neg],
                Vec3::Y,
            );
        } else if !spine_merged[i] && spine_merged[i + 1] {
            push_oriented(&mut faces, vec![sp_a_pos, sp_b_pos, sp_a_neg], Vec3::Y);
        } else {
            crease_edges.push((sp_a_pos.min(sp_b_pos), sp_a_pos.max(sp_b_pos)));
        }
    }

    // Converge final station onto sharp tip vertex (`tip_idx`).
    let last = &stations[u_segs - 1];
    crease_edges.push((last.edge.min(tip_idx), last.edge.max(tip_idx)));
    for c in 0..(cols - 1) {
        let p0 = if c == 0 { last.edge } else { last.pos[c - 1] };
        let p1 = last.pos[c];
        push_oriented(&mut faces, vec![p0, tip_idx, p1], Vec3::Z);

        let n0 = if c == 0 { last.edge } else { last.neg[c - 1] };
        let n1 = last.neg[c];
        push_oriented(&mut faces, vec![n0, n1, tip_idx], Vec3::NEG_Z);
    }
    if !spine_merged[u_segs - 1] {
        push_oriented(
            &mut faces,
            vec![last.pos[cols - 2], tip_idx, last.neg[cols - 2]],
            Vec3::Y,
        );
    } else {
        let sp_last = last.pos[cols - 2];
        crease_edges.push((sp_last.min(tip_idx), sp_last.max(tip_idx)));
    }

    // Close ricasso / base cap at u = 0 (-X) so the blade itself is 100% watertight.
    let first = &stations[0];
    for c in 0..(cols - 1) {
        if c == 0 {
            push_oriented(
                &mut faces,
                vec![first.edge, first.pos[0], first.neg[0]],
                Vec3::NEG_X,
            );
        } else if c == cols - 2 && spine_merged[0] {
            push_oriented(
                &mut faces,
                vec![first.pos[c - 1], first.pos[c], first.neg[c - 1]],
                Vec3::NEG_X,
            );
        } else {
            push_oriented(
                &mut faces,
                vec![
                    first.pos[c - 1],
                    first.pos[c],
                    first.neg[c],
                    first.neg[c - 1],
                ],
                Vec3::NEG_X,
            );
        }
    }

    crease_edges.sort_unstable();
    crease_edges.dedup();

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(32.0);
    mesh.crease_edges = crease_edges;

    // Optional Guard / Bolster via Bevel of Cube (`k = 2`) at `u = 0`.
    let mut handle_x_start = 0.0f32;
    if params.include_guard {
        let guard_ext = params.guard_half_extents.max(Vec3::splat(0.002));
        let guard_center = Vec3::new(-guard_ext.x, 0.0, 0.0);
        let guard = generate_beveled_cube_mesh(&BeveledCubeParams {
            center: guard_center,
            half_extents: guard_ext,
            bevel_radius: params
                .guard_bevel_radius
                .min(guard_ext.min_element() * 0.45),
            profile_k: 2.0,
            edge_segments: 2,
            material: params.guard_material,
            max_triangles: None,
        })?;
        append_mesh_into(&mut mesh, &guard);
        handle_x_start = -guard_ext.x * 2.0;
    }

    // Optional Ergonomic Superellipse Handle (`k ≈ 2.2..=2.8`) + finger choil + rivets.
    if params.include_handle && params.handle_length > MATH_EPSILON {
        let handle = generate_ergonomic_handle(params, handle_x_start);
        append_mesh_into(&mut mesh, &handle);
    }

    check_generated_triangle_limit(
        "parametric_blade",
        mesh.triangle_count(),
        params.max_triangles,
    )?;
    crate::mesh::ops::surface_nets::optimize_quad_diagonals(&mut mesh);
    // Assign consistently positive-winding, aspect-preserving chart UVs across blade, fuller,
    // serration, guard, and handle so UV diagnostics report 0 flipped faces and uniform density (`#18`, `#24`).
    crate::mesh::assign_chart_tangent_uvs(&mut mesh, 25.0, 0.004);
    mesh.mark_dirty();
    Ok(mesh)
}
