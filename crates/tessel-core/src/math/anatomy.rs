//! Phase M5 (`§2.7`) — Anatomical Bone Physics & Rational Joint Constraints for
//! Humanoid, Quadruped (cat/dog), and Avian (chicken/bird) rigs:
//! - Swing–Twist quaternion decomposition (anti-gimbal lock)
//! - Elliptical / asymmetric swing cone with 15% soft-limit spring resistance
//! - Hinge (1-DOF), Saddle (2-DOF), and Ball-and-Socket (3-DOF) joint profiles
//! - Eye Listing's Law (`0°` roll) + coupled vergence + eyelid pitch follow
//! - Avian world-space head stabilization & coupled wing Z-fold
//! - Center of Mass & Foot Support Polygon physical balance evaluation

use std::f32::consts::PI;

use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::CharacterRig;
use crate::error::CoreError;

use super::nano::{
    ensure_finite_f32, ensure_finite_quat, ensure_finite_vec2, ensure_finite_vec3, MATH_EPSILON,
};
use super::spatial2d::{convex_hull_2d, distance_to_segment_2d, point_in_polygon_2d};
use super::transform::safe_quat_normalize;

/// Default soft-limit damping band (last 15% before hard anatomical boundary, `§2.7`).
pub const DEFAULT_SOFT_LIMIT_FRACTION: f32 = 0.15;

/// Anatomical joint degree-of-freedom classification (`§2.7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointDofKind {
    /// 1-DOF planar hinge (elbow, knee, PIP, DIP).
    Hinge,
    /// 2-DOF saddle joint without axial twist (wrist, ankle, thumb CMC, finger MCP, eye).
    Saddle,
    /// 3-DOF ball-and-socket (shoulder, hip, neck, spine vertebra).
    #[default]
    BallAndSocket,
}

/// Species preset for rational anatomical joint constraint tables (`§2.7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnatomySpecies {
    #[default]
    Humanoid,
    Quadruped,
    Avian,
}

impl AnatomySpecies {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "humanoid" | "human" | "biped" => Some(Self::Humanoid),
            "quadruped" | "cat" | "dog" | "animal" => Some(Self::Quadruped),
            "avian" | "bird" | "chicken" => Some(Self::Avian),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Humanoid => "humanoid",
            Self::Quadruped => "quadruped",
            Self::Avian => "avian",
        }
    }
}

/// Result of exact Swing–Twist quaternion decomposition (`q = swing * twist`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SwingTwistDecomposition {
    pub swing: Quat,
    pub twist: Quat,
    /// Signed twist angle around `twist_axis` in radians `[-PI, PI]`.
    pub twist_angle_rad: f32,
    /// Swing component angle around local perpendicular X-swing axis (radians).
    pub swing_x_rad: f32,
    /// Swing component angle around local perpendicular Y-swing axis (radians).
    pub swing_y_rad: f32,
}

/// Builds an orthonormal swing basis `(swing_x, swing_y)` perpendicular to unit `twist_axis`.
/// For the canonical bone axis `twist_axis = +Y`, returns `(+X, +Z)` so positive swing angles
/// match `EulerRot::XYZ` (`Bone::clamp_rotation_quat`) without Z-axis sign inversion (`IM-25`).
fn swing_basis_for_axis(twist_axis: Vec3) -> (Vec3, Vec3) {
    let t = twist_axis.normalize_or_zero();
    let t = if t.length_squared() < 1e-8 {
        Vec3::Y
    } else {
        t
    };
    let ref_v = if t.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
    let sx = (ref_v - t * ref_v.dot(t)).normalize();
    let sy = sx.cross(t).normalize();
    (sx, sy)
}

