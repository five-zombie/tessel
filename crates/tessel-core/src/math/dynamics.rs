//! Phase M6 (`§2.10`) — Environment Dynamics, Facial Micro-Motion & Buoyancy:
//! - Multi-harmonic `Foliage / Grass Wind Sway`
//! - `Verlet / XPBD Cloth Grid` + `Capsule Collision`
//! - `Verlet / XPBD Rope & Whip Chain` with mass taper, bending constraint, tree/capsule wrapping,
//!   `Capstan Friction` (`T_hold = T_pull * exp(mu * theta)`), dynamic 6–8 sided swept tube,
//!   and `.glb`-ready `Rope_0..Rope_N` `Bone` chain + `AnimationClip` baker
//! - `Natural Blink` (3–6s interval, ~70ms close / ~130ms open), `Micro-Saccades` (`0.5°–2°`),
//!   `Jaw Hinge` (`0°..+35°`), and `Viseme` (`A/I/U/E/O/M`) blendshape evaluator
//! - `Gerstner Water Waves` & `Archimedes Buoyancy` (`F_b = rho * V_submerged * g`)

use std::f32::consts::TAU;

use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::{AnimationClip, Bone, BoneChannel, BoneId, Keyframe, KeyframeInterpolation};
use crate::error::CoreError;
use crate::mesh::LowPolyMesh;
use crate::palette::PaletteIndex;
use crate::scene::{Transform, DEFAULT_GRAVITY_MPS2};

use super::curves_lookdev::generate_curve_tube_mesh_from_points;
use super::nano::{ensure_finite_f32, ensure_finite_quat, ensure_finite_vec3, MATH_EPSILON};
use super::procedural::{hash_3d, simplex_noise_3d};

/// Maximum particle count permitted in a Verlet rope/whip chain (`§2.10`).
pub const MAX_ROPE_PARTICLES: usize = 64;
/// Minimum particle count permitted in a Verlet rope/whip chain.
pub const MIN_ROPE_PARTICLES: usize = 4;

/// Multi-harmonic wind sway parameters for foliage and grass (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FoliageWindParams {
    pub wind_dir: Vec3,
    pub amp_primary: f32,
    pub freq_primary: f32,
    pub wave_vector: Vec3,
    pub amp_secondary: f32,
    pub freq_secondary: f32,
    pub seed: u32,
}

impl Default for FoliageWindParams {
    fn default() -> Self {
        Self {
            wind_dir: Vec3::new(1.0, 0.0, 0.25).normalize(),
            amp_primary: 0.09,
            freq_primary: 2.2,
            wave_vector: Vec3::new(1.4, 0.0, 0.9),
            amp_secondary: 0.03,
            freq_secondary: 5.7,
            seed: 42,
        }
    }
}

#[inline]
fn hash_unit_f32(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    ((hash_3d(x, y, z, seed) >> 8) as f32) * (1.0 / ((1u32 << 24) as f32))
}

/// Evaluates foliage wind offset:
/// `delta_p = wind_dir * w_pin * (A1 * sin(w1*t + k·p) + A2 * sin(w2*t + phi_noise))` (`§2.10`).
pub fn eval_foliage_sway_offset(
    pos: Vec3,
    pin_weight: f32,
    time_s: f32,
    params: &FoliageWindParams,
) -> Vec3 {
    if !pos.is_finite()
        || !pin_weight.is_finite()
        || !time_s.is_finite()
        || !params.wind_dir.is_finite()
        || !params.amp_primary.is_finite()
        || !params.freq_primary.is_finite()
        || !params.wave_vector.is_finite()
        || !params.amp_secondary.is_finite()
        || !params.freq_secondary.is_finite()
    {
        return Vec3::ZERO;
    }
    let dir = params.wind_dir.normalize_or_zero();
    if dir.length_squared() < 1e-8 {
        return Vec3::ZERO;
    }
    let w_pin = pin_weight.clamp(0.0, 1.0);
    // Continuous 3D simplex phase noise prevents mesh tearing across integer cell boundaries (`IM-19`).
    let phi_noise = simplex_noise_3d(pos * 0.65, params.seed) * std::f32::consts::PI;
    let primary =
        params.amp_primary * (params.freq_primary * time_s + params.wave_vector.dot(pos)).sin();
    let secondary = params.amp_secondary * (params.freq_secondary * time_s + phi_noise).sin();
    dir * (w_pin * (primary + secondary))
}

/// Applies foliage wind sway to a cloned `LowPolyMesh` using normalized height `(y - y_min) / H`
/// as the base-to-tip pin weight `w_pin in [0, 1]`.
pub fn apply_foliage_sway_to_mesh(
    mesh: &LowPolyMesh,
    time_s: f32,
    params: &FoliageWindParams,
) -> Result<LowPolyMesh, CoreError> {
    let time_s = ensure_finite_f32(time_s)?;
    ensure_finite_vec3(params.wind_dir)?;
    ensure_finite_f32(params.amp_primary)?;
    ensure_finite_f32(params.freq_primary)?;
    ensure_finite_vec3(params.wave_vector)?;
    ensure_finite_f32(params.amp_secondary)?;
    ensure_finite_f32(params.freq_secondary)?;
    if mesh.vertices.is_empty() {
        return Ok(mesh.clone());
    }
    for &v in &mesh.vertices {
        ensure_finite_vec3(v)?;
    }
    let (bmin, bmax) = mesh.bounds();
    let height = (bmax.y - bmin.y).max(1e-4);
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        let w_pin = (v.y - bmin.y) / height;
        // Quadratic bend falloff keeps trunk/base rooted and tips swaying freely.
        let eff_pin = (w_pin.clamp(0.0, 1.0)).powi(2);
        *v += eval_foliage_sway_offset(*v, eff_pin, time_s, params);
    }
    // Clear stale custom normals and bump mesh version/bounds so normals & GPU caches rebuild (`IM-19`).
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

/// Capsule collision primitive for cloth, hair, and rope anti-penetration (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CapsuleCollider {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

/// Finite cylinder collider (e.g. tree trunk for rope wrapping & Capstan friction, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CylinderCollider {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

