//! Phase M4 (`§2.6`) — Non-linear mesh deformers (`Bend`, `Twist`, `Taper`, `3D Lattice / FFD`)
//! and uniform-wall `Shell / Solidify` with angle-weighted miter-clamped normals.

use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{Face, LowPolyMesh};
use crate::palette::PaletteIndex;

use super::nano::{ensure_finite_f32, ensure_finite_vec3, MATH_EPSILON};

/// Maximum control points per FFD lattice axis (5×5×5 = 125 control points).
pub const MAX_FFD_AXIS_POINTS: usize = 5;
/// Minimum control points per FFD lattice axis (trilinear 2×2×2).
pub const MIN_FFD_AXIS_POINTS: usize = 2;

/// Primary coordinate axis for non-linear deformers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeformAxis {
    X,
    #[default]
    Y,
    Z,
}

impl DeformAxis {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "x" | "+x" | "-x" => Some(Self::X),
            "y" | "+y" | "-y" => Some(Self::Y),
            "z" | "+z" | "-z" => Some(Self::Z),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }

    pub const fn unit_vec(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
        }
    }

    /// Returns `(axis_u, axis_v)` perpendicular right-handed basis vectors for `self`.
    pub const fn perp_axes(self) -> (Vec3, Vec3) {
        match self {
            Self::X => (Vec3::Y, Vec3::Z),
            Self::Y => (Vec3::Z, Vec3::X),
            Self::Z => (Vec3::X, Vec3::Y),
        }
    }

    pub fn component(self, v: Vec3) -> f32 {
        match self {
            Self::X => v.x,
            Self::Y => v.y,
            Self::Z => v.z,
        }
    }

    /// Default perpendicular curve axis for Bend when caller omits an explicit bend direction.
    pub const fn default_curve_axis(self) -> Self {
        match self {
            Self::X => Self::Y,
            Self::Y => Self::X,
            Self::Z => Self::Y,
        }
    }
}

/// Parameters for analytic arc `Bend` deformation (`R = L / theta`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BendDeformParams {
    /// Longitudinal axis along which the mesh is bent.
    pub axis: DeformAxis,
    /// Perpendicular direction axis toward which the arc curves (must differ from `axis`).
    pub curve_axis: DeformAxis,
    /// Total bend angle in radians across the mesh span `L`.
    pub angle_rad: f32,
    /// Normalized pivot fraction along `axis` (`0.0` = min, `0.5` = center, `1.0` = max).
    pub origin_fraction: f32,
}

impl Default for BendDeformParams {
    fn default() -> Self {
        Self {
            axis: DeformAxis::Y,
            curve_axis: DeformAxis::X,
            angle_rad: std::f32::consts::FRAC_PI_2,
            origin_fraction: 0.5,
        }
    }
}

/// Parameters for longitudinal `Twist` deformation (`theta(u) = max_angle_rad * (u - origin)`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TwistDeformParams {
    pub axis: DeformAxis,
    pub max_angle_rad: f32,
    pub origin_fraction: f32,
}

impl Default for TwistDeformParams {
    fn default() -> Self {
        Self {
            axis: DeformAxis::Y,
            max_angle_rad: std::f32::consts::FRAC_PI_2,
            origin_fraction: 0.5,
        }
    }
}

/// Parameters for longitudinal `Taper` deformation (`s(u) = lerp(start_scale, end_scale, u^power)`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TaperDeformParams {
    pub axis: DeformAxis,
    pub start_scale: f32,
    pub end_scale: f32,
    pub power: f32,
}

impl Default for TaperDeformParams {
    fn default() -> Self {
        Self {
            axis: DeformAxis::Y,
            start_scale: 1.0,
            end_scale: 0.5,
            power: 1.0,
        }
    }
}