/// Decomposes a rotation quaternion `q` into `q = swing * twist` around `twist_axis`
/// without Euler gimbal lock (`§2.7`).
pub fn decompose_swing_twist(
    q: Quat,
    twist_axis: Vec3,
) -> Result<SwingTwistDecomposition, CoreError> {
    let q = safe_quat_normalize(ensure_finite_quat(q)?);
    let axis = ensure_finite_vec3(twist_axis)?.normalize_or_zero();
    let axis = if axis.length_squared() < 1e-8 {
        Vec3::Y
    } else {
        axis
    };

    let v = Vec3::new(q.x, q.y, q.z);
    let proj = axis * v.dot(axis);
    let mut twist = Quat::from_xyzw(proj.x, proj.y, proj.z, q.w);
    if twist.length_squared() < 1e-10 {
        twist = Quat::IDENTITY;
    } else {
        twist = twist.normalize();
    }
    if twist.w < 0.0 {
        twist = -twist;
    }
    let mut swing = safe_quat_normalize(q * twist.conjugate());
    if swing.w < 0.0 {
        swing = -swing;
    }

    let twist_v = Vec3::new(twist.x, twist.y, twist.z);
    let twist_sin = twist_v.dot(axis);
    let twist_angle_rad = 2.0 * twist_sin.atan2(twist.w);

    let (sx_axis, sy_axis) = swing_basis_for_axis(axis);
    let swing_v = Vec3::new(swing.x, swing.y, swing.z);
    let swing_len = swing_v.length();
    let (swing_x_rad, swing_y_rad) = if swing_len > 1e-7 {
        let total_angle = 2.0 * swing_len.atan2(swing.w);
        let dir = swing_v / swing_len;
        (
            total_angle * dir.dot(sx_axis),
            total_angle * dir.dot(sy_axis),
        )
    } else {
        (0.0, 0.0)
    };

    Ok(SwingTwistDecomposition {
        swing,
        twist,
        twist_angle_rad,
        swing_x_rad,
        swing_y_rad,
    })
}

/// Asymmetric elliptical cone & twist limits with soft-limit spring zone (`§2.7`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct JointAngularLimit {
    pub dof: JointDofKind,
    /// Minimum twist angle in degrees (`<= 0` typically).
    pub twist_min_deg: f32,
    /// Maximum twist angle in degrees (`>= 0` typically).
    pub twist_max_deg: f32,
    /// Positive swing-X limit (e.g. flexion / forward) in degrees (`>= 0`).
    pub swing_pos_x_deg: f32,
    /// Negative swing-X limit (e.g. extension / backward) in degrees (`<= 0`).
    pub swing_neg_x_deg: f32,
    /// Positive swing-Y limit (e.g. abduction / outward) in degrees (`>= 0`).
    pub swing_pos_y_deg: f32,
    /// Negative swing-Y limit (e.g. adduction / inward) in degrees (`<= 0`).
    pub swing_neg_y_deg: f32,
    /// Soft-limit spring resistance fraction at outer boundary (`0.0..=0.45`, default `0.15`).
    pub soft_zone_fraction: f32,
}

impl JointAngularLimit {
    /// Converts this anatomical limit to approximate Euler XYZ `(min_deg, max_deg)` bounds
    /// compatible with `Bone::rotation_limits_deg`.
    pub fn to_bone_euler_bounds_deg(&self) -> ([f32; 3], [f32; 3]) {
        (
            [
                self.swing_neg_x_deg.min(self.swing_pos_x_deg),
                self.twist_min_deg.min(self.twist_max_deg),
                self.swing_neg_y_deg.min(self.swing_pos_y_deg),
            ],
            [
                self.swing_neg_x_deg.max(self.swing_pos_x_deg),
                self.twist_min_deg.max(self.twist_max_deg),
                self.swing_neg_y_deg.max(self.swing_pos_y_deg),
            ],
        )
    }
}

/// Output of [`apply_soft_joint_limit`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SoftLimitResult {
    pub clamped_quat: Quat,
    /// Normalized elliptical cone radial ratio (`<= 1.0` after clamp; `> 1.0` means raw exceeded cone).
    pub raw_swing_ratio: f32,
    /// Normalized twist ratio (`> 1.0` means raw exceeded twist range).
    pub raw_twist_ratio: f32,
    pub in_soft_zone: bool,
    pub was_clamped: bool,
}

/// Applies smooth C1 spring resistance across the last `soft_zone` fraction of `[0, 1]`,
/// asymptotically clamping cleanly to `<= 1.0`.
fn apply_soft_knee(raw_ratio: f32, soft_zone: f32) -> (f32, bool, bool) {
    let soft = soft_zone.clamp(0.0, 0.45);
    let start = 1.0 - soft;
    if raw_ratio <= start {
        return (raw_ratio, false, false);
    }
    if soft <= 1e-5 {
        return (raw_ratio.min(1.0), false, raw_ratio > 1.0);
    }
    let excess = (raw_ratio - start) / soft;
    // Smooth saturating spring curve: start + soft * tanh(excess).
    let damped = start + soft * excess.tanh();
    (damped.min(1.0), true, raw_ratio > 1.0)
}