/// Pushes a particle outside a [`CapsuleCollider`] if penetrating; returns `(resolved_pos, collided)`.
pub fn resolve_point_capsule_collision(
    point: Vec3,
    particle_radius: f32,
    capsule: &CapsuleCollider,
) -> (Vec3, bool) {
    if !point.is_finite()
        || !particle_radius.is_finite()
        || !capsule.a.is_finite()
        || !capsule.b.is_finite()
        || !capsule.radius.is_finite()
    {
        return (point, false);
    }
    let ab = capsule.b - capsule.a;
    let ab_len_sq = ab.length_squared();
    let t = if ab_len_sq > 1e-8 {
        ((point - capsule.a).dot(ab) / ab_len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let closest = capsule.a + ab * t;
    let diff = point - closest;
    let min_dist = (capsule.radius.max(0.0) + particle_radius.max(0.0)).max(1e-4);
    let dist_sq = diff.length_squared();
    if dist_sq < min_dist * min_dist {
        let normal = if dist_sq > 1e-10 {
            diff / dist_sq.sqrt()
        } else {
            Vec3::X
        };
        (closest + normal * min_dist, true)
    } else {
        (point, false)
    }
}

/// Pushes a particle radially outside a finite [`CylinderCollider`] (tree trunk); returns
/// `(resolved_pos, radial_normal, collided)`.
pub fn resolve_point_cylinder_collision(
    point: Vec3,
    particle_radius: f32,
    cylinder: &CylinderCollider,
) -> (Vec3, Vec3, bool) {
    if !point.is_finite()
        || !particle_radius.is_finite()
        || !cylinder.a.is_finite()
        || !cylinder.b.is_finite()
        || !cylinder.radius.is_finite()
    {
        return (point, Vec3::ZERO, false);
    }
    let ab = cylinder.b - cylinder.a;
    let ab_len_sq = ab.length_squared();
    if ab_len_sq <= 1e-8 {
        return (point, Vec3::ZERO, false);
    }
    let t = (point - cylinder.a).dot(ab) / ab_len_sq;
    if !(-0.05..=1.05).contains(&t) {
        return (point, Vec3::ZERO, false);
    }
    let axis_pt = cylinder.a + ab * t.clamp(0.0, 1.0);
    let radial = point - axis_pt;
    let min_r = (cylinder.radius.max(0.0) + particle_radius.max(0.0)).max(1e-4);
    let r_sq = radial.length_squared();
    if r_sq < min_r * min_r {
        let n = if r_sq > 1e-10 {
            radial / r_sq.sqrt()
        } else {
            Vec3::X
        };
        (axis_pt + n * min_r, n, true)
    } else {
        (point, Vec3::ZERO, false)
    }
}

/// Evaluates the Capstan Equation `T_hold = T_pull * exp(mu * theta)` for rope wrapping friction (`§2.10`).
pub fn capstan_holding_tension(pull_tension: f32, friction_mu: f32, wrap_angle_rad: f32) -> f32 {
    if !pull_tension.is_finite() || !friction_mu.is_finite() || !wrap_angle_rad.is_finite() {
        return 0.0;
    }
    let exponent = (friction_mu.max(0.0) * wrap_angle_rad.max(0.0)).min(20.0);
    pull_tension.max(0.0) * exponent.exp()
}

/// Parameters for Verlet / XPBD Rope & Whip simulation (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VerletRopeParams {
    /// Particle count `N` (`4..=64`, default `20`).
    pub particle_count: usize,
    /// Total unstretched rope length in meters.
    pub total_length: f32,
    /// Base particle mass `m_0` at handle end.
    pub mass_base: f32,
    /// Mass taper exponent `gamma` (`m_i = m_0 * (1 - i/N)^gamma`; `> 0` creates whip-crack tip acceleration).
    pub mass_taper_gamma: f32,
    /// Solver substeps per tick (`4..=8`, default `6`).
    pub substeps: usize,
    /// Bending constraint stiffness (`0.0..=0.5`, couples `p_i <-> p_{i+2}`).
    pub bending_stiffness: f32,
    /// Velocity damping per substep (`0.95..=1.0`, default `0.992`).
    pub damping: f32,
    /// Gravitational acceleration vector (default `(0, -9.81, 0)`).
    pub gravity: Vec3,
    /// Cross-section radius of the rope in meters.
    pub rope_radius: f32,
    /// Capstan friction coefficient `mu` against wrapped tree/cylinder colliders.
    pub capstan_mu: f32,
    /// XPBD inverse-stiffness distance compliance `alpha` in m/N (`0.0` = inextensible, default `1e-6`).
    #[serde(default = "default_rope_compliance")]
    pub compliance: f32,
}

fn default_rope_compliance() -> f32 {
    1e-6
}

impl Default for VerletRopeParams {
    fn default() -> Self {
        Self {
            particle_count: 20,
            total_length: 2.4,
            mass_base: 0.25,
            mass_taper_gamma: 1.4,
            substeps: 6,
            bending_stiffness: 0.15,
            damping: 0.992,
            gravity: Vec3::new(0.0, -DEFAULT_GRAVITY_MPS2, 0.0),
            rope_radius: 0.018,
            capstan_mu: 0.45,
            compliance: default_rope_compliance(),
        }
    }
}

/// Unit Anchor: Live particle state for Verlet / XPBD Rope & Whip physics (`§2.10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerletRopeState {
    pub positions: Vec<Vec3>,
    pub prev_positions: Vec<Vec3>,
    pub inv_masses: Vec<f32>,
    pub rest_segment_len: f32,
    pub wrap_angle_rad: f32,
    pub capstan_hold_ratio: f32,
    pub contact_count: usize,
}

impl VerletRopeState {
    /// Initializes a pinned rope chain (`p_0` pinned with `inv_mass = 0`) from `origin` along `direction`.
    pub fn new_chain(
        origin: Vec3,
        direction: Vec3,
        params: &VerletRopeParams,
    ) -> Result<Self, CoreError> {
        let origin = ensure_finite_vec3(origin)?;
        let dir = ensure_finite_vec3(direction)?.normalize_or_zero();
        let dir = if dir.length_squared() < 1e-8 {
            Vec3::NEG_Y
        } else {
            dir
        };
        let n = params
            .particle_count
            .clamp(MIN_ROPE_PARTICLES, MAX_ROPE_PARTICLES);
        let total_len = ensure_finite_f32(params.total_length)?.clamp(0.1, 100.0);
        let seg_len = total_len / (n - 1) as f32;
        let m0 = ensure_finite_f32(params.mass_base)?.clamp(0.01, 50.0);
        let gamma = ensure_finite_f32(params.mass_taper_gamma)?.clamp(0.0, 4.0);

        let mut positions = Vec::with_capacity(n);
        let mut inv_masses = Vec::with_capacity(n);
        for i in 0..n {
            positions.push(origin + dir * (seg_len * i as f32));
            if i == 0 {
                inv_masses.push(0.0); // pinned to hand_socket
            } else {
                // m_i = m_0 * (1 - i / N)^gamma (clamped at 5% floor to stay numerically stable)
                let frac = (1.0 - (i as f32 / n as f32)).max(0.05);
                let mass = (m0 * frac.powf(gamma)).max(1e-3);
                inv_masses.push(1.0 / mass);
            }
        }
        let prev_positions = positions.clone();
        Ok(Self {
            positions,
            prev_positions,
            inv_masses,
            rest_segment_len: seg_len,
            wrap_angle_rad: 0.0,
            capstan_hold_ratio: 1.0,
            contact_count: 0,
        })
    }
}