/// Evaluates analytic circular-arc `Bend` deformation (`R = L / theta`) on a single point `p`
/// inside bounding box `(bmin, bmax)`.
pub fn deform_point_bend(
    p: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    params: &BendDeformParams,
) -> Result<Vec3, CoreError> {
    let p = ensure_finite_vec3(p)?;
    let bmin = ensure_finite_vec3(bmin)?;
    let bmax = ensure_finite_vec3(bmax)?;
    let angle = ensure_finite_f32(params.angle_rad)?
        .clamp(-4.0 * std::f32::consts::PI, 4.0 * std::f32::consts::PI);
    let origin_frac = ensure_finite_f32(params.origin_fraction)?.clamp(0.0, 1.0);
    if params.axis == params.curve_axis {
        return Err(CoreError::OutOfBounds);
    }

    let axis_v = params.axis.unit_vec();
    let curve_v = params.curve_axis.unit_vec();
    let side_v = axis_v.cross(curve_v);

    let min_a = params.axis.component(bmin);
    let max_a = params.axis.component(bmax);
    let span = (max_a - min_a).abs();
    if span <= MATH_EPSILON || angle.abs() <= 1e-5 {
        return Ok(p);
    }

    let center_curve =
        0.5 * (params.curve_axis.component(bmin) + params.curve_axis.component(bmax));
    let origin_a = min_a + span * origin_frac;

    let s = p.dot(axis_v) - origin_a;
    let c = p.dot(curve_v) - center_curve;
    let d = p.dot(side_v);

    // Exact arc radius R = L / theta.
    let radius = span / angle;
    let local_theta = s / radius;
    let radial = radius - c;

    let new_a = origin_a + radial * local_theta.sin();
    let new_c = center_curve + radius - radial * local_theta.cos();

    let out = axis_v * new_a + curve_v * new_c + side_v * d;
    ensure_finite_vec3(out)
}

/// Applies analytic `Bend` deformation to a cloned `LowPolyMesh`.
pub fn deform_mesh_bend(
    mesh: &LowPolyMesh,
    params: &BendDeformParams,
) -> Result<LowPolyMesh, CoreError> {
    if mesh.vertices.is_empty() {
        return Ok(mesh.clone());
    }
    let (bmin, bmax) = mesh.bounds();
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        *v = deform_point_bend(*v, bmin, bmax, params)?;
    }
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

/// Evaluates `Twist` deformation (`theta(u) = max_angle_rad * (u - origin)`) on a single point `p`.
pub fn deform_point_twist(
    p: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    params: &TwistDeformParams,
) -> Result<Vec3, CoreError> {
    let p = ensure_finite_vec3(p)?;
    let bmin = ensure_finite_vec3(bmin)?;
    let bmax = ensure_finite_vec3(bmax)?;
    let max_angle = ensure_finite_f32(params.max_angle_rad)?
        .clamp(-16.0 * std::f32::consts::PI, 16.0 * std::f32::consts::PI);
    let origin_frac = ensure_finite_f32(params.origin_fraction)?.clamp(0.0, 1.0);

    let axis_v = params.axis.unit_vec();
    let min_a = params.axis.component(bmin);
    let max_a = params.axis.component(bmax);
    let span = (max_a - min_a).abs();
    if span <= MATH_EPSILON || max_angle.abs() <= 1e-6 {
        return Ok(p);
    }

    let center = (bmin + bmax) * 0.5;
    let u = ((params.axis.component(p) - min_a) / span).clamp(0.0, 1.0);
    let theta = max_angle * (u - origin_frac);
    let rot = Quat::from_axis_angle(axis_v, theta);
    let pivot = center + axis_v * (params.axis.component(p) - params.axis.component(center));
    let out = pivot + rot * (p - pivot);
    ensure_finite_vec3(out)
}

/// Applies longitudinal `Twist` deformation to a cloned `LowPolyMesh`.
pub fn deform_mesh_twist(
    mesh: &LowPolyMesh,
    params: &TwistDeformParams,
) -> Result<LowPolyMesh, CoreError> {
    if mesh.vertices.is_empty() {
        return Ok(mesh.clone());
    }
    let (bmin, bmax) = mesh.bounds();
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        *v = deform_point_twist(*v, bmin, bmax, params)?;
    }
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