fn clamp_signed_soft(angle: f32, min_a: f32, max_a: f32, soft_zone: f32) -> (f32, f32, bool, bool) {
    let lo = min_a.min(max_a);
    let hi = min_a.max(max_a);
    if (hi - lo).abs() <= 1e-6 {
        let clamped = lo;
        return (
            clamped,
            if (angle - lo).abs() > 1e-4 { 2.0 } else { 0.0 },
            false,
            (angle - lo).abs() > 1e-4,
        );
    }
    if angle >= 0.0 {
        if hi <= 1e-6 {
            return (hi, 2.0, false, angle > hi + 1e-5);
        }
        let ratio = angle / hi;
        let (damped, in_soft, clamped) = apply_soft_knee(ratio, soft_zone);
        (damped * hi, ratio, in_soft, clamped)
    } else {
        if lo >= -1e-6 {
            return (lo, 2.0, false, angle < lo - 1e-5);
        }
        let ratio = angle / lo; // positive
        let (damped, in_soft, clamped) = apply_soft_knee(ratio, soft_zone);
        (damped * lo, ratio, in_soft, clamped)
    }
}

/// Enforces Swing–Twist elliptical/asymmetric cone limits with smooth 15% soft-limit resistance.
pub fn apply_soft_joint_limit(
    q: Quat,
    twist_axis: Vec3,
    limit: &JointAngularLimit,
) -> Result<SoftLimitResult, CoreError> {
    let decomp = decompose_swing_twist(q, twist_axis)?;
    let axis = ensure_finite_vec3(twist_axis)?.normalize_or_zero();
    let axis = if axis.length_squared() < 1e-8 {
        Vec3::Y
    } else {
        axis
    };
    let (sx_axis, sy_axis) = swing_basis_for_axis(axis);
    let soft = ensure_finite_f32(limit.soft_zone_fraction)?.clamp(0.0, 0.45);
    ensure_finite_f32(limit.twist_min_deg)?;
    ensure_finite_f32(limit.twist_max_deg)?;
    ensure_finite_f32(limit.swing_pos_x_deg)?;
    ensure_finite_f32(limit.swing_neg_x_deg)?;
    ensure_finite_f32(limit.swing_pos_y_deg)?;
    ensure_finite_f32(limit.swing_neg_y_deg)?;

    // 1. Clamp twist according to DOF & [twist_min_deg, twist_max_deg].
    let (clamped_twist_rad, raw_twist_ratio, twist_soft, twist_clamped) = match limit.dof {
        JointDofKind::Hinge | JointDofKind::Saddle => {
            let zeroed = decomp.twist_angle_rad.abs() > 1e-4;
            (0.0, if zeroed { 2.0 } else { 0.0 }, false, zeroed)
        }
        JointDofKind::BallAndSocket => clamp_signed_soft(
            decomp.twist_angle_rad,
            limit.twist_min_deg.to_radians(),
            limit.twist_max_deg.to_radians(),
            soft,
        ),
    };

    // 2. Clamp swing according to DOF & asymmetric elliptical cone:
    //    (theta_x / alpha_x)^2 + (theta_y / alpha_y)^2 <= 1.
    let (clamped_sx, clamped_sy, raw_swing_ratio, swing_soft, swing_clamped) = match limit.dof {
        JointDofKind::Hinge => {
            let (cx, ratio, in_soft, cl) = clamp_signed_soft(
                decomp.swing_x_rad,
                limit.swing_neg_x_deg.to_radians(),
                limit.swing_pos_x_deg.to_radians(),
                soft,
            );
            let y_clamped = decomp.swing_y_rad.abs() > 1e-4;
            (
                cx,
                0.0,
                ratio.max(if y_clamped { 2.0 } else { 0.0 }),
                in_soft,
                cl || y_clamped,
            )
        }
        JointDofKind::Saddle | JointDofKind::BallAndSocket => {
            let ax = if decomp.swing_x_rad >= 0.0 {
                limit.swing_pos_x_deg.max(0.0).to_radians()
            } else {
                limit.swing_neg_x_deg.abs().to_radians()
            };
            let ay = if decomp.swing_y_rad >= 0.0 {
                limit.swing_pos_y_deg.max(0.0).to_radians()
            } else {
                limit.swing_neg_y_deg.abs().to_radians()
            };

            // Zero-limit axes are locked to 0.0 independently so locking one axis never scales
            // down a valid angle on the perpendicular enabled axis (`IM-25`).
            let x_locked_violated = ax <= 1e-5 && decomp.swing_x_rad.abs() > 1e-4;
            let y_locked_violated = ay <= 1e-5 && decomp.swing_y_rad.abs() > 1e-4;
            let nx = if ax > 1e-5 {
                decomp.swing_x_rad / ax
            } else {
                0.0
            };
            let ny = if ay > 1e-5 {
                decomp.swing_y_rad / ay
            } else {
                0.0
            };

            let r = (nx * nx + ny * ny).sqrt();
            let raw_ratio = r.max(if x_locked_violated || y_locked_violated {
                2.0
            } else {
                0.0
            });
            if r <= 1e-6 {
                (
                    0.0,
                    0.0,
                    raw_ratio,
                    false,
                    x_locked_violated || y_locked_violated,
                )
            } else {
                let (damped_r, in_soft, cl) = apply_soft_knee(r, soft);
                let scale = damped_r / r;
                let cx = if ax > 1e-5 {
                    decomp.swing_x_rad * scale
                } else {
                    0.0
                };
                let cy = if ay > 1e-5 {
                    decomp.swing_y_rad * scale
                } else {
                    0.0
                };
                (
                    cx,
                    cy,
                    raw_ratio,
                    in_soft,
                    cl || x_locked_violated || y_locked_violated,
                )
            }
        }
    };

    let swing_vec = sx_axis * clamped_sx + sy_axis * clamped_sy;
    let swing_angle = swing_vec.length().min(PI);
    let new_swing = if swing_angle > 1e-7 {
        Quat::from_axis_angle(swing_vec / swing_angle, swing_angle)
    } else {
        Quat::IDENTITY
    };
    let new_twist = Quat::from_axis_angle(axis, clamped_twist_rad);
    let clamped_quat = safe_quat_normalize(new_swing * new_twist);

    Ok(SoftLimitResult {
        clamped_quat,
        raw_swing_ratio,
        raw_twist_ratio,
        in_soft_zone: swing_soft || twist_soft,
        was_clamped: swing_clamped || twist_clamped,
    })
}