/// Advances [`VerletRopeState`] by `dt` seconds with `4..=8` substeps, distance + bending constraints,
/// capsule/tree-cylinder collision wrapping, and Capstan friction damping (`§2.10`).
pub fn step_verlet_rope(
    state: &mut VerletRopeState,
    dt: f32,
    pin_pos: Vec3,
    external_accel: Vec3,
    capsules: &[CapsuleCollider],
    cylinders: &[CylinderCollider],
    params: &VerletRopeParams,
) -> Result<(), CoreError> {
    let dt = ensure_finite_f32(dt)?.clamp(0.0, 0.1);
    let pin = ensure_finite_vec3(pin_pos)?;
    let ext = ensure_finite_vec3(external_accel)?;
    let gravity = ensure_finite_vec3(params.gravity)?;
    let damping = ensure_finite_f32(params.damping)?.clamp(0.90, 1.0);
    let bend_k = ensure_finite_f32(params.bending_stiffness)?.clamp(0.0, 0.5);
    let rope_radius = ensure_finite_f32(params.rope_radius)?.max(0.0);
    let capstan_mu = ensure_finite_f32(params.capstan_mu)?.max(0.0);
    let compliance = ensure_finite_f32(params.compliance)?.clamp(0.0, 1.0);
    let n = state.positions.len();
    if n < 2 || dt <= 1e-6 {
        return Ok(());
    }

    let substeps = params.substeps.clamp(4, 8);
    let sub_dt = dt / substeps as f32;
    let sub_dt_sq = sub_dt * sub_dt;
    let rest_len = state.rest_segment_len;
    let rest_bend_len = rest_len * 2.0;
    let alpha_tilde = compliance / sub_dt_sq.max(1e-10);

    let mut total_contacts = 0usize;
    let mut wrap_angle = 0.0f32;
    let mut lambda_dist = vec![0.0f32; n.saturating_sub(1)];
    let mut cyl_wraps = vec![0.0f32; cylinders.len()];

    for _ in 0..substeps {
        state.positions[0] = pin;
        state.prev_positions[0] = pin;

        // 1. Verlet integration
        let accel = gravity + ext;
        for i in 1..n {
            if state.inv_masses[i] <= 0.0 {
                continue;
            }
            let cur = state.positions[i];
            let vel = (cur - state.prev_positions[i]) * damping;
            state.prev_positions[i] = cur;
            state.positions[i] = cur + vel + accel * sub_dt_sq;
        }

        // 2. XPBD distance constraints (||p_{i+1} - p_i|| = L_0) with Lagrange multipliers (`IM-20`)
        lambda_dist.fill(0.0);
        for _iter in 0..3 {
            state.positions[0] = pin;
            for i in 0..(n - 1) {
                let w1 = state.inv_masses[i];
                let w2 = state.inv_masses[i + 1];
                let w_sum = w1 + w2;
                if w_sum <= MATH_EPSILON {
                    continue;
                }
                let diff = state.positions[i + 1] - state.positions[i];
                let len = diff.length();
                if len <= MATH_EPSILON {
                    continue;
                }
                let c = len - rest_len;
                let denom = w_sum + alpha_tilde;
                if denom <= MATH_EPSILON {
                    continue;
                }
                let delta_lambda = (-c - alpha_tilde * lambda_dist[i]) / denom;
                lambda_dist[i] += delta_lambda;
                let dir = diff / len;
                let corr = dir * (-delta_lambda);
                state.positions[i] += corr * w1;
                state.positions[i + 1] -= corr * w2;
            }

            // 3. Bending constraints (p_i <-> p_{i+2})
            if bend_k > 1e-5 {
                for i in 0..n.saturating_sub(2) {
                    let w1 = state.inv_masses[i];
                    let w2 = state.inv_masses[i + 2];
                    let w_sum = w1 + w2;
                    if w_sum <= MATH_EPSILON {
                        continue;
                    }
                    let diff = state.positions[i + 2] - state.positions[i];
                    let len = diff.length();
                    if len > MATH_EPSILON && len < rest_bend_len {
                        let corr = diff * (((len - rest_bend_len) / len) * bend_k);
                        state.positions[i] += corr * (w1 / w_sum);
                        state.positions[i + 2] -= corr * (w2 / w_sum);
                    }
                }
            }
        }

        // 4. Capsule & per-cylinder collisions + isolated Capstan wrap angle accumulation (`IM-20`)
        total_contacts = 0;
        cyl_wraps.fill(0.0);
        let mut prev_cyl_hit: Option<(usize, Vec3)> = None;
        for i in 1..n {
            for cap in capsules {
                let (resolved, hit) =
                    resolve_point_capsule_collision(state.positions[i], rope_radius, cap);
                if hit {
                    state.positions[i] = resolved;
                    total_contacts += 1;
                }
            }
            let mut cur_cyl_hit: Option<(usize, Vec3)> = None;
            for (c_idx, cyl) in cylinders.iter().enumerate() {
                let (resolved, normal, hit) =
                    resolve_point_cylinder_collision(state.positions[i], rope_radius, cyl);
                if hit {
                    state.positions[i] = resolved;
                    total_contacts += 1;
                    cur_cyl_hit = Some((c_idx, normal));
                }
            }
            // Accumulate wrap angle only across consecutive particles contacting the SAME cylinder.
            if let (Some((prev_idx, prev_n)), Some((cur_idx, cur_n))) = (prev_cyl_hit, cur_cyl_hit)
            {
                if prev_idx == cur_idx {
                    let ang = prev_n.dot(cur_n).clamp(-1.0, 1.0).acos();
                    if ang.is_finite() {
                        cyl_wraps[cur_idx] += ang;
                    }
                }
            }
            // Apply Capstan tangential-only friction damping scaled by actual per-cylinder wrap angle.
            if let Some((cur_idx, cur_n)) = cur_cyl_hit {
                let theta_c = cyl_wraps[cur_idx];
                if capstan_mu > 0.0 && theta_c > 1e-6 {
                    let friction_keep = (-capstan_mu * theta_c * (sub_dt * 15.0))
                        .exp()
                        .clamp(0.15, 1.0);
                    let vel = state.positions[i] - state.prev_positions[i];
                    let v_n = cur_n * vel.dot(cur_n);
                    let v_t = vel - v_n;
                    state.prev_positions[i] = state.positions[i] - (v_n + v_t * friction_keep);
                }
            }
            prev_cyl_hit = cur_cyl_hit;
        }
        wrap_angle = cyl_wraps.iter().copied().sum();
    }

    state.contact_count = total_contacts;
    state.wrap_angle_rad = wrap_angle;
    state.capstan_hold_ratio = capstan_holding_tension(1.0, capstan_mu, wrap_angle);
    Ok(())
}