/// Evaluates longitudinal `Taper` deformation on a single point `p`.
pub fn deform_point_taper(
    p: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    params: &TaperDeformParams,
) -> Result<Vec3, CoreError> {
    let p = ensure_finite_vec3(p)?;
    let bmin = ensure_finite_vec3(bmin)?;
    let bmax = ensure_finite_vec3(bmax)?;
    let start_s = ensure_finite_f32(params.start_scale)?.clamp(0.01, 20.0);
    let end_s = ensure_finite_f32(params.end_scale)?.clamp(0.01, 20.0);
    let power = ensure_finite_f32(params.power)?.clamp(0.1, 8.0);

    let axis_v = params.axis.unit_vec();
    let (u_v, v_v) = params.axis.perp_axes();
    let min_a = params.axis.component(bmin);
    let max_a = params.axis.component(bmax);
    let span = (max_a - min_a).abs();
    if span <= MATH_EPSILON {
        return Ok(p);
    }

    let center = (bmin + bmax) * 0.5;
    let t = ((params.axis.component(p) - min_a) / span).clamp(0.0, 1.0);
    let factor = start_s + (end_s - start_s) * t.powf(power);

    let a_coord = p.dot(axis_v);
    let u_off = (p - center).dot(u_v) * factor;
    let v_off = (p - center).dot(v_v) * factor;
    let out = axis_v * a_coord + u_v * (center.dot(u_v) + u_off) + v_v * (center.dot(v_v) + v_off);
    ensure_finite_vec3(out)
}

/// Applies longitudinal `Taper` deformation to a cloned `LowPolyMesh`.
pub fn deform_mesh_taper(
    mesh: &LowPolyMesh,
    params: &TaperDeformParams,
) -> Result<LowPolyMesh, CoreError> {
    if mesh.vertices.is_empty() {
        return Ok(mesh.clone());
    }
    let (bmin, bmax) = mesh.bounds();
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        *v = deform_point_taper(*v, bmin, bmax, params)?;
    }
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

/// Evaluates the Bernstein basis polynomial `B_{i, n}(t) = C(n, i) * (1 - t)^(n - i) * t^i`.
pub fn eval_bernstein(n: usize, i: usize, t: f32) -> f32 {
    if i > n {
        return 0.0;
    }
    let t = t.clamp(0.0, 1.0);
    let binom = binomial_coeff(n, i) as f32;
    binom * (1.0 - t).powi((n - i) as i32) * t.powi(i as i32)
}

fn binomial_coeff(n: usize, k: usize) -> usize {
    if k > n {
        return 0;
    }
    let k = k.min(n - k);
    let mut res = 1usize;
    for i in 0..k {
        res = res.saturating_mul(n - i) / (i + 1);
    }
    res
}

/// Unit Anchor: 3D Free-Form Deformation (`FFD`) Bernstein polynomial lattice (`2..=5` points per axis).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfdLattice3D {
    pub dims: [usize; 3],
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    /// Control points stored in row-major `[ix * ny * nz + iy * nz + iz]` order.
    pub control_points: Vec<Vec3>,
}

impl FfdLattice3D {
    /// Creates an identity FFD lattice over `(bounds_min, bounds_max)` with `dims = [nx, ny, nz]`.
    pub fn from_bounds_identity(
        bounds_min: Vec3,
        bounds_max: Vec3,
        dims: [usize; 3],
    ) -> Result<Self, CoreError> {
        let bmin = ensure_finite_vec3(bounds_min)?;
        let bmax = ensure_finite_vec3(bounds_max)?;
        if bmin.x > bmax.x || bmin.y > bmax.y || bmin.z > bmax.z {
            return Err(CoreError::OutOfBounds);
        }
        for &d in &dims {
            if !(MIN_FFD_AXIS_POINTS..=MAX_FFD_AXIS_POINTS).contains(&d) {
                return Err(CoreError::OutOfBounds);
            }
        }
        let [nx, ny, nz] = dims;
        let mut pts = Vec::with_capacity(nx * ny * nz);
        for ix in 0..nx {
            let fx = ix as f32 / (nx - 1) as f32;
            for iy in 0..ny {
                let fy = iy as f32 / (ny - 1) as f32;
                for iz in 0..nz {
                    let fz = iz as f32 / (nz - 1) as f32;
                    pts.push(Vec3::new(
                        bmin.x + (bmax.x - bmin.x) * fx,
                        bmin.y + (bmax.y - bmin.y) * fy,
                        bmin.z + (bmax.z - bmin.z) * fz,
                    ));
                }
            }
        }
        Ok(Self {
            dims,
            bounds_min: bmin,
            bounds_max: bmax,
            control_points: pts,
        })
    }