/// Named anatomical joint profile (`§2.7`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnatomicalJointProfile {
    pub joint_key: String,
    pub species: AnatomySpecies,
    pub twist_axis: Vec3,
    pub limit: JointAngularLimit,
    /// Optional coupled joint ratio (e.g. `DIP ≈ 0.65 * PIP`, clavicle follow, avian wing Z-fold).
    pub coupled_ratio: Option<f32>,
}

/// Returns the complete rational anatomical joint constraint library for `species` (`§2.7`).
pub fn anatomical_joint_profiles(species: AnatomySpecies) -> Vec<AnatomicalJointProfile> {
    let mk = |key: &str,
              dof: JointDofKind,
              twist_min: f32,
              twist_max: f32,
              sx_neg: f32,
              sx_pos: f32,
              sy_neg: f32,
              sy_pos: f32,
              coupled: Option<f32>| AnatomicalJointProfile {
        joint_key: key.to_string(),
        species,
        twist_axis: Vec3::Y,
        limit: JointAngularLimit {
            dof,
            twist_min_deg: twist_min,
            twist_max_deg: twist_max,
            swing_pos_x_deg: sx_pos,
            swing_neg_x_deg: sx_neg,
            swing_pos_y_deg: sy_pos,
            swing_neg_y_deg: sy_neg,
            soft_zone_fraction: DEFAULT_SOFT_LIMIT_FRACTION,
        },
        coupled_ratio: coupled,
    };

    match species {
        AnatomySpecies::Humanoid => vec![
            mk(
                "neck",
                JointDofKind::BallAndSocket,
                -70.0,
                70.0,
                -45.0,
                45.0,
                -35.0,
                35.0,
                None,
            ),
            mk(
                "head",
                JointDofKind::BallAndSocket,
                -70.0,
                70.0,
                -60.0,
                60.0,
                -35.0,
                35.0,
                None,
            ),
            mk(
                "clavicle",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -10.0,
                30.0,
                -15.0,
                20.0,
                Some(0.35),
            ),
            mk(
                "shoulder",
                JointDofKind::BallAndSocket,
                -90.0,
                90.0,
                -175.0,
                50.0,
                -45.0,
                165.0,
                None,
            ),
            mk(
                "elbow",
                JointDofKind::Hinge,
                0.0,
                0.0,
                -145.0,
                0.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "forearm",
                JointDofKind::BallAndSocket,
                -85.0,
                85.0,
                -145.0,
                0.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "wrist",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -70.0,
                75.0,
                -20.0,
                35.0,
                None,
            ),
            mk(
                "finger_mcp",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -15.0,
                90.0,
                -15.0,
                15.0,
                None,
            ),
            mk(
                "finger_pip",
                JointDofKind::Hinge,
                0.0,
                0.0,
                0.0,
                105.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "finger_dip",
                JointDofKind::Hinge,
                0.0,
                0.0,
                0.0,
                75.0,
                0.0,
                0.0,
                Some(0.65),
            ),
            mk(
                "thumb_cmc",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -30.0,
                60.0,
                -25.0,
                45.0,
                None,
            ),
            mk(
                "spine",
                JointDofKind::BallAndSocket,
                -40.0,
                40.0,
                -25.0,
                60.0,
                -30.0,
                30.0,
                None,
            ),
            mk(
                "chest",
                JointDofKind::BallAndSocket,
                -20.0,
                20.0,
                -12.5,
                30.0,
                -15.0,
                15.0,
                None,
            ),
            mk(
                "hip",
                JointDofKind::BallAndSocket,
                -35.0,
                45.0,
                -20.0,
                125.0,
                -20.0,
                45.0,
                None,
            ),
            mk(
                "knee",
                JointDofKind::Hinge,
                0.0,
                0.0,
                0.0,
                140.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "ankle",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -20.0,
                45.0,
                -25.0,
                15.0,
                None,
            ),
            mk(
                "toe",
                JointDofKind::Hinge,
                0.0,
                0.0,
                -25.0,
                65.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "eye",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -30.0,
                25.0,
                -35.0,
                35.0,
                Some(0.40),
            ),
        ],
        AnatomySpecies::Quadruped => vec![
            mk(
                "spine",
                JointDofKind::BallAndSocket,
                -35.0,
                35.0,
                -35.0,
                65.0,
                -35.0,
                35.0,
                None,
            ),
            mk(
                "neck",
                JointDofKind::BallAndSocket,
                -55.0,
                55.0,
                -45.0,
                55.0,
                -40.0,
                40.0,
                None,
            ),
            mk(
                "scapula",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -25.0,
                40.0,
                -15.0,
                15.0,
                None,
            ),
            mk(
                "femur",
                JointDofKind::BallAndSocket,
                -25.0,
                25.0,
                -55.0,
                95.0,
                -25.0,
                35.0,
                None,
            ),
            mk(
                "tibia",
                JointDofKind::Hinge,
                0.0,
                0.0,
                0.0,
                135.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "hock",
                JointDofKind::Hinge,
                0.0,
                0.0,
                -125.0,
                10.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "paw",
                JointDofKind::Saddle,
                0.0,
                0.0,
                -45.0,
                75.0,
                -15.0,
                15.0,
                None,
            ),
            mk(
                "tail",
                JointDofKind::BallAndSocket,
                -20.0,
                20.0,
                -35.0,
                35.0,
                -35.0,
                35.0,
                None,
            ),
        ],
        AnatomySpecies::Avian => vec![
            mk(
                "neck",
                JointDofKind::BallAndSocket,
                -60.0,
                60.0,
                -55.0,
                55.0,
                -40.0,
                40.0,
                None,
            ),
            mk(
                "femur",
                JointDofKind::BallAndSocket,
                -15.0,
                15.0,
                -20.0,
                45.0,
                -15.0,
                20.0,
                None,
            ),
            mk(
                "tibiotarsus",
                JointDofKind::Hinge,
                0.0,
                0.0,
                0.0,
                120.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "tarsometatarsus",
                JointDofKind::Hinge,
                0.0,
                0.0,
                -110.0,
                15.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "claw",
                JointDofKind::Hinge,
                0.0,
                0.0,
                -30.0,
                85.0,
                0.0,
                0.0,
                None,
            ),
            mk(
                "wing_humerus",
                JointDofKind::BallAndSocket,
                -40.0,
                40.0,
                -30.0,
                110.0,
                -20.0,
                95.0,
                None,
            ),
            mk(
                "wing_ulna",
                JointDofKind::Hinge,
                0.0,
                0.0,
                0.0,
                140.0,
                0.0,
                0.0,
                Some(0.85),
            ),
            mk(
                "wing_manus",
                JointDofKind::Hinge,
                0.0,
                0.0,
                -130.0,
                0.0,
                0.0,
                0.0,
                Some(-0.85),
            ),
        ],
    }
}