/// Builds a 6–8 sided Dynamic Swept Tube `LowPolyMesh` from live rope particle positions (`§2.10`).
pub fn build_rope_swept_tube_mesh(
    positions: &[Vec3],
    radius: f32,
    radial_sides: usize,
    material: PaletteIndex,
) -> Result<LowPolyMesh, CoreError> {
    let sides = radial_sides.clamp(6, 12);
    generate_curve_tube_mesh_from_points(positions, radius, sides, material, true)
}

/// Singularity-free quaternion mapping `+Y` onto `dir`, using a deterministic `+X` 180° flip
/// when `dir ≈ -Y` (default hanging rope direction, `IM-20`).
fn quat_align_y_to_dir(dir: Vec3) -> Quat {
    let d = dir.normalize_or_zero();
    if d.length_squared() < 1e-8 {
        return Quat::IDENTITY;
    }
    let dot = Vec3::Y.dot(d);
    if dot >= 0.999_999 {
        Quat::IDENTITY
    } else if dot <= -0.999_999 {
        Quat::from_axis_angle(Vec3::X, std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(Vec3::Y, d).normalize()
    }
}

/// Bakes simulated rope particle frames into a `.glb`-exportable skeletal bone chain
/// (`Rope_0..Rope_{N-1}`) with matching `AnimationClip` rotations derived from `(p_{i+1} - p_i)`.
pub fn bake_rope_frames_to_bone_chain(
    frames: &[Vec<Vec3>],
    fps: f32,
    clip_name: &str,
) -> Result<(Vec<Bone>, AnimationClip), CoreError> {
    let fps = ensure_finite_f32(fps)?.clamp(1.0, 120.0);
    if frames.is_empty() || frames[0].len() < 2 {
        return Err(CoreError::OutOfBounds);
    }
    let n_pts = frames[0].len();
    for pts in frames {
        if pts.len() != n_pts {
            return Err(CoreError::OutOfBounds);
        }
        for &pt in pts {
            ensure_finite_vec3(pt)?;
        }
    }
    let n_bones = n_pts - 1;
    let mut bones = Vec::with_capacity(n_bones);
    let mut rest_world_rots = Vec::with_capacity(n_bones);

    for i in 0..n_bones {
        let seg = frames[0][i + 1] - frames[0][i];
        let dir = seg.normalize_or_zero();
        let world_rot = quat_align_y_to_dir(dir);
        let parent_rot = if i == 0 {
            Quat::IDENTITY
        } else {
            rest_world_rots[i - 1]
        };
        let local_rot = (parent_rot.conjugate() * world_rot).normalize();
        let local_pos = if i == 0 {
            frames[0][0]
        } else {
            Vec3::new(0.0, (frames[0][i] - frames[0][i - 1]).length(), 0.0)
        };
        rest_world_rots.push(world_rot);
        bones.push(Bone::new(
            BoneId(i as u32),
            format!("Rope_{i}"),
            i.checked_sub(1).map(|p| BoneId(p as u32)),
            Transform {
                translation: local_pos,
                rotation: local_rot,
                scale: Vec3::ONE,
            },
        ));
    }

    let duration_secs = ((frames.len().saturating_sub(1)) as f32 / fps).max(1.0 / fps);
    let mut channels = Vec::with_capacity(n_bones);
    for i in 0..n_bones {
        let mut keys = Vec::with_capacity(frames.len());
        let mut prev_local_rot: Option<Quat> = None;
        for (fi, pts) in frames.iter().enumerate() {
            let dir_i = (pts[i + 1] - pts[i]).normalize_or_zero();
            let world_rot = quat_align_y_to_dir(dir_i);
            let parent_rot = if i == 0 {
                Quat::IDENTITY
            } else {
                let p_dir = (pts[i] - pts[i - 1]).normalize_or_zero();
                quat_align_y_to_dir(p_dir)
            };
            let mut local_rot = (parent_rot.conjugate() * world_rot).normalize();
            if let Some(prev_q) = prev_local_rot {
                if prev_q.dot(local_rot) < 0.0 {
                    local_rot = -local_rot;
                }
            }
            prev_local_rot = Some(local_rot);
            let translation = if i == 0 {
                pts[0]
            } else {
                bones[i].rest_local.translation
            };
            keys.push(Keyframe {
                time_secs: fi as f32 / fps,
                translation,
                rotation: local_rot,
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            });
        }
        channels.push(BoneChannel {
            bone_id: BoneId(i as u32),
            keyframes: keys,
        });
    }

    let mut clip = AnimationClip::new_empty(clip_name.to_string(), duration_secs);
    clip.channels = channels;
    Ok((bones, clip))
}

/// Parameters for 2D Verlet cloth grid + capsule collision (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VerletClothGridParams {
    pub cols: usize,
    pub rows: usize,
    pub spacing: f32,
    pub damping: f32,
    pub gravity: Vec3,
    pub substeps: usize,
    pub particle_radius: f32,
}

impl Default for VerletClothGridParams {
    fn default() -> Self {
        Self {
            cols: 6,
            rows: 8,
            spacing: 0.12,
            damping: 0.99,
            gravity: Vec3::new(0.0, -DEFAULT_GRAVITY_MPS2, 0.0),
            substeps: 4,
            particle_radius: 0.015,
        }
    }
}