    /// Flat index into `control_points` for `(ix, iy, iz)`.
    pub fn index(&self, ix: usize, iy: usize, iz: usize) -> Option<usize> {
        let [nx, ny, nz] = self.dims;
        if ix >= nx || iy >= ny || iz >= nz {
            return None;
        }
        Some((ix * ny + iy) * nz + iz)
    }

    /// Translates a single lattice control point by `delta`.
    pub fn offset_control_point(
        &mut self,
        ix: usize,
        iy: usize,
        iz: usize,
        delta: Vec3,
    ) -> Result<(), CoreError> {
        let delta = ensure_finite_vec3(delta)?;
        let idx = self.index(ix, iy, iz).ok_or(CoreError::OutOfBounds)?;
        if let Some(cp) = self.control_points.get_mut(idx) {
            *cp += delta;
            Ok(())
        } else {
            Err(CoreError::OutOfBounds)
        }
    }

    /// Evaluates the trilinear/tricubic Bernstein tensor product at point `p`.
    pub fn deform_point(&self, p: Vec3) -> Result<Vec3, CoreError> {
        let p = ensure_finite_vec3(p)?;
        let [nx, ny, nz] = self.dims;
        if nx < MIN_FFD_AXIS_POINTS
            || ny < MIN_FFD_AXIS_POINTS
            || nz < MIN_FFD_AXIS_POINTS
            || nx > MAX_FFD_AXIS_POINTS
            || ny > MAX_FFD_AXIS_POINTS
            || nz > MAX_FFD_AXIS_POINTS
            || self.control_points.len() != nx * ny * nz
        {
            return Err(CoreError::OutOfBounds);
        }

        let ext = self.bounds_max - self.bounds_min;
        let u = if ext.x.abs() > MATH_EPSILON {
            ((p.x - self.bounds_min.x) / ext.x).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let v = if ext.y.abs() > MATH_EPSILON {
            ((p.y - self.bounds_min.y) / ext.y).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let w = if ext.z.abs() > MATH_EPSILON {
            ((p.z - self.bounds_min.z) / ext.z).clamp(0.0, 1.0)
        } else {
            0.5
        };

        let mut bx = [0.0f32; MAX_FFD_AXIS_POINTS];
        let mut by = [0.0f32; MAX_FFD_AXIS_POINTS];
        let mut bz = [0.0f32; MAX_FFD_AXIS_POINTS];
        for (i, slot) in bx.iter_mut().enumerate().take(nx) {
            *slot = eval_bernstein(nx - 1, i, u);
        }
        for (j, slot) in by.iter_mut().enumerate().take(ny) {
            *slot = eval_bernstein(ny - 1, j, v);
        }
        for (k, slot) in bz.iter_mut().enumerate().take(nz) {
            *slot = eval_bernstein(nz - 1, k, w);
        }

        let mut acc = Vec3::ZERO;
        for (ix, &wx) in bx.iter().enumerate().take(nx) {
            for (iy, &wy) in by.iter().enumerate().take(ny) {
                let wxy = wx * wy;
                let base = (ix * ny + iy) * nz;
                for (iz, &wz) in bz.iter().enumerate().take(nz) {
                    acc += self.control_points[base + iz] * (wxy * wz);
                }
            }
        }
        ensure_finite_vec3(acc)
    }
}

/// Applies a 3D FFD Bernstein lattice deformation to a cloned `LowPolyMesh`.
pub fn deform_mesh_ffd(
    mesh: &LowPolyMesh,
    lattice: &FfdLattice3D,
) -> Result<LowPolyMesh, CoreError> {
    if mesh.vertices.is_empty() {
        return Ok(mesh.clone());
    }
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        *v = lattice.deform_point(*v)?;
    }
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

/// Parameters for `Shell / Solidify` uniform wall thickness generation (`§2.6`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShellSolidifyParams {
    /// Target uniform wall thickness `t` in meters (`> 0`).
    pub thickness: f32,
    /// Offset bias (`-1.0` = purely inward, `0.0` = symmetric centered, `+1.0` = purely outward).
    pub offset: f32,
    /// Maximum miter amplification factor for sharp corners (`1.0..=8.0`, default `2.5`).
    pub miter_limit: f32,
    /// Bridge open boundary loops with connecting rim quads (`true` = closed solid shell).
    pub rim_bridge: bool,
    /// Optional palette override for generated inner/rim faces.
    pub inner_material: Option<PaletteIndex>,
}

impl Default for ShellSolidifyParams {
    fn default() -> Self {
        Self {
            thickness: 0.08,
            offset: -1.0,
            miter_limit: 2.5,
            rim_bridge: true,
            inner_material: None,
        }
    }
}

/// Result report of [`solidify_mesh_shell`].
#[derive(Debug, Clone, PartialEq)]
pub struct ShellSolidifyResult {
    pub mesh: LowPolyMesh,
    pub outer_face_count: usize,
    pub inner_face_count: usize,
    pub rim_face_count: usize,
    pub clamped_miter_vertices: usize,
}

/// Computes angle-weighted vertex normals and miter-clamped per-vertex offset vectors for `mesh`.
pub fn compute_angle_weighted_miter_offsets(
    mesh: &LowPolyMesh,
    miter_limit: f32,
) -> (Vec<Vec3>, usize) {
    let n_verts = mesh.vertices.len();
    let miter_limit = if miter_limit.is_finite() {
        miter_limit.clamp(1.0, 8.0)
    } else {
        2.5
    };
    let mut normal_accum = vec![Vec3::ZERO; n_verts];
    let mut face_normals: Vec<Vec<Vec3>> = vec![Vec::new(); n_verts];

    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        // Centroid-relative Newell normal for robust n-gon orientation far from origin (`IM-28`).
        let mut centroid = Vec3::ZERO;
        let mut valid_c = 0usize;
        for &vi in &face.vertices {
            if let Some(&v) = mesh.vertices.get(vi) {
                centroid += v;
                valid_c += 1;
            }
        }
        if valid_c < 3 {
            continue;
        }
        centroid /= valid_c as f32;
        let mut fn_acc = Vec3::ZERO;
        for i in 0..len {
            let (Some(&a), Some(&b)) = (
                mesh.vertices.get(face.vertices[i]),
                mesh.vertices.get(face.vertices[(i + 1) % len]),
            ) else {
                continue;
            };
            fn_acc += (a - centroid).cross(b - centroid);
        }
        let fn_unit = fn_acc.normalize_or_zero();
        if fn_unit.length_squared() < 1e-10 {
            continue;
        }

        for i in 0..len {
            let vi = face.vertices[i];
            let prev = face.vertices[(i + len - 1) % len];
            let next = face.vertices[(i + 1) % len];
            let (Some(&p), Some(&pp), Some(&pn)) = (
                mesh.vertices.get(vi),
                mesh.vertices.get(prev),
                mesh.vertices.get(next),
            ) else {
                continue;
            };
            let e1 = (pp - p).normalize_or_zero();
            let e2 = (pn - p).normalize_or_zero();
            let angle = e1.dot(e2).clamp(-1.0, 1.0).acos().max(1e-4);
            normal_accum[vi] += fn_unit * angle;
            face_normals[vi].push(fn_unit);
        }
    }