/// Resolves a bone name (case-insensitive substring heuristic) to its anatomical profile.
pub fn match_anatomical_profile<'a>(
    bone_name: &str,
    profiles: &'a [AnatomicalJointProfile],
) -> Option<&'a AnatomicalJointProfile> {
    let lower = bone_name.trim().to_ascii_lowercase();
    // Specific aliases first so `forearm`/`lowerarm` don't match `arm`, and `forearm` reaches
    // its dedicated pronation/supination + flexion profile distinct from pure hinge `elbow` (`IM-25`).
    let key = if lower.contains("clavicle") || lower.contains("collar") {
        "clavicle"
    } else if lower.contains("elbow") {
        "elbow"
    } else if lower.contains("forearm") || lower.contains("lowerarm") || lower.contains("lower_arm")
    {
        "forearm"
    } else if lower.contains("shoulder")
        || lower.contains("upperarm")
        || lower.contains("upper_arm")
        || lower == "leftarm"
        || lower == "rightarm"
        || lower.ends_with("_arm")
    {
        "shoulder"
    } else if lower.contains("wrist") || lower.contains("hand") {
        "wrist"
    } else if lower.contains("thumb") {
        "thumb_cmc"
    } else if lower.contains("dip") {
        "finger_dip"
    } else if lower.contains("pip") {
        "finger_pip"
    } else if lower.contains("mcp") || lower.contains("finger") {
        "finger_mcp"
    } else if lower.contains("neck") {
        "neck"
    } else if lower.contains("head") {
        "head"
    } else if lower.contains("eye") {
        "eye"
    } else if lower.contains("chest") || lower.contains("upper_spine") {
        "chest"
    } else if lower.contains("spine") || lower.contains("torso") {
        "spine"
    } else if lower.contains("knee")
        || lower.contains("shin")
        || lower.contains("calf")
        || lower.contains("lowerleg")
        || lower.contains("lower_leg")
    {
        "knee"
    } else if lower.contains("hock") || lower.contains("metatars") {
        "hock"
    } else if lower.contains("tibiotars") {
        "tibiotarsus"
    } else if lower.contains("tarsometatars") {
        "tarsometatarsus"
    } else if lower.contains("tibia") {
        "tibia"
    } else if lower.contains("femur") {
        "femur"
    } else if lower.contains("thigh")
        || lower.contains("upperleg")
        || lower.contains("upper_leg")
        || lower.contains("hip")
        || lower == "leftleg"
        || lower == "rightleg"
    {
        "hip"
    } else if lower.contains("ankle") || lower.contains("foot") {
        "ankle"
    } else if lower.contains("paw") {
        "paw"
    } else if lower.contains("claw") {
        "claw"
    } else if lower.contains("toe") {
        "toe"
    } else if lower.contains("tail") {
        "tail"
    } else if lower.contains("scapula") {
        "scapula"
    } else if lower.contains("wing") && lower.contains("ulna") {
        "wing_ulna"
    } else if lower.contains("wing") && lower.contains("manus") {
        "wing_manus"
    } else if lower.contains("wing") {
        "wing_humerus"
    } else {
        lower.as_str()
    };

    profiles
        .iter()
        .find(|p| p.joint_key == key)
        .or_else(|| profiles.iter().find(|p| lower.contains(&p.joint_key)))
}