/// Live 2D cloth grid state with top-row pinned vertices (`inv_mass = 0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerletClothGridState {
    pub cols: usize,
    pub rows: usize,
    pub spacing: f32,
    pub positions: Vec<Vec3>,
    pub prev_positions: Vec<Vec3>,
    pub inv_masses: Vec<f32>,
}

impl VerletClothGridState {
    pub fn new_hanging(origin: Vec3, params: &VerletClothGridParams) -> Result<Self, CoreError> {
        let origin = ensure_finite_vec3(origin)?;
        let cols = params.cols.clamp(2, 24);
        let rows = params.rows.clamp(2, 24);
        let spacing = ensure_finite_f32(params.spacing)?.clamp(0.01, 2.0);
        let mut positions = Vec::with_capacity(cols * rows);
        let mut inv_masses = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            for c in 0..cols {
                let x = (c as f32 - 0.5 * (cols - 1) as f32) * spacing;
                let y = -(r as f32) * spacing;
                positions.push(origin + Vec3::new(x, y, 0.0));
                inv_masses.push(if r == 0 { 0.0 } else { 1.0 });
            }
        }
        let prev_positions = positions.clone();
        Ok(Self {
            cols,
            rows,
            spacing,
            positions,
            prev_positions,
            inv_masses,
        })
    }
}

/// Advances [`VerletClothGridState`] with structural constraints and body/leg capsule collision (`§2.10`).
pub fn step_verlet_cloth_grid(
    state: &mut VerletClothGridState,
    dt: f32,
    wind_accel: Vec3,
    capsules: &[CapsuleCollider],
    params: &VerletClothGridParams,
) -> Result<(), CoreError> {
    let dt = ensure_finite_f32(dt)?.clamp(0.0, 0.1);
    let wind = ensure_finite_vec3(wind_accel)?;
    let gravity = ensure_finite_vec3(params.gravity)?;
    let damping = ensure_finite_f32(params.damping)?.clamp(0.90, 1.0);
    let particle_radius = ensure_finite_f32(params.particle_radius)?.max(0.0);
    if dt <= 1e-6 {
        return Ok(());
    }
    let substeps = params.substeps.clamp(2, 8);
    let sub_dt = dt / substeps as f32;
    let sub_dt_sq = sub_dt * sub_dt;
    let cols = state.cols;
    let rows = state.rows;
    let rest = state.spacing;

    for _ in 0..substeps {
        let accel = gravity + wind;
        for i in 0..state.positions.len() {
            if state.inv_masses[i] <= 0.0 {
                continue;
            }
            let cur = state.positions[i];
            let vel = (cur - state.prev_positions[i]) * damping;
            state.prev_positions[i] = cur;
            state.positions[i] = cur + vel + accel * sub_dt_sq;
        }
        for _ in 0..3 {
            for r in 0..rows {
                for c in 0..cols {
                    let i = r * cols + c;
                    if c + 1 < cols {
                        solve_distance_pair(state, i, i + 1, rest);
                    }
                    if r + 1 < rows {
                        solve_distance_pair(state, i, i + cols, rest);
                    }
                }
            }
        }
        for i in 0..state.positions.len() {
            if state.inv_masses[i] <= 0.0 {
                continue;
            }
            for cap in capsules {
                let (resolved, hit) =
                    resolve_point_capsule_collision(state.positions[i], particle_radius, cap);
                if hit {
                    state.positions[i] = resolved;
                }
            }
        }
    }
    Ok(())
}

fn solve_distance_pair(state: &mut VerletClothGridState, a: usize, b: usize, rest: f32) {
    let w1 = state.inv_masses[a];
    let w2 = state.inv_masses[b];
    let w_sum = w1 + w2;
    if w_sum <= MATH_EPSILON {
        return;
    }
    let diff = state.positions[b] - state.positions[a];
    let len = diff.length();
    if len <= MATH_EPSILON {
        return;
    }
    let corr = diff * ((len - rest) / len);
    state.positions[a] += corr * (w1 / w_sum);
    state.positions[b] -= corr * (w2 / w_sum);
}

/// Basic speech viseme enum (`A/I/U/E/O/M`, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisemeKind {
    #[default]
    Neutral,
    A,
    I,
    U,
    E,
    O,
    M,
}

impl VisemeKind {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "neutral" | "none" => Some(Self::Neutral),
            "a" | "aa" => Some(Self::A),
            "i" | "ee" => Some(Self::I),
            "u" | "oo" => Some(Self::U),
            "e" | "eh" => Some(Self::E),
            "o" | "oh" => Some(Self::O),
            "m" | "p" | "b" => Some(Self::M),
            _ => None,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Neutral => 0,
            Self::A => 1,
            Self::I => 2,
            Self::U => 3,
            Self::E => 4,
            Self::O => 5,
            Self::M => 6,
        }
    }
}

/// Parameters for Natural Blink, Micro-Saccades & Facial Micro-Motion (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FacialMicroMotionParams {
    /// Minimum blink interval in seconds (default `3.0`).
    pub blink_min_interval_s: f32,
    /// Maximum blink interval in seconds (default `6.0`).
    pub blink_max_interval_s: f32,
    /// Fast eyelid close duration in seconds (default `0.07` = `70 ms`).
    pub blink_close_s: f32,
    /// Eyelid open recovery duration in seconds (default `0.13` = `130 ms`).
    pub blink_open_s: f32,
    /// Minimum idle micro-saccade magnitude in degrees (default `0.5°`).
    pub saccade_min_deg: f32,
    /// Maximum idle micro-saccade magnitude in degrees (default `2.0°`).
    pub saccade_max_deg: f32,
    pub seed: u32,
}

impl Default for FacialMicroMotionParams {
    fn default() -> Self {
        Self {
            blink_min_interval_s: 3.0,
            blink_max_interval_s: 6.0,
            blink_close_s: 0.07,
            blink_open_s: 0.13,
            saccade_min_deg: 0.5,
            saccade_max_deg: 2.0,
            seed: 7,
        }
    }
}