    let mut offsets = vec![Vec3::Y; n_verts];
    let mut clamped_count = 0usize;
    for i in 0..n_verts {
        let n = normal_accum[i].normalize_or_zero();
        if n.length_squared() < 1e-10 {
            offsets[i] = Vec3::ZERO;
            continue;
        }
        // Compute miter length factor so perpendicular distance to adjacent faces equals thickness,
        // clamping sharp creases (`dot <= 1e-3`) directly to `miter_limit` instead of skipping them.
        let mut min_cos = 1.0f32;
        let mut hit_sharp_crease = false;
        for &fn_unit in &face_normals[i] {
            let d = n.dot(fn_unit);
            if d <= 1e-3 {
                hit_sharp_crease = true;
            } else {
                min_cos = min_cos.min(d);
            }
        }
        let raw_miter = if hit_sharp_crease {
            miter_limit + 1.0
        } else {
            1.0 / min_cos.max(1e-3)
        };
        let miter = if raw_miter > miter_limit {
            clamped_count += 1;
            miter_limit
        } else {
            raw_miter
        };
        offsets[i] = n * miter;
    }

    (offsets, clamped_count)
}

/// Solidifies a `LowPolyMesh` into a uniform-wall-thickness shell using angle-weighted
/// miter-clamped vertex normals (`p_inner = p - t * n_miter`) and optional boundary rim bridging.
pub fn solidify_mesh_shell(
    mesh: &LowPolyMesh,
    params: &ShellSolidifyParams,
) -> Result<ShellSolidifyResult, CoreError> {
    let thickness = ensure_finite_f32(params.thickness)?;
    if thickness <= 1e-5 || thickness > 50.0 {
        return Err(CoreError::OutOfBounds);
    }
    let offset_bias = ensure_finite_f32(params.offset)?.clamp(-1.0, 1.0);
    let miter_limit = ensure_finite_f32(params.miter_limit)?.clamp(1.0, 8.0);
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    for &v in &mesh.vertices {
        ensure_finite_vec3(v)?;
    }

    let (miter_vecs, clamped_miter_vertices) =
        compute_angle_weighted_miter_offsets(mesh, miter_limit);

    // Split total thickness between outer and inner shells according to `offset_bias`:
    // offset = -1.0 -> outer_shift = 0, inner_shift = -t
    // offset =  0.0 -> outer_shift = +t/2, inner_shift = -t/2
    // offset = +1.0 -> outer_shift = +t, inner_shift = 0
    let outer_shift = thickness * 0.5 * (offset_bias + 1.0);
    let inner_shift = outer_shift - thickness;

    let n = mesh.vertices.len();
    let mut out = mesh.clone();
    out.vertices.reserve(n);

    // Shift outer vertices in place, then append inner vertices.
    for i in 0..n {
        let base = mesh.vertices[i];
        let mv = miter_vecs[i];
        out.vertices[i] = base + mv * outer_shift;
    }
    for i in 0..n {
        let base = mesh.vertices[i];
        let mv = miter_vecs[i];
        out.vertices.push(base + mv * inner_shift);
    }

    let outer_face_count = mesh.faces.len();
    out.faces.reserve(outer_face_count);

    // Track directed edges to identify open boundary loops (`count == 1`).
    let mut edge_counts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    let mut boundary_directed: Vec<(usize, usize, PaletteIndex)> = Vec::new();
    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        for i in 0..len {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % len];
            let key = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }

    // Add reversed-winding inner faces.
    let mut inner_face_count = 0usize;
    for face in &mesh.faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let mut inner_verts: Vec<usize> = face.vertices.iter().rev().map(|&v| v + n).collect();
        let inner_uvs: Vec<[f32; 2]> = if face.uvs.len() == face.vertices.len() {
            face.uvs.iter().rev().copied().collect()
        } else {
            Vec::new()
        };
        let mat = params.inner_material.unwrap_or(face.material);
        let mut inner_face = Face::new(std::mem::take(&mut inner_verts), mat);
        inner_face.uvs = inner_uvs;
        out.faces.push(inner_face);
        inner_face_count += 1;

        if params.rim_bridge {
            let len = face.vertices.len();
            for i in 0..len {
                let a = face.vertices[i];
                let b = face.vertices[(i + 1) % len];
                let key = if a < b { (a, b) } else { (b, a) };
                if edge_counts.get(&key).copied() == Some(1) {
                    boundary_directed.push((a, b, mat));
                }
            }
        }
    }

    // Bridge open boundary edges with outward-facing rim quads `(b, a, a+n, b+n)`.
    let mut rim_face_count = 0usize;
    if params.rim_bridge {
        for (a, b, mat) in boundary_directed {
            let mut rim = Face::new(vec![b, a, a + n, b + n], mat);
            rim.uvs = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            out.faces.push(rim);
            rim_face_count += 1;
        }
    }

    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(ShellSolidifyResult {
        mesh: out,
        outer_face_count,
        inner_face_count,
        rim_face_count,
        clamped_miter_vertices,
    })
}