/// Computes clavicular elevation coupling when the humanoid arm rises above `90°` (`§2.7`).
pub fn compute_clavicle_elevation_deg(arm_elevation_deg: f32) -> f32 {
    if !arm_elevation_deg.is_finite() {
        return 0.0;
    }
    if arm_elevation_deg <= 90.0 {
        0.0
    } else {
        ((arm_elevation_deg - 90.0) * (30.0 / 75.0)).clamp(0.0, 30.0)
    }
}

/// Computes coupled finger DIP flexion angle (`theta_DIP ≈ 0.65 * theta_PIP`, clamped `0..=75°`).
pub fn compute_coupled_finger_dip_deg(pip_deg: f32) -> f32 {
    if !pip_deg.is_finite() {
        return 0.0;
    }
    (pip_deg.clamp(0.0, 105.0) * 0.65).clamp(0.0, 75.0)
}

/// Coupled eye gaze output obeying Listing's Law (`roll = 0°`) + vergence + eyelid follow (`§2.7`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EyeVergenceResult {
    pub left_yaw_deg: f32,
    pub left_pitch_deg: f32,
    pub right_yaw_deg: f32,
    pub right_pitch_deg: f32,
    pub roll_deg: f32,
    pub upper_eyelid_pitch_deg: f32,
    pub lower_eyelid_pitch_deg: f32,
}