/// Instantaneous facial rig sample (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FacialRigSample {
    /// Eyelid blink closure weight in `[0, 1]`.
    pub blink_weight: f32,
    /// Idle eyeball micro-saccade yaw offset (`±0.5°..2.0°`).
    pub saccade_yaw_deg: f32,
    /// Idle eyeball micro-saccade pitch offset (`±0.5°..2.0°`).
    pub saccade_pitch_deg: f32,
    /// Jaw hinge opening angle (`0°..+35°`).
    pub jaw_pitch_deg: f32,
    /// Subtle brow blendshape weight in `[0, 1]`.
    pub brow_raise: f32,
    /// Cheek squint blendshape weight in `[0, 1]`.
    pub cheek_squint: f32,
    /// Viseme weights `[Neutral, A, I, U, E, O, M]`.
    pub viseme_weights: [f32; 7],
}

/// Evaluates deterministic natural blink (3–6s interval, 70ms close / 130ms open),
/// idle micro-saccades (`0.5°–2.0°`), jaw hinge (`0°..+35°`), and viseme weights (`§2.10`).
pub fn evaluate_facial_micro_motion(
    time_s: f32,
    viseme: VisemeKind,
    viseme_strength: f32,
    params: &FacialMicroMotionParams,
) -> FacialRigSample {
    let t = if time_s.is_finite() {
        time_s.max(0.0)
    } else {
        0.0
    };
    let min_iv = if params.blink_min_interval_s.is_finite() {
        params.blink_min_interval_s.clamp(1.0, 15.0)
    } else {
        3.0
    };
    let max_iv = if params.blink_max_interval_s.is_finite() {
        params.blink_max_interval_s.clamp(min_iv, 20.0)
    } else {
        min_iv.max(6.0)
    };
    let close_s = if params.blink_close_s.is_finite() {
        params.blink_close_s.clamp(0.02, 0.3)
    } else {
        0.07
    };
    let open_s = if params.blink_open_s.is_finite() {
        params.blink_open_s.clamp(0.03, 0.5)
    } else {
        0.13
    };

    // Deterministic continuous cumulative blink schedule (`IM-17`):
    // Fold large timestamps over a 256-cycle deterministic super-period so evaluation is O(1)
    // while preserving strict C0 continuity across every cycle boundary.
    const BLINK_EPOCH_CYCLES: i32 = 256;
    let cycle_period_at = |idx: i32| -> f32 {
        let r_iv = hash_unit_f32(idx, 11, 3, params.seed);
        min_iv + (max_iv - min_iv) * r_iv
    };
    let epoch_duration: f32 = (0..BLINK_EPOCH_CYCLES)
        .map(cycle_period_at)
        .sum::<f32>()
        .max(min_iv);
    let t_epoch = t.rem_euclid(epoch_duration);
    let mut cursor = 0.0f32;
    let mut local_t = 0.0f32;
    for idx in 0..BLINK_EPOCH_CYCLES {
        let period = cycle_period_at(idx);
        if t_epoch < cursor + period || idx + 1 == BLINK_EPOCH_CYCLES {
            local_t = (t_epoch - cursor).max(0.0);
            break;
        }
        cursor += period;
    }
    let blink_weight = if local_t < close_s {
        (local_t / close_s).clamp(0.0, 1.0)
    } else if local_t < close_s + open_s {
        1.0 - ((local_t - close_s) / open_s).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // Idle micro-saccades (~1.25s dwell intervals, 0.5°..2.0° amplitude).
    let sac_idx = (t / 1.25).floor().rem_euclid(1_048_576.0) as i32;
    let r_mag = hash_unit_f32(sac_idx, 23, 5, params.seed);
    let r_ang = hash_unit_f32(sac_idx, 37, 7, params.seed) * TAU;
    let sac_min = if params.saccade_min_deg.is_finite() {
        params.saccade_min_deg.clamp(0.0, 5.0)
    } else {
        0.5
    };
    let sac_max = if params.saccade_max_deg.is_finite() {
        params.saccade_max_deg.max(sac_min).clamp(sac_min, 5.0)
    } else {
        sac_min.max(2.0)
    };
    let mag_deg = sac_min + (sac_max - sac_min) * r_mag;
    let saccade_yaw_deg = mag_deg * r_ang.cos();
    let saccade_pitch_deg = mag_deg * r_ang.sin() * 0.7;

    let strength = if viseme_strength.is_finite() {
        viseme_strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut viseme_weights = [0.0f32; 7];
    viseme_weights[viseme.index()] = strength;
    if viseme != VisemeKind::Neutral {
        viseme_weights[0] = (1.0 - strength).clamp(0.0, 1.0);
    } else {
        viseme_weights[0] = 1.0;
    }

    let base_jaw = match viseme {
        VisemeKind::Neutral => 0.0,
        VisemeKind::A => 28.0,
        VisemeKind::I => 10.0,
        VisemeKind::U => 14.0,
        VisemeKind::E => 18.0,
        VisemeKind::O => 24.0,
        VisemeKind::M => 0.0,
    };
    let jaw_pitch_deg = (base_jaw * strength).clamp(0.0, 35.0);
    let brow_raise = (0.12 * (t * 0.7).sin().max(0.0) + 0.15 * strength).clamp(0.0, 1.0);
    let cheek_squint =
        (0.30 * blink_weight + 0.20 * viseme_weights[VisemeKind::I.index()]).clamp(0.0, 1.0);

    FacialRigSample {
        blink_weight,
        saccade_yaw_deg,
        saccade_pitch_deg,
        jaw_pitch_deg,
        brow_raise,
        cheek_squint,
        viseme_weights,
    }
}

/// Single directional Gerstner wave component (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GerstnerWaveComponent {
    pub direction_xz: Vec2,
    pub amplitude: f32,
    pub wavelength: f32,
    /// Steepness `Q in [0, 1]` (higher = sharper crests and broader troughs).
    pub steepness: f32,
    /// Phase speed multiplier (`1.0` = deep-water dispersion `sqrt(g * k)`).
    pub speed_scale: f32,
}

impl Default for GerstnerWaveComponent {
    fn default() -> Self {
        Self {
            direction_xz: Vec2::new(1.0, 0.35).normalize(),
            amplitude: 0.25,
            wavelength: 6.0,
            steepness: 0.55,
            speed_scale: 1.0,
        }
    }
}

/// Sampled Gerstner water surface position, elevation, and analytic normal (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WaterSurfaceSample {
    pub position: Vec3,
    pub height: f32,
    pub normal: Vec3,
}