/// Solves coupled binocular eye gaze toward `target_world` from head-local eye centers,
/// enforcing `±35°` yaw, `-30°..+25°` pitch, `0°` roll (Listing's Law), and `40%` eyelid follow.
pub fn compute_eye_vergence_and_eyelid(
    left_eye_pos: Vec3,
    right_eye_pos: Vec3,
    head_forward: Vec3,
    head_up: Vec3,
    target_world: Vec3,
    eyelid_follow_ratio: f32,
) -> Result<EyeVergenceResult, CoreError> {
    let le = ensure_finite_vec3(left_eye_pos)?;
    let re = ensure_finite_vec3(right_eye_pos)?;
    let fwd = ensure_finite_vec3(head_forward)?.normalize_or_zero();
    let up = ensure_finite_vec3(head_up)?.normalize_or_zero();
    let target = ensure_finite_vec3(target_world)?;
    let fwd = if fwd.length_squared() < 1e-6 {
        Vec3::Z
    } else {
        fwd
    };
    let up_ref = if up.length_squared() < 1e-6 {
        Vec3::Y
    } else {
        up
    };
    let mut right = fwd.cross(up_ref).normalize_or_zero();
    if right.length_squared() < 1e-6 {
        let alt = if fwd.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
        right = fwd.cross(alt).normalize_or_zero();
    }
    let true_up = right.cross(fwd).normalize_or_zero();

    let aim_angles = |eye_pos: Vec3| -> (f32, f32) {
        let dir = (target - eye_pos).normalize_or_zero();
        if dir.length_squared() < 1e-8 {
            return (0.0, 0.0);
        }
        let f = dir.dot(fwd);
        let r = dir.dot(right);
        let u = dir.dot(true_up);
        let yaw = r.atan2(f.max(1e-4)).to_degrees().clamp(-35.0, 35.0);
        let pitch = u
            .atan2((f * f + r * r).sqrt().max(1e-4))
            .to_degrees()
            .clamp(-30.0, 25.0);
        (yaw, pitch)
    };

    let (left_yaw_deg, left_pitch_deg) = aim_angles(le);
    let (right_yaw_deg, right_pitch_deg) = aim_angles(re);
    let avg_pitch = 0.5 * (left_pitch_deg + right_pitch_deg);
    let follow = ensure_finite_f32(eyelid_follow_ratio)?.clamp(0.30, 0.50);

    Ok(EyeVergenceResult {
        left_yaw_deg,
        left_pitch_deg,
        right_yaw_deg,
        right_pitch_deg,
        roll_deg: 0.0,
        upper_eyelid_pitch_deg: avg_pitch * follow,
        lower_eyelid_pitch_deg: avg_pitch * (follow * 0.5),
    })
}

/// Computes coupled avian wing Z-fold joint angles `(humerus_fold_deg, ulna_fold_deg, manus_fold_deg)`
/// from fold factor `t in [0, 1]` (`0` = outstretched, `1` = folded against body, `§2.7`).
pub fn compute_avian_wing_zfold(fold_t: f32) -> (f32, f32, f32) {
    let t = if fold_t.is_finite() {
        fold_t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (t * 75.0, t * 135.0, -t * 125.0)
}

/// Computes avian world-space head stabilization offset during a walking cycle (`phase in [0, 1)`):
/// holds head steady in world space during stance hold (`0.0..0.65`) and thrusts forward during swing (`0.65..1.0`).
pub fn compute_avian_head_stabilization(phase: f32, stride_length_m: f32) -> f32 {
    let p = if phase.is_finite() {
        phase.rem_euclid(1.0)
    } else {
        0.0
    };
    let amp = (stride_length_m.max(0.05) * 0.14).clamp(0.01, 0.15);
    if p < 0.65 {
        // Hold phase: body advances beneath head -> head lags linearly backward relative to torso.
        let u = p / 0.65;
        amp * (0.5 - u)
    } else {
        // Thrust phase: head snaps forward rapidly along smoothstep.
        let u = (p - 0.65) / 0.35;
        let s = u * u * (3.0 - 2.0 * u);
        amp * (-0.5 + s)
    }
}

/// Weighted mass sample for Center-of-Mass physical balance calculation (`§2.7`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MassPoint {
    pub position: Vec3,
    pub mass: f32,
}

/// Result of Center of Mass vs Foot Support Polygon balance check (`§2.7`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BalanceReport {
    pub center_of_mass: Vec3,
    pub com_xz: Vec2,
    pub total_mass: f32,
    pub support_polygon_xz: Vec<Vec2>,
    pub is_balanced: bool,
    /// Positive inside support polygon (distance to nearest edge), negative outside.
    pub signed_margin_m: f32,
}

/// Evaluates `C = (sum m_i * p_i) / (sum m_i)` and checks whether its XZ projection lies
/// inside the convex foot support polygon (`§2.7`).
pub fn evaluate_center_of_mass_balance(
    masses: &[MassPoint],
    foot_contacts_xz: &[Vec2],
) -> Result<BalanceReport, CoreError> {
    if masses.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut weighted_sum = Vec3::ZERO;
    let mut total_mass = 0.0f32;
    for mp in masses {
        let pos = ensure_finite_vec3(mp.position)?;
        let m = ensure_finite_f32(mp.mass)?;
        if m <= 0.0 {
            continue;
        }
        weighted_sum += pos * m;
        total_mass += m;
    }
    if total_mass <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    let com = weighted_sum / total_mass;
    let com_xz = Vec2::new(com.x, com.z);
    for &contact in foot_contacts_xz {
        ensure_finite_vec2(contact)?;
    }

    let hull = if foot_contacts_xz.len() >= 3 {
        convex_hull_2d(foot_contacts_xz)
    } else if foot_contacts_xz.len() == 2 {
        // Expand narrow 2-foot line into a physical foot-width corridor (`±0.06m`) so bipedal stance is well-formed.
        let a = foot_contacts_xz[0];
        let b = foot_contacts_xz[1];
        let dir = (b - a).normalize_or_zero();
        let perp = if dir.length_squared() > 1e-6 {
            Vec2::new(-dir.y, dir.x) * 0.06
        } else {
            Vec2::new(0.06, 0.0)
        };
        convex_hull_2d(&[a + perp, a - perp, b + perp, b - perp])
    } else if foot_contacts_xz.len() == 1 {
        let c = foot_contacts_xz[0];
        let r = 0.06;
        vec![
            c + Vec2::new(-r, -r),
            c + Vec2::new(r, -r),
            c + Vec2::new(r, r),
            c + Vec2::new(-r, r),
        ]
    } else {
        Vec::new()
    };

    let (is_balanced, signed_margin_m) = if hull.len() >= 3 {
        let inside = point_in_polygon_2d(com_xz, &hull);
        let mut edge_dist = f32::INFINITY;
        for i in 0..hull.len() {
            let a = hull[i];
            let b = hull[(i + 1) % hull.len()];
            edge_dist = edge_dist.min(distance_to_segment_2d(com_xz, a, b));
        }
        let edge_dist = if edge_dist.is_finite() {
            edge_dist
        } else {
            0.0
        };
        (inside, if inside { edge_dist } else { -edge_dist })
    } else {
        (false, -1.0)
    };

    Ok(BalanceReport {
        center_of_mass: com,
        com_xz,
        total_mass,
        support_polygon_xz: hull,
        is_balanced,
        signed_margin_m,
    })
}

fn is_right_side_bone_name(name: &str) -> bool {
    name.starts_with("Right")
        || name.contains("_Right")
        || name.starts_with("right_")
        || name.ends_with("_R")
        || name.ends_with(".R")
}

/// Applies rational anatomical limits for `species` onto all matching bones of `rig` and
/// optionally clamps current pose rotations through `apply_soft_joint_limit`.
/// Returns `(matched_bones, clamped_bones)`.
pub fn apply_anatomical_limits_to_rig(
    rig: &mut CharacterRig,
    species: AnatomySpecies,
    clamp_current_pose: bool,
) -> Result<(usize, usize), CoreError> {
    let profiles = anatomical_joint_profiles(species);
    let mut matched = 0usize;
    let mut clamped = 0usize;

    for bone in &mut rig.bones {
        if let Some(profile) = match_anatomical_profile(&bone.name, &profiles) {
            let mut limit = profile.limit;
            if is_right_side_bone_name(&bone.name) {
                let (sy_neg, sy_pos) = (limit.swing_neg_y_deg, limit.swing_pos_y_deg);
                limit.swing_neg_y_deg = -sy_pos;
                limit.swing_pos_y_deg = -sy_neg;
                let (t_min, t_max) = (limit.twist_min_deg, limit.twist_max_deg);
                limit.twist_min_deg = -t_max;
                limit.twist_max_deg = -t_min;
            }
            bone.rotation_limits_deg = Some(limit.to_bone_euler_bounds_deg());
            matched += 1;
            if clamp_current_pose {
                let res =
                    apply_soft_joint_limit(bone.pose_local.rotation, profile.twist_axis, &limit)?;
                if res.was_clamped || res.in_soft_zone {
                    bone.pose_local.rotation = res.clamped_quat;
                    clamped += 1;
                }
            }
        }
    }

    Ok((matched, clamped))
}