/// Evaluates the sum of directional Gerstner waves at horizontal coordinate `xz` and `time_s`,
/// returning displaced position, vertical height, and exact analytic surface normal (`§2.10`).
fn eval_gerstner_with_jacobian(
    xz: Vec2,
    time_s: f32,
    waves: &[GerstnerWaveComponent],
) -> (WaterSurfaceSample, [f32; 4]) {
    if !xz.is_finite() || !time_s.is_finite() || waves.is_empty() {
        return (
            WaterSurfaceSample {
                position: Vec3::new(xz.x, 0.0, xz.y),
                height: 0.0,
                normal: Vec3::Y,
            },
            [1.0, 0.0, 0.0, 1.0],
        );
    }

    let mut disp = Vec3::ZERO;
    let mut tangent_x = Vec3::X;
    let mut tangent_z = Vec3::Z;

    for wave in waves {
        if !wave.direction_xz.is_finite()
            || !wave.amplitude.is_finite()
            || !wave.wavelength.is_finite()
            || !wave.steepness.is_finite()
            || !wave.speed_scale.is_finite()
        {
            continue;
        }
        let dir = wave.direction_xz.normalize_or_zero();
        if dir.length_squared() < 1e-8 || wave.amplitude <= 0.0 || wave.wavelength <= 1e-3 {
            continue;
        }
        let k = TAU / wave.wavelength.max(0.05);
        let c = (DEFAULT_GRAVITY_MPS2 / k).sqrt() * wave.speed_scale.clamp(0.1, 5.0);
        let a = wave.amplitude;
        let q = wave.steepness.clamp(0.0, 0.95) / (k * a * waves.len() as f32).max(1e-4);
        let qa = q * a;
        let phase = k * (dir.x * xz.x + dir.y * xz.y) - k * c * time_s;
        let cos_p = phase.cos();
        let sin_p = phase.sin();

        disp.x += qa * dir.x * cos_p;
        disp.y += a * sin_p;
        disp.z += qa * dir.y * cos_p;

        let wa = k * a;
        tangent_x += Vec3::new(
            -q * dir.x * dir.x * wa * sin_p,
            dir.x * wa * cos_p,
            -q * dir.x * dir.y * wa * sin_p,
        );
        tangent_z += Vec3::new(
            -q * dir.x * dir.y * wa * sin_p,
            dir.y * wa * cos_p,
            -q * dir.y * dir.y * wa * sin_p,
        );
    }

    let normal = tangent_z.cross(tangent_x).normalize_or_zero();
    let normal = if normal.length_squared() < 1e-8 {
        Vec3::Y
    } else if normal.y < 0.0 {
        -normal
    } else {
        normal
    };
    let pos = Vec3::new(xz.x + disp.x, disp.y, xz.y + disp.z);
    (
        WaterSurfaceSample {
            position: pos,
            height: disp.y,
            normal,
        },
        [tangent_x.x, tangent_z.x, tangent_x.z, tangent_z.z],
    )
}

pub fn sample_gerstner_wave(
    xz: Vec2,
    time_s: f32,
    waves: &[GerstnerWaveComponent],
) -> WaterSurfaceSample {
    eval_gerstner_with_jacobian(xz, time_s, waves).0
}

/// Evaluates Gerstner wave height and analytic normal at an exact world-space horizontal position
/// `world_xz` using analytic 2D Newton-Raphson (up to 8 iterations) to invert the Gerstner
/// horizontal displacement (`IM-18`).
pub fn sample_gerstner_wave_at_world_xz(
    world_xz: Vec2,
    time_s: f32,
    waves: &[GerstnerWaveComponent],
) -> WaterSurfaceSample {
    if !world_xz.is_finite() || !time_s.is_finite() || waves.is_empty() {
        return WaterSurfaceSample {
            position: Vec3::new(world_xz.x, 0.0, world_xz.y),
            height: 0.0,
            normal: Vec3::Y,
        };
    }
    let mut query_xz = world_xz;
    let (mut sample, mut jac) = eval_gerstner_with_jacobian(query_xz, time_s, waves);
    for _ in 0..8 {
        let err = Vec2::new(
            sample.position.x - world_xz.x,
            sample.position.z - world_xz.y,
        );
        if err.length_squared() <= 1e-10 {
            break;
        }
        let [j00, j01, j10, j11] = jac;
        let det = j00 * j11 - j01 * j10;
        let step = if det.is_finite() && det.abs() > 1e-4 {
            let inv_det = 1.0 / det;
            Vec2::new(
                (j11 * err.x - j01 * err.y) * inv_det,
                (-j10 * err.x + j00 * err.y) * inv_det,
            )
        } else {
            err * 0.5
        };
        if !step.is_finite() {
            break;
        }
        query_xz -= step;
        let next = eval_gerstner_with_jacobian(query_xz, time_s, waves);
        sample = next.0;
        jac = next.1;
    }
    sample
}

/// Floating rigid-body hull configuration for Archimedes buoyancy (`§2.10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuoyancyBodyParams {
    /// Fluid density `rho` in kg/m³ (freshwater `1000.0`, seawater `1025.0`).
    pub water_density_kg_m3: f32,
    pub gravity: f32,
    pub body_mass_kg: f32,
    /// Local-space pontoon/hull sample points used to integrate submerged volume & wave tilt.
    pub sample_points_local: Vec<Vec3>,
    /// Displaced volume per fully submerged sample point (m³).
    pub point_volume_m3: f32,
    /// Vertical immersion depth at which a sample point reaches 100% submergence (m).
    pub full_submerge_depth_m: f32,
}

impl Default for BuoyancyBodyParams {
    fn default() -> Self {
        Self {
            water_density_kg_m3: 1025.0,
            gravity: DEFAULT_GRAVITY_MPS2,
            body_mass_kg: 180.0,
            sample_points_local: vec![
                Vec3::new(-0.7, 0.0, -1.2),
                Vec3::new(0.7, 0.0, -1.2),
                Vec3::new(-0.7, 0.0, 1.2),
                Vec3::new(0.7, 0.0, 1.2),
            ],
            point_volume_m3: 0.12,
            full_submerge_depth_m: 0.45,
        }
    }
}

/// Archimedes buoyancy evaluation result (`F_b = rho * V_submerged * g`, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BuoyancyStepResult {
    pub equilibrium_position: Vec3,
    pub aligned_rotation: Quat,
    pub submerged_volume_m3: f32,
    pub buoyancy_force_n: f32,
    pub weight_force_n: f32,
    pub net_vertical_force_n: f32,
    pub average_water_normal: Vec3,
    pub is_floating: bool,
}

/// Evaluates Archimedes buoyancy (`F_b = rho * V_submerged * g`) and wave-normal pitch/roll
/// alignment for a boat/buoy over active Gerstner waves (`§2.10`).
pub fn evaluate_archimedes_buoyancy(
    position: Vec3,
    rotation: Quat,
    time_s: f32,
    waves: &[GerstnerWaveComponent],
    body: &BuoyancyBodyParams,
) -> Result<BuoyancyStepResult, CoreError> {
    let pos = ensure_finite_vec3(position)?;
    let rot = ensure_finite_quat(rotation)?;
    let time_s = ensure_finite_f32(time_s)?;
    if body.sample_points_local.is_empty() {
        return Err(CoreError::OutOfBounds);
    }

    let rho = ensure_finite_f32(body.water_density_kg_m3)?.clamp(100.0, 2000.0);
    let g = ensure_finite_f32(body.gravity)?.clamp(0.1, 50.0);
    let mass = ensure_finite_f32(body.body_mass_kg)?.clamp(0.1, 1_000_000.0);
    let depth_full = ensure_finite_f32(body.full_submerge_depth_m)?.clamp(0.05, 10.0);
    let pt_vol = ensure_finite_f32(body.point_volume_m3)?.clamp(1e-4, 500.0);

    let mut submerged_vol = 0.0f32;
    let mut avg_water_y = 0.0f32;
    let mut avg_local_y = 0.0f32;
    let mut avg_normal = Vec3::ZERO;
    let mut pontoon_samples: Vec<(Vec3, f32)> = Vec::with_capacity(body.sample_points_local.len());

    for &local_pt in &body.sample_points_local {
        let local_pt = ensure_finite_vec3(local_pt)?;
        let rotated_local = rot * local_pt;
        let world_pt = pos + rotated_local;
        let sample =
            sample_gerstner_wave_at_world_xz(Vec2::new(world_pt.x, world_pt.z), time_s, waves);
        avg_water_y += sample.height;
        avg_local_y += rotated_local.y;
        avg_normal += sample.normal;
        let sub_depth = (sample.height - world_pt.y).max(0.0);
        let sub_frac = (sub_depth / depth_full).clamp(0.0, 1.0);
        submerged_vol += pt_vol * sub_frac;
        pontoon_samples.push((rotated_local, sub_frac));
    }

    let inv_n = 1.0 / body.sample_points_local.len() as f32;
    avg_water_y *= inv_n;
    avg_local_y *= inv_n;
    let avg_normal = avg_normal.normalize_or_zero();
    let avg_normal = if avg_normal.length_squared() < 1e-8 {
        Vec3::Y
    } else {
        avg_normal
    };

    let buoyancy_force_n = rho * submerged_vol * g;
    let weight_force_n = mass * g;
    let net_vertical_force_n = buoyancy_force_n - weight_force_n;

    // Equilibrium draft depth accounting for pontoon local_pt.y and true sinking when overweight (`IM-18`).
    let total_capacity_vol = pt_vol * body.sample_points_local.len() as f32;
    let capacity_mass = (total_capacity_vol * rho).max(1e-6);
    let is_floating = capacity_mass >= mass;
    let eq_sub_frac = if is_floating {
        (mass / capacity_mass).clamp(0.0, 1.0)
    } else {
        // Unclamped sink ratio (> 1.0) ensures negatively buoyant bodies sink below full submergence.
        (mass / capacity_mass).clamp(1.001, 100.0)
    };
    let eq_y = avg_water_y - avg_local_y - eq_sub_frac * depth_full;

    // Compute hydrostatic pontoon tilt torque (higher submergence on one side lifts that side).
    let mean_sub_frac = pontoon_samples.iter().map(|(_, s)| *s).sum::<f32>() * inv_n;
    let mut torque_tilt_xz = Vec2::ZERO;
    let mut span_sq_sum = 0.0f32;
    for &(rel_pt, sub_frac) in &pontoon_samples {
        let delta_sub = sub_frac - mean_sub_frac;
        torque_tilt_xz.x -= rel_pt.x * delta_sub;
        torque_tilt_xz.y -= rel_pt.z * delta_sub;
        span_sq_sum += rel_pt.x * rel_pt.x + rel_pt.z * rel_pt.z;
    }
    let torque_up_bias = if span_sq_sum > 1e-4 {
        let scale = (depth_full / span_sq_sum.sqrt()).clamp(0.0, 0.75);
        Vec3::new(torque_tilt_xz.x * scale, 0.0, torque_tilt_xz.y * scale)
    } else {
        Vec3::ZERO
    };
    let target_up = (avg_normal + torque_up_bias).normalize_or_zero();
    let target_up = if target_up.length_squared() < 1e-8 || target_up.y <= 0.1 {
        avg_normal
    } else {
        target_up
    };

    // Preserve body's yaw while tilting its up axis safely with zero-safe normalization (`IM-18`).
    let yaw_fwd = rot * Vec3::NEG_Z;
    let mut proj_fwd = (yaw_fwd - target_up * yaw_fwd.dot(target_up)).normalize_or_zero();
    if proj_fwd.length_squared() < 1e-6 {
        let fallback_fwd = if target_up.z.abs() < 0.9 {
            Vec3::NEG_Z
        } else {
            Vec3::X
        };
        proj_fwd = (fallback_fwd - target_up * fallback_fwd.dot(target_up)).normalize_or_zero();
    }
    let mut right = proj_fwd.cross(target_up).normalize_or_zero();
    if right.length_squared() < 1e-6 {
        let alt = if target_up.x.abs() < 0.9 {
            Vec3::X
        } else {
            Vec3::Z
        };
        right = alt.cross(target_up).normalize_or_zero();
    }
    let ortho_fwd = target_up.cross(right).normalize_or_zero();
    let aligned_rotation = if right.length_squared() > 1e-6 && ortho_fwd.length_squared() > 1e-6 {
        Quat::from_mat3(&glam::Mat3::from_cols(right, target_up, -ortho_fwd)).normalize()
    } else {
        rot
    };

    Ok(BuoyancyStepResult {
        equilibrium_position: Vec3::new(pos.x, eq_y, pos.z),
        aligned_rotation,
        submerged_volume_m3: submerged_vol,
        buoyancy_force_n,
        weight_force_n,
        net_vertical_force_n,
        average_water_normal: avg_normal,
        is_floating,
    })
}
