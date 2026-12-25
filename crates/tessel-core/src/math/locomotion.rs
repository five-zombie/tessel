//! Phase M5 (`§2.8`, `§2.9`) — Rational Locomotion & Gait Physics (`Walk` / `Jog` / `Sprint` /
//! `Trot` / `Gallop` across Humanoid, Quadruped, and Avian) + Dynamic Actions (`Arm Swing`,
//! `Weapon Kinetic Chain`, `Jump Ballistics`, `Lateral Side-Hop`, `Power Slide`, `Landing Roll`,
//! `Parkour Step-Up / Vault / Mantle`) and procedural `AnimationClip` baking for `CharacterRig`.

use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::{AnimationClip, BoneChannel, CharacterRig, Keyframe};
use crate::error::CoreError;
use crate::scene::DEFAULT_GRAVITY_MPS2;

use super::anatomy::{
    anatomical_joint_profiles, apply_soft_joint_limit, compute_avian_head_stabilization,
    match_anatomical_profile, AnatomySpecies,
};
use super::curves_lookdev::{step_damped_spring_1d, DampedSpringParams, DampedSpringState1D};
use super::nano::ensure_finite_f32;

/// Universal Froude-number locomotion gait classification (`§2.8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GaitMode {
    #[default]
    Idle,
    /// `Fr < 0.5` — double support (`duty_factor > 0.5`), zero flight phase.
    Walk,
    /// `0.5 <= Fr < 2.0` — brief flight phase (`duty_factor ~0.38..0.48`).
    JogTrot,
    /// `Fr >= 2.0` — dominant flight phase (`duty_factor ~0.20..0.32`).
    SprintGallop,
}

impl GaitMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::JogTrot => "jog_trot",
            Self::SprintGallop => "sprint_gallop",
        }
    }
}

/// Computes the dimensionless Froude Number `Fr = v^2 / (g * L_leg)` (`§2.8`).
pub fn compute_froude_number(speed_mps: f32, leg_length_m: f32, gravity: f32) -> f32 {
    if !speed_mps.is_finite() || !leg_length_m.is_finite() || !gravity.is_finite() {
        return 0.0;
    }
    let denom = (gravity.max(0.1) * leg_length_m.max(0.05)).max(1e-4);
    (speed_mps * speed_mps) / denom
}

/// Classifies locomotion gait from Froude Number:
/// `Fr < 0.5` -> `Walk`, `0.5 <= Fr < 2.0` -> `JogTrot`, `Fr >= 2.0` -> `SprintGallop`.
pub fn classify_gait_by_froude(speed_mps: f32, leg_length_m: f32, gravity: f32) -> GaitMode {
    if !speed_mps.is_finite() || speed_mps.abs() < 0.05 {
        return GaitMode::Idle;
    }
    let fr = compute_froude_number(speed_mps.abs(), leg_length_m, gravity);
    if fr < 0.5 {
        GaitMode::Walk
    } else if fr < 2.0 {
        GaitMode::JogTrot
    } else {
        GaitMode::SprintGallop
    }
}

/// Computes rational stride length `L_stride` scaled by `leg_length_m` and gait mode (`§2.8`).
/// Returns `0.0` for `GaitMode::Idle` (`#24`).
pub fn rational_stride_length_m(species: AnatomySpecies, mode: GaitMode, leg_length_m: f32) -> f32 {
    if mode == GaitMode::Idle {
        return 0.0;
    }
    let leg = if leg_length_m.is_finite() {
        leg_length_m.clamp(0.12, 3.0)
    } else {
        0.9
    };
    let factor = match (species, mode) {
        (_, GaitMode::Idle) => 0.0,
        (AnatomySpecies::Humanoid, GaitMode::Walk) => 1.55, // ~1.4 m at L=0.9m
        (AnatomySpecies::Humanoid, GaitMode::JogTrot) => 2.35, // ~2.1 m at L=0.9m
        (AnatomySpecies::Humanoid, GaitMode::SprintGallop) => 4.0, // ~3.6 m at L=0.9m
        (AnatomySpecies::Quadruped, GaitMode::Walk) => 1.8,
        (AnatomySpecies::Quadruped, GaitMode::JogTrot) => 2.8,
        (AnatomySpecies::Quadruped, GaitMode::SprintGallop) => 5.2,
        (AnatomySpecies::Avian, GaitMode::Walk) => 1.65,
        (AnatomySpecies::Avian, GaitMode::JogTrot) => 2.4,
        (AnatomySpecies::Avian, GaitMode::SprintGallop) => 3.5,
    };
    (leg * factor).max(0.25)
}

/// Computes rational duty factor `beta` (fraction of cycle a foot stays on the ground, `§2.8`).
pub fn rational_duty_factor(species: AnatomySpecies, mode: GaitMode) -> f32 {
    match (species, mode) {
        (_, GaitMode::Idle) => 1.0,
        (AnatomySpecies::Humanoid, GaitMode::Walk) => 0.62,
        (AnatomySpecies::Humanoid, GaitMode::JogTrot) => 0.42,
        (AnatomySpecies::Humanoid, GaitMode::SprintGallop) => 0.26,
        (AnatomySpecies::Quadruped, GaitMode::Walk) => 0.70,
        (AnatomySpecies::Quadruped, GaitMode::JogTrot) => 0.45,
        (AnatomySpecies::Quadruped, GaitMode::SprintGallop) => 0.26,
        (AnatomySpecies::Avian, GaitMode::Walk) => 0.65,
        (AnatomySpecies::Avian, GaitMode::JogTrot) => 0.42,
        (AnatomySpecies::Avian, GaitMode::SprintGallop) => 0.34,
    }
}

/// Advances distance-driven normalized gait phase `phi in [0, 1)`:
/// `delta_phi = (v * dt) / L_stride` (prevents foot sliding at all speeds, `§2.8`).
pub fn advance_distance_driven_phase(
    phase: f32,
    speed_mps: f32,
    dt: f32,
    stride_length_m: f32,
) -> f32 {
    if !phase.is_finite() || !speed_mps.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return if phase.is_finite() {
            phase.rem_euclid(1.0)
        } else {
            0.0
        };
    }
    let stride = stride_length_m.max(0.1);
    (phase + (speed_mps * dt) / stride).rem_euclid(1.0)
}

/// Evaluates swing-foot parabolic/sinusoidal ground clearance arc `H_step * sin(pi * u)`.
pub fn eval_swing_foot_arc_height(u_swing: f32, step_height_m: f32) -> f32 {
    if !u_swing.is_finite() || !step_height_m.is_finite() {
        return 0.0;
    }
    let u = u_swing.clamp(0.0, 1.0);
    step_height_m.max(0.0) * (PI * u).sin()
}

/// Computes centripetal banking lean angle `theta_bank = atan(v^2 / (g * R_turn))` clamped
/// to species-rational limits (`±25°` humanoid, `±35°` quadruped, `±30°` avian, `§2.8`).
pub fn compute_banking_lean_rad(
    speed_mps: f32,
    turn_radius_m: f32,
    gravity: f32,
    species: AnatomySpecies,
) -> f32 {
    if !speed_mps.is_finite()
        || !turn_radius_m.is_finite()
        || !gravity.is_finite()
        || turn_radius_m.abs() < 0.05
        || speed_mps.abs() < 1e-3
    {
        return 0.0;
    }
    let max_deg = match species {
        AnatomySpecies::Humanoid => 25.0f32,
        AnatomySpecies::Quadruped => 35.0,
        AnatomySpecies::Avian => 30.0,
    };
    let raw = ((speed_mps * speed_mps) / (gravity.max(0.1) * turn_radius_m)).atan();
    raw.clamp(-max_deg.to_radians(), max_deg.to_radians())
}

/// Locomotion counter-momentum arm swing angle `theta_shoulder = A_arm(v) * sin(2*pi*phi + lag)` (`§2.9`).
pub fn eval_locomotion_arm_swing_rad(
    phase: f32,
    speed_mps: f32,
    leg_length_m: f32,
    lag_deg: f32,
) -> f32 {
    if !phase.is_finite() || !lag_deg.is_finite() {
        return 0.0;
    }
    let mode = classify_gait_by_froude(speed_mps, leg_length_m, DEFAULT_GRAVITY_MPS2);
    let amp_deg: f32 = match mode {
        GaitMode::Idle => 0.0,
        GaitMode::Walk => 25.0,
        GaitMode::JogTrot => 40.0,
        GaitMode::SprintGallop => 65.0,
    };
    // 180° out of phase with same-side leg + 10°..15° inertial lag.
    let theta = TAU * phase.rem_euclid(1.0) + PI + lag_deg.clamp(0.0, 25.0).to_radians();
    amp_deg.to_radians() * theta.sin()
}

/// Per-limb instantaneous stance/swing telemetry returned by [`evaluate_gait_frame`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimbPhaseSample {
    pub limb_name: String,
    pub phase_offset: f32,
    pub local_phase: f32,
    pub in_stance: bool,
    pub swing_progress: f32,
    pub foot_lift_m: f32,
    pub hip_pitch_deg: f32,
    pub knee_flex_deg: f32,
}

/// Complete instantaneous rational gait frame (`§2.8`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GaitPoseFrame {
    pub species: AnatomySpecies,
    pub mode: GaitMode,
    pub froude_number: f32,
    pub stride_length_m: f32,
    pub duty_factor: f32,
    pub pelvis_bob_m: f32,
    pub forward_lean_deg: f32,
    pub banking_lean_deg: f32,
    pub shoulder_counter_yaw_deg: f32,
    pub left_arm_swing_deg: f32,
    pub right_arm_swing_deg: f32,
    pub spine_flex_deg: f32,
    pub avian_head_offset_m: f32,
    pub limbs: Vec<LimbPhaseSample>,
}

/// Evaluates an instantaneous physically rational gait pose frame for Humanoid, Quadruped, or Avian.
pub fn evaluate_gait_frame(
    species: AnatomySpecies,
    speed_mps: f32,
    leg_length_m: f32,
    phase: f32,
    turn_radius_m: Option<f32>,
    gravity: f32,
) -> GaitPoseFrame {
    let g = if gravity.is_finite() {
        gravity.max(0.1)
    } else {
        DEFAULT_GRAVITY_MPS2
    };
    let leg = if leg_length_m.is_finite() {
        leg_length_m.clamp(0.12, 3.0)
    } else {
        0.9
    };
    let v = if speed_mps.is_finite() {
        speed_mps.abs()
    } else {
        0.0
    };
    let p = if phase.is_finite() {
        phase.rem_euclid(1.0)
    } else {
        0.0
    };

    let fr = compute_froude_number(v, leg, g);
    let mode = classify_gait_by_froude(v, leg, g);
    let stride = rational_stride_length_m(species, mode, leg);
    let beta = rational_duty_factor(species, mode);

    let banking_lean_deg = turn_radius_m
        .map(|r| compute_banking_lean_rad(v, r, g, species).to_degrees())
        .unwrap_or(0.0);

    let (forward_lean_deg, step_h, hip_amp, knee_amp, bob_sign) = match (species, mode) {
        (_, GaitMode::Idle) => (0.0, 0.0, 0.0, 0.0, 0.0),
        (AnatomySpecies::Humanoid, GaitMode::Walk) => (3.5, leg * 0.10, 24.0, 48.0, 1.0), // inverted pendulum: hip highest at mid-stance
        (AnatomySpecies::Humanoid, GaitMode::JogTrot) => (10.0, leg * 0.18, 42.0, 72.0, -1.0), // spring-mass: hip lowest at mid-stance
        (AnatomySpecies::Humanoid, GaitMode::SprintGallop) => (20.0, leg * 0.28, 68.0, 95.0, -1.0),
        (AnatomySpecies::Quadruped, GaitMode::Walk) => (2.0, leg * 0.12, 28.0, 45.0, 0.5),
        (AnatomySpecies::Quadruped, GaitMode::JogTrot) => (5.0, leg * 0.20, 45.0, 68.0, -0.8),
        (AnatomySpecies::Quadruped, GaitMode::SprintGallop) => (10.0, leg * 0.30, 65.0, 92.0, -1.0),
        (AnatomySpecies::Avian, GaitMode::Walk) => (12.0, leg * 0.16, 26.0, 50.0, 0.6),
        (AnatomySpecies::Avian, GaitMode::JogTrot) => (24.0, leg * 0.22, 42.0, 68.0, -0.7),
        (AnatomySpecies::Avian, GaitMode::SprintGallop) => (34.0, leg * 0.26, 56.0, 82.0, -0.9),
    };

    let limb_offsets: Vec<(&str, f32)> = match (species, mode) {
        (AnatomySpecies::Quadruped, GaitMode::Walk) => {
            vec![("BL", 0.00), ("FL", 0.25), ("BR", 0.50), ("FR", 0.75)]
        }
        (AnatomySpecies::Quadruped, GaitMode::JogTrot) => {
            vec![("FL", 0.00), ("BR", 0.00), ("FR", 0.50), ("BL", 0.50)]
        }
        (AnatomySpecies::Quadruped, GaitMode::SprintGallop) => {
            vec![("BL", 0.00), ("BR", 0.12), ("FL", 0.45), ("FR", 0.57)]
        }
        (AnatomySpecies::Quadruped, GaitMode::Idle) => {
            vec![("BL", 0.0), ("FL", 0.0), ("BR", 0.0), ("FR", 0.0)]
        }
        _ => vec![("L", 0.00), ("R", 0.50)],
    };

    let mut limbs = Vec::with_capacity(limb_offsets.len());
    for (name, offset) in limb_offsets {
        let lp = (p + offset).rem_euclid(1.0);
        let in_stance = mode == GaitMode::Idle || lp < beta;
        let swing_progress = if in_stance || beta >= 0.999 {
            0.0
        } else {
            ((lp - beta) / (1.0 - beta)).clamp(0.0, 1.0)
        };
        let foot_lift_m = if in_stance {
            0.0
        } else {
            eval_swing_foot_arc_height(swing_progress, step_h)
        };
        // Anatomically asymmetric hip flexion (+forward) vs extension (-backward <= 20° humanoid)
        // prevents sprint/jog backswing from flat-clipping against anatomical hip limits (`IM-26`).
        let hip_ext_amp: f32 = match species {
            AnatomySpecies::Humanoid => (hip_amp * 0.35_f32).min(19.0),
            AnatomySpecies::Quadruped => (hip_amp * 0.75_f32).min(50.0),
            AnatomySpecies::Avian => (hip_amp * 0.40_f32).min(18.0),
        };
        let (hip_pitch_deg, knee_flex_deg) = if mode == GaitMode::Idle {
            (0.0, 0.0)
        } else if in_stance {
            let u = (lp / beta.max(1e-4)).clamp(0.0, 1.0);
            // Stance sweeps leg from front (+hip_amp) to rear (-hip_ext_amp).
            let hip = hip_amp + (-hip_ext_amp - hip_amp) * u;
            let knee = (PI * u).sin() * (knee_amp * 0.22);
            (hip, knee)
        } else {
            let hip = -hip_ext_amp + (hip_amp + hip_ext_amp) * swing_progress;
            let knee = (PI * swing_progress).sin() * knee_amp;
            (hip, knee)
        };
        limbs.push(LimbPhaseSample {
            limb_name: name.to_string(),
            phase_offset: offset,
            local_phase: lp,
            in_stance,
            swing_progress,
            foot_lift_m,
            hip_pitch_deg,
            knee_flex_deg,
        });
    }

    let bob_amp = match mode {
        GaitMode::Idle => 0.0,
        GaitMode::Walk => 0.035 * (leg / 0.9),
        GaitMode::JogTrot => 0.055 * (leg / 0.9),
        GaitMode::SprintGallop => 0.065 * (leg / 0.9),
    };
    let pelvis_bob_m = bob_sign * bob_amp * (TAU * 2.0 * p).sin();
    let shoulder_counter_yaw_deg = if species == AnatomySpecies::Humanoid && mode != GaitMode::Idle
    {
        8.0 * (TAU * p).sin()
    } else {
        0.0
    };
    let left_arm_swing_deg = if species == AnatomySpecies::Humanoid {
        eval_locomotion_arm_swing_rad(p, v, leg, 12.0).to_degrees()
    } else {
        0.0
    };
    let right_arm_swing_deg = if species == AnatomySpecies::Humanoid {
        eval_locomotion_arm_swing_rad((p + 0.5).rem_euclid(1.0), v, leg, 12.0).to_degrees()
    } else {
        0.0
    };
    let spine_flex_deg = if species == AnatomySpecies::Quadruped && mode == GaitMode::SprintGallop {
        // Quadruped gallop spine flex/extend (`-30°..+55°`).
        12.5 + 42.5 * (TAU * p).sin()
    } else {
        0.0
    };
    let avian_head_offset_m = if species == AnatomySpecies::Avian && mode == GaitMode::Walk {
        compute_avian_head_stabilization(p, stride)
    } else {
        0.0
    };

    GaitPoseFrame {
        species,
        mode,
        froude_number: fr,
        stride_length_m: stride,
        duty_factor: beta,
        pelvis_bob_m,
        forward_lean_deg,
        banking_lean_deg,
        shoulder_counter_yaw_deg,
        left_arm_swing_deg,
        right_arm_swing_deg,
        spine_flex_deg,
        avian_head_offset_m,
        limbs,
    }
}

/// Phase of a 3-stage kinetic weapon/arm strike (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrikePhase {
    Anticipation,
    Strike,
    FollowThrough,
}

/// Parameters for sequential proximal-to-distal kinetic strike chain (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KineticChainParams {
    pub duration_secs: f32,
    /// Inter-segment delay in seconds (`0.04..=0.07s`, default `0.055s`).
    pub segment_delay_secs: f32,
    /// Peak angular speed at weapon swing (rad/s).
    pub peak_omega_rad_s: f32,
    /// Effective arm + weapon lever length `L` in meters (`v_tip = omega * L`).
    pub lever_length_m: f32,
}

impl Default for KineticChainParams {
    fn default() -> Self {
        Self {
            duration_secs: 0.75,
            segment_delay_secs: 0.055,
            peak_omega_rad_s: 14.0,
            lever_length_m: 1.15,
        }
    }
}

/// Instantaneous kinetic chain sample (`hip -> torso -> shoulder -> elbow -> wrist`, `§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KineticChainSample {
    pub phase: StrikePhase,
    pub hip_yaw_deg: f32,
    pub torso_yaw_deg: f32,
    pub shoulder_swing_deg: f32,
    pub elbow_flex_deg: f32,
    pub wrist_snap_deg: f32,
    pub tip_speed_mps: f32,
}

/// Evaluates the 3-phase kinetic strike chain (`Anticipation 0..0.30`, `Strike 0.30..0.55`,
/// `FollowThrough 0.55..1.0` with damped spring overshoot).
pub fn evaluate_kinetic_strike_chain(
    t_norm: f32,
    params: &KineticChainParams,
) -> KineticChainSample {
    let t = if t_norm.is_finite() {
        t_norm.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dur = if params.duration_secs.is_finite() {
        params.duration_secs.clamp(0.2, 5.0)
    } else {
        0.65
    };
    let seg_delay = if params.segment_delay_secs.is_finite() {
        params.segment_delay_secs.clamp(0.02, 0.12)
    } else {
        0.06
    };
    let delay_norm = (seg_delay / dur).min(0.15);

    let stage_curve = |u: f32| -> (f32, f32) {
        let u = u.clamp(0.0, 1.0);
        if u < 0.30 {
            let a = u / 0.30;
            let s = a * a * (3.0 - 2.0 * a);
            (-0.45 * s, 0.15)
        } else if u < 0.55 {
            let a = (u - 0.30) / 0.25;
            let s = a * a * (3.0 - 2.0 * a);
            (-0.45 + 1.45 * s, (PI * a).sin())
        } else {
            let dt = (u - 0.55) * dur;
            let st = step_damped_spring_1d(
                DampedSpringState1D {
                    value: 1.0,
                    velocity: 1.8,
                },
                0.78,
                dt,
                &DampedSpringParams {
                    angular_freq_omega: 14.0,
                    damping_ratio_zeta: 0.45,
                },
            );
            (st.value, 0.2 * (-dt * 4.0).exp())
        }
    };

    // Center the proximal-to-distal cascade (hip -> torso -> shoulder -> elbow -> wrist)
    // around the Strike window (`0.30..0.55`) so distal tip speed peaks cleanly mid-strike.
    let (hip_c, _) = stage_curve((t + delay_norm * 1.5).min(1.0));
    let (torso_c, _) = stage_curve((t + delay_norm * 0.75).min(1.0));
    let (shoulder_c, vel_s) = stage_curve(t);
    let (elbow_c, vel_e) = stage_curve((t - delay_norm * 0.5).max(0.0));
    let (wrist_c, vel_w) = stage_curve((t - delay_norm).max(0.0));

    let phase = if t < 0.30 {
        StrikePhase::Anticipation
    } else if t < 0.55 {
        StrikePhase::Strike
    } else {
        StrikePhase::FollowThrough
    };

    let peak_omega = if params.peak_omega_rad_s.is_finite() {
        params.peak_omega_rad_s.max(0.0)
    } else {
        0.0
    };
    let lever_len = if params.lever_length_m.is_finite() {
        params.lever_length_m.max(0.1)
    } else {
        0.65
    };
    let omega = peak_omega * (0.4 * vel_s + 0.35 * vel_e + 0.25 * vel_w);
    let tip_speed_mps = omega * lever_len;

    KineticChainSample {
        phase,
        hip_yaw_deg: hip_c * 32.0,
        torso_yaw_deg: torso_c * 45.0,
        shoulder_swing_deg: shoulder_c * 115.0,
        elbow_flex_deg: (55.0 - elbow_c * 40.0).clamp(5.0, 140.0),
        wrist_snap_deg: wrist_c * 50.0,
        tip_speed_mps,
    }
}

/// Parameters for ballistic jump solver (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct JumpBallisticsParams {
    pub apex_height_m: f32,
    pub horizontal_speed_mps: f32,
    pub start_y: f32,
    pub landing_y: f32,
    pub gravity: f32,
}

impl Default for JumpBallisticsParams {
    fn default() -> Self {
        Self {
            apex_height_m: 0.55,
            horizontal_speed_mps: 3.5,
            start_y: 0.0,
            landing_y: 0.0,
            gravity: DEFAULT_GRAVITY_MPS2,
        }
    }
}

/// 4-phase physical jump pose state (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JumpPhase {
    AnticipationCrouch,
    TakeOff,
    ApexDescent,
    LandingAbsorption,
}

/// Exact ballistic jump telemetry (`v_y0 = sqrt(2gH)`, `t_air = 2*sqrt(2H/g)`, contour landing `t_land`, `§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct JumpTrajectoryReport {
    pub takeoff_vy_mps: f32,
    pub flat_air_time_s: f32,
    pub landing_time_s: f32,
    pub horizontal_distance_m: f32,
    pub impact_vy_mps: f32,
    pub apex_y: f32,
    pub reachable_landing: bool,
}

/// Solves exact jump ballistics over flat or uneven landing elevation (`§2.9`).
pub fn solve_jump_ballistics(
    params: &JumpBallisticsParams,
) -> Result<JumpTrajectoryReport, CoreError> {
    let h = ensure_finite_f32(params.apex_height_m)?.max(0.01);
    let vx = ensure_finite_f32(params.horizontal_speed_mps)?;
    let y0 = ensure_finite_f32(params.start_y)?;
    let y_land = ensure_finite_f32(params.landing_y)?;
    let g = ensure_finite_f32(params.gravity)?.max(0.1);

    let v_y0 = (2.0 * g * h).sqrt();
    let t_air = 2.0 * (2.0 * h / g).sqrt();
    let dy = y_land - y0;
    let disc = v_y0 * v_y0 - 2.0 * g * dy;
    let (t_land, reachable) = if disc >= 0.0 {
        ((v_y0 + disc.sqrt()) / g, true)
    } else {
        (v_y0 / g, false)
    };
    let impact_vy = v_y0 - g * t_land;

    Ok(JumpTrajectoryReport {
        takeoff_vy_mps: v_y0,
        flat_air_time_s: t_air,
        landing_time_s: t_land,
        horizontal_distance_m: vx * t_land,
        impact_vy_mps: impact_vy,
        apex_y: y0 + h,
        reachable_landing: reachable,
    })
}

/// Instantaneous 4-phase jump pose sample (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct JumpPoseSample {
    pub phase: JumpPhase,
    pub pelvis_offset_y_m: f32,
    pub knee_flex_deg: f32,
    pub torso_pitch_deg: f32,
}

/// Evaluates the 4-phase jump pose (`Anticipation Crouch` -> `Take-Off` -> `Apex/Descent` -> `Landing Absorption`)
/// using relative ballistic elevation `y_rel(tau) = v_y0 * tau - 0.5 * g * tau^2` so takeoff/landing
/// stay continuous and invariant to arbitrary world `start_y` elevations (`IM-27`).
pub fn sample_jump_pose(t_norm: f32, report: &JumpTrajectoryReport) -> JumpPoseSample {
    if !report.takeoff_vy_mps.is_finite()
        || !report.flat_air_time_s.is_finite()
        || !report.landing_time_s.is_finite()
        || !report.impact_vy_mps.is_finite()
    {
        return JumpPoseSample {
            phase: JumpPhase::AnticipationCrouch,
            pelvis_offset_y_m: 0.0,
            knee_flex_deg: 0.0,
            torso_pitch_deg: 0.0,
        };
    }
    let t = if t_norm.is_finite() {
        t_norm.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let g_eff = if report.flat_air_time_s > 1e-4 {
        (2.0 * report.takeoff_vy_mps / report.flat_air_time_s).max(0.1)
    } else {
        DEFAULT_GRAVITY_MPS2
    };
    let t_land = report.landing_time_s.max(0.0);
    let landing_delta_y = report.takeoff_vy_mps * t_land - 0.5 * g_eff * t_land * t_land;

    if t < 0.20 {
        let u = t / 0.20;
        let s = (PI * u * 0.5).sin();
        JumpPoseSample {
            phase: JumpPhase::AnticipationCrouch,
            pelvis_offset_y_m: -0.20 * s,
            knee_flex_deg: 70.0 * s,
            torso_pitch_deg: 18.0 * s,
        }
    } else if t < 0.35 {
        let u = (t - 0.20) / 0.15;
        // Rise smoothly from crouch (`-0.20m`) back to `0.0m` at liftoff (`t = 0.35`).
        JumpPoseSample {
            phase: JumpPhase::TakeOff,
            pelvis_offset_y_m: -0.20 * (1.0 - u),
            knee_flex_deg: 70.0 * (1.0 - u),
            torso_pitch_deg: 18.0 * (1.0 - u) - 6.0 * u,
        }
    } else if t < 0.80 {
        let u = (t - 0.35) / 0.45;
        let tau = u * t_land;
        let rel_y = report.takeoff_vy_mps * tau - 0.5 * g_eff * tau * tau;
        let arc = 4.0 * u * (1.0 - u);
        JumpPoseSample {
            phase: JumpPhase::ApexDescent,
            pelvis_offset_y_m: rel_y,
            knee_flex_deg: 55.0 * arc,
            torso_pitch_deg: 10.0 * (1.0 - arc) - 6.0 * (1.0 - u),
        }
    } else {
        let u = (t - 0.80) / 0.20;
        let impact_scale = (report.impact_vy_mps.abs() / 6.0).clamp(0.4, 1.4);
        let absorb = (PI * u).sin();
        JumpPoseSample {
            phase: JumpPhase::LandingAbsorption,
            pelvis_offset_y_m: landing_delta_y - 0.22 * impact_scale * absorb,
            knee_flex_deg: (75.0 * impact_scale * absorb).clamp(0.0, 130.0),
            torso_pitch_deg: 20.0 * impact_scale * absorb,
        }
    }
}

/// Parameters for Lateral Dodge / Side-Hop (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SideHopParams {
    /// `+1.0` right, `-1.0` left.
    pub direction_sign: f32,
    pub lateral_distance_m: f32,
    pub hop_height_m: f32,
}

impl Default for SideHopParams {
    fn default() -> Self {
        Self {
            direction_sign: 1.0,
            lateral_distance_m: 1.4,
            hop_height_m: 0.35,
        }
    }
}

/// Instantaneous lateral dodge / side-hop sample (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SideHopSample {
    pub position_offset: Vec3,
    pub push_hip_abduction_deg: f32,
    pub torso_counter_lean_deg: f32,
}

/// Evaluates a lateral side-hop (`H_lat ~0.25..0.45m`, `D_lat ~1.0..2.0m`, hip abduction `40..45°`,
/// counter-lean `15..25°`).
pub fn evaluate_side_hop(t_norm: f32, params: &SideHopParams) -> SideHopSample {
    let t = if t_norm.is_finite() {
        t_norm.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let sign = if params.direction_sign < 0.0 {
        -1.0
    } else {
        1.0
    };
    let dist = if params.lateral_distance_m.is_finite() {
        params.lateral_distance_m.clamp(0.3, 3.0)
    } else {
        1.4
    };
    let height = if params.hop_height_m.is_finite() {
        params.hop_height_m.clamp(0.05, 1.0)
    } else {
        0.35
    };

    let x = sign * dist * (t * t * (3.0 - 2.0 * t));
    let y = height * (PI * t).sin();
    let push_hip_abduction_deg = 42.5 * (PI * t).sin();
    // Counter-lean away on takeoff, brace lean on landing.
    let torso_counter_lean_deg = sign * 20.0 * (TAU * t).sin();

    SideHopSample {
        position_offset: Vec3::new(x, y, 0.0),
        push_hip_abduction_deg,
        torso_counter_lean_deg,
    }
}

/// Surface friction preset for Power Slide (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceFrictionPreset {
    /// `mu = 0.10` (`0.05..0.15`)
    Ice,
    /// `mu = 0.50` (`0.40..0.60`)
    Dirt,
    /// `mu = 0.80` (`0.70..0.90`)
    Concrete,
    Custom(f32),
}

impl SurfaceFrictionPreset {
    pub fn mu(self) -> f32 {
        match self {
            Self::Ice => 0.10,
            Self::Dirt => 0.50,
            Self::Concrete => 0.80,
            Self::Custom(v) => {
                if v.is_finite() {
                    v.clamp(0.01, 2.0)
                } else {
                    0.5
                }
            }
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "ice" => Some(Self::Ice),
            "dirt" | "grass" | "soil" => Some(Self::Dirt),
            "concrete" | "asphalt" | "stone" => Some(Self::Concrete),
            _ => None,
        }
    }
}

/// Parameters for Power Slide (`a_slide = g * (sin(theta) - mu * cos(theta))`, `§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PowerSlideParams {
    pub initial_speed_mps: f32,
    /// Downhill slope angle in degrees (`> 0` downhill, `0` flat, `< 0` uphill).
    pub slope_deg: f32,
    pub friction: SurfaceFrictionPreset,
    pub gravity: f32,
}

impl Default for PowerSlideParams {
    fn default() -> Self {
        Self {
            initial_speed_mps: 6.5,
            slope_deg: 0.0,
            friction: SurfaceFrictionPreset::Dirt,
            gravity: DEFAULT_GRAVITY_MPS2,
        }
    }
}

/// Instantaneous Power Slide telemetry & pose (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PowerSlideSample {
    pub distance_m: f32,
    pub speed_mps: f32,
    pub acceleration_mps2: f32,
    pub flat_stopping_distance_m: f32,
    pub is_accelerating_downhill: bool,
    pub pelvis_height_m: f32,
    pub torso_lean_back_deg: f32,
}

/// Evaluates Power Slide kinematics at elapsed `time_s` (`§2.9`).
pub fn evaluate_power_slide(
    time_s: f32,
    params: &PowerSlideParams,
) -> Result<PowerSlideSample, CoreError> {
    let t = ensure_finite_f32(time_s)?.max(0.0);
    let v0 = ensure_finite_f32(params.initial_speed_mps)?.max(0.0);
    let slope_rad = ensure_finite_f32(params.slope_deg)?
        .clamp(-60.0, 60.0)
        .to_radians();
    let g = ensure_finite_f32(params.gravity)?.max(0.1);
    if let SurfaceFrictionPreset::Custom(v) = params.friction {
        ensure_finite_f32(v)?;
    }
    let mu = params.friction.mu();

    let accel = g * (slope_rad.sin() - mu * slope_rad.cos());
    let flat_stop = (v0 * v0) / (2.0 * mu * g);
    let is_accel = slope_rad.tan() > mu;

    let (speed, dist) = if accel < -1e-5 {
        let t_stop = -v0 / accel;
        let tc = t.min(t_stop);
        let v = (v0 + accel * tc).max(0.0);
        let s = v0 * tc + 0.5 * accel * tc * tc;
        (v, s)
    } else {
        let v = v0 + accel * t;
        let s = v0 * t + 0.5 * accel * t * t;
        (v, s)
    };

    Ok(PowerSlideSample {
        distance_m: dist,
        speed_mps: speed,
        acceleration_mps2: accel,
        flat_stopping_distance_m: flat_stop,
        is_accelerating_downhill: is_accel,
        pelvis_height_m: 0.30,
        torso_lean_back_deg: -38.0,
    })
}

/// Landing roll decision & angular velocity report (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LandingRollReport {
    pub requires_roll: bool,
    pub angular_velocity_rad_s: f32,
    pub roll_duration_s: f32,
}

/// Evaluates whether a landing triggers a forward roll (`fall_height > 2.0m`, `omega = v_fwd / R_torso`).
pub fn evaluate_landing_roll(
    fall_height_m: f32,
    forward_speed_mps: f32,
    torso_radius_m: f32,
) -> LandingRollReport {
    let h = if fall_height_m.is_finite() {
        fall_height_m.max(0.0)
    } else {
        0.0
    };
    let v = if forward_speed_mps.is_finite() {
        forward_speed_mps.abs()
    } else {
        0.0
    };
    let r = if torso_radius_m.is_finite() {
        torso_radius_m.clamp(0.15, 0.8)
    } else {
        0.32
    };
    let requires_roll = h > 2.0;
    let omega = (v.max(1.8)) / r;
    let duration = TAU / omega;
    LandingRollReport {
        requires_roll,
        angular_velocity_rad_s: omega,
        roll_duration_s: duration,
    }
}

/// Parkour obstacle traversal classification based on `h_obs / H_character` (`§2.9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObstacleActionKind {
    /// `h_obs <= 0.45 * H`
    StepUp,
    /// `0.45 * H < h_obs <= 0.85 * H` (2-Bone IK hand vault)
    Vault,
    /// `0.85 * H < h_obs <= 1.30 * H` (climb / mantle)
    Mantle,
    /// `h_obs > 1.30 * H`
    Blocked,
}

impl ObstacleActionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StepUp => "step_up",
            Self::Vault => "vault",
            Self::Mantle => "mantle",
            Self::Blocked => "blocked",
        }
    }
}

/// Classifies obstacle height `h_obs` relative to character height `H` (`§2.9`).
pub fn classify_parkour_obstacle(
    obstacle_height_m: f32,
    character_height_m: f32,
) -> ObstacleActionKind {
    let h_char = if character_height_m.is_finite() {
        character_height_m.max(0.3)
    } else {
        1.75
    };
    let h_obs = if obstacle_height_m.is_finite() {
        obstacle_height_m.max(0.0)
    } else {
        0.0
    };
    let ratio = h_obs / h_char;
    if ratio <= 0.45 {
        ObstacleActionKind::StepUp
    } else if ratio <= 0.85 {
        ObstacleActionKind::Vault
    } else if ratio <= 1.30 {
        ObstacleActionKind::Mantle
    } else {
        ObstacleActionKind::Blocked
    }
}

/// Dynamic action kinds that can be procedurally baked into a `CharacterRig` `AnimationClip`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum DynamicActionBakeKind {
    Jump(JumpBallisticsParams),
    SideHop(SideHopParams),
    PowerSlide(PowerSlideParams),
    KineticStrike(KineticChainParams),
    LandingRoll {
        fall_height_m: f32,
        forward_speed_mps: f32,
    },
    VaultMantle {
        obstacle_height_m: f32,
        character_height_m: f32,
    },
}

/// Procedurally bakes a Froude-number, distance-driven rational gait cycle (`Walk`/`Jog`/`Sprint`)
/// onto `rig` with anatomical Swing–Twist clamping per bone (`§2.7`–`§2.8`).
pub fn bake_rational_gait_clip(
    rig: &CharacterRig,
    species: AnatomySpecies,
    speed_mps: f32,
    leg_length_m: f32,
    duration_secs: f32,
    fps: u32,
    clip_name: &str,
) -> Result<(AnimationClip, GaitPoseFrame), CoreError> {
    let dur = ensure_finite_f32(duration_secs)?.clamp(0.2, 30.0);
    let speed = ensure_finite_f32(speed_mps)?.clamp(0.0, 25.0);
    let leg = ensure_finite_f32(leg_length_m)?.clamp(0.12, 3.0);
    let fps = fps.clamp(6, 60);
    let frame_count = ((dur * fps as f32).round() as usize).clamp(4, 360);
    let profiles = anatomical_joint_profiles(species);
    let summary_frame = evaluate_gait_frame(species, speed, leg, 0.0, None, DEFAULT_GRAVITY_MPS2);

    let has_upper_arm_bones = rig.bones.iter().any(|b| {
        let l = b.name.to_ascii_lowercase();
        l.contains("upperarm") || l.contains("upper_arm")
    });
    let select_limb_idx = |lower: &str, is_right: bool, limbs: &[LimbPhaseSample]| -> usize {
        if limbs.len() >= 4 {
            let is_front = lower.contains("front")
                || lower.contains("fore")
                || lower.contains("fl")
                || lower.contains("fr")
                || lower.contains("scapula")
                || lower.contains("humerus");
            let want = match (is_front, is_right) {
                (true, false) => "FL",
                (true, true) => "FR",
                (false, false) => "BL",
                (false, true) => "BR",
            };
            limbs.iter().position(|l| l.limb_name == want).unwrap_or(0)
        } else if is_right && limbs.len() > 1 {
            1
        } else {
            0
        }
    };

    let mut channels: Vec<BoneChannel> = Vec::with_capacity(rig.bones.len());
    for bone in &rig.bones {
        let lower = bone.name.to_ascii_lowercase();
        let profile = match_anatomical_profile(&bone.name, &profiles);
        let is_left = has_bone_side(&lower, "left", "l");
        let is_right = has_bone_side(&lower, "right", "r");
        let mut keys = Vec::with_capacity(frame_count + 1);

        let mut phase = 0.0f32;
        let dt = dur / frame_count as f32;
        for f in 0..=frame_count {
            let t = f as f32 * dt;
            let gf = evaluate_gait_frame(species, speed, leg, phase, None, DEFAULT_GRAVITY_MPS2);
            let mut tr = Vec3::ZERO;
            let mut delta_rot = Quat::IDENTITY;

            if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                tr.y += gf.pelvis_bob_m;
                delta_rot = Quat::from_rotation_x(gf.forward_lean_deg.to_radians());
            } else if lower.contains("spine") || lower.contains("chest") || lower.contains("torso")
            {
                delta_rot = Quat::from_rotation_y(gf.shoulder_counter_yaw_deg.to_radians())
                    * Quat::from_rotation_x(
                        (gf.forward_lean_deg * 0.4 + gf.spine_flex_deg * 0.3).to_radians(),
                    );
            } else if lower.contains("head") && species == AnatomySpecies::Avian {
                tr.z += gf.avian_head_offset_m;
            } else if lower.contains("thigh")
                || lower.contains("upperleg")
                || lower.contains("upper_leg")
                || lower.contains("femur")
                || lower == "leftleg"
                || lower == "rightleg"
            {
                let limb_idx = select_limb_idx(&lower, is_right, &gf.limbs);
                let deg = gf.limbs.get(limb_idx).map_or(0.0, |l| l.hip_pitch_deg);
                delta_rot = Quat::from_rotation_x(deg.to_radians());
            } else if lower.contains("calf")
                || lower.contains("shin")
                || lower.contains("knee")
                || lower.contains("lowerleg")
                || lower.contains("lower_leg")
                || lower.contains("tibia")
                || lower.contains("tibiotars")
            {
                let limb_idx = select_limb_idx(&lower, is_right, &gf.limbs);
                let deg = gf.limbs.get(limb_idx).map_or(0.0, |l| l.knee_flex_deg);
                delta_rot = Quat::from_rotation_x(deg.to_radians());
            } else if lower.contains("upperarm")
                || lower.contains("upper_arm")
                || (!has_upper_arm_bones
                    && (lower.contains("shoulder") || lower == "leftarm" || lower == "rightarm"))
            {
                let deg = if is_right {
                    gf.right_arm_swing_deg
                } else if is_left {
                    gf.left_arm_swing_deg
                } else {
                    0.0
                };
                delta_rot = Quat::from_rotation_x(deg.to_radians());
            } else if has_upper_arm_bones && lower.contains("shoulder") {
                // Subtle clavicle/shoulder follow when dedicated UpperArm bones exist (prevents double-swing, `IM-26`).
                let deg = if is_right {
                    gf.right_arm_swing_deg * 0.15
                } else if is_left {
                    gf.left_arm_swing_deg * 0.15
                } else {
                    0.0
                };
                delta_rot = Quat::from_rotation_x(deg.to_radians());
            } else if lower.contains("elbow")
                || lower.contains("forearm")
                || lower.contains("lowerarm")
                || lower.contains("lower_arm")
            {
                let base_flex: f32 = match gf.mode {
                    GaitMode::Idle => 5.0,
                    GaitMode::Walk => 20.0,
                    GaitMode::JogTrot => 85.0,
                    GaitMode::SprintGallop => 95.0,
                };
                delta_rot = Quat::from_rotation_x(-base_flex.to_radians());
            }

            let mut posed_rot = (bone.rest_local.rotation * delta_rot).normalize();
            if let Some(prof) = profile {
                if let Ok(clamped) = apply_soft_joint_limit(posed_rot, prof.twist_axis, &prof.limit)
                {
                    posed_rot = clamped.clamped_quat;
                }
            }
            let rot_delta = (bone.rest_local.rotation.inverse() * posed_rot).normalize();
            keys.push(Keyframe {
                time_secs: t,
                translation: tr,
                rotation: rot_delta,
                scale: Vec3::ONE,
                interpolation: crate::character::KeyframeInterpolation::Linear,
            });
            if gf.mode != GaitMode::Idle && gf.stride_length_m > 0.0 {
                phase = advance_distance_driven_phase(phase, speed, dt, gf.stride_length_m);
            }
        }
        channels.push(BoneChannel {
            bone_id: bone.id,
            keyframes: keys,
        });
    }

    let mut clip = AnimationClip::new_empty(clip_name.to_string(), dur);
    clip.channels = channels;
    Ok((clip, summary_frame))
}

fn has_bone_side(lower: &str, long: &str, short: &str) -> bool {
    lower.starts_with(long)
        || lower
            .split(['_', '.', '-', ' '])
            .any(|tok| tok == long || tok == short)
}

/// Procedurally bakes a physics-driven dynamic action (`Jump`, `SideHop`, `PowerSlide`,
/// `KineticStrike`, `LandingRoll`, or `VaultMantle`) onto `rig` (`§2.9`).
pub fn bake_dynamic_action_clip(
    rig: &CharacterRig,
    action: DynamicActionBakeKind,
    fps: u32,
    clip_name: &str,
) -> Result<AnimationClip, CoreError> {
    let fps = fps.clamp(6, 60);
    let dur = match action {
        DynamicActionBakeKind::Jump(p) => {
            let rep = solve_jump_ballistics(&p)?;
            (rep.landing_time_s + 0.35).clamp(0.4, 5.0)
        }
        DynamicActionBakeKind::SideHop(_) => 0.65,
        DynamicActionBakeKind::PowerSlide(_) => 1.0,
        DynamicActionBakeKind::KineticStrike(p) => {
            ensure_finite_f32(p.duration_secs)?.clamp(0.25, 5.0)
        }
        DynamicActionBakeKind::LandingRoll {
            fall_height_m,
            forward_speed_mps,
        } => evaluate_landing_roll(fall_height_m, forward_speed_mps, 0.32)
            .roll_duration_s
            .clamp(0.35, 3.0),
        DynamicActionBakeKind::VaultMantle {
            obstacle_height_m,
            character_height_m,
        } => {
            ensure_finite_f32(obstacle_height_m)?;
            ensure_finite_f32(character_height_m)?;
            0.9
        }
    };
    let frame_count = ((dur * fps as f32).round() as usize).clamp(4, 240);
    let profiles = anatomical_joint_profiles(AnatomySpecies::Humanoid);

    let has_upper_arm_bones = rig.bones.iter().any(|b| {
        let l = b.name.to_ascii_lowercase();
        l.contains("upperarm") || l.contains("upper_arm")
    });
    let is_knee_bone = |l: &str| {
        l.contains("calf")
            || l.contains("knee")
            || l.contains("shin")
            || l.contains("lowerleg")
            || l.contains("lower_leg")
    };
    let is_primary_arm_bone = |l: &str| {
        l.contains("upperarm")
            || l.contains("upper_arm")
            || (!has_upper_arm_bones
                && (l.contains("shoulder") || l == "leftarm" || l == "rightarm"))
    };

    let mut channels = Vec::with_capacity(rig.bones.len());
    for bone in &rig.bones {
        let lower = bone.name.to_ascii_lowercase();
        let profile = match_anatomical_profile(&bone.name, &profiles);
        let is_right = has_bone_side(&lower, "right", "r");
        let mut keys = Vec::with_capacity(frame_count + 1);

        for f in 0..=frame_count {
            let u = f as f32 / frame_count as f32;
            let t = u * dur;
            let mut tr = Vec3::ZERO;
            let mut delta_rot = Quat::IDENTITY;

            match action {
                DynamicActionBakeKind::Jump(p) => {
                    let rep = solve_jump_ballistics(&p)?;
                    let jp = sample_jump_pose(u, &rep);
                    if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                        tr.y += jp.pelvis_offset_y_m;
                        delta_rot = Quat::from_rotation_x(jp.torso_pitch_deg.to_radians());
                    } else if is_knee_bone(&lower) {
                        delta_rot = Quat::from_rotation_x(jp.knee_flex_deg.to_radians());
                    }
                }
                DynamicActionBakeKind::SideHop(p) => {
                    let sh = evaluate_side_hop(u, &p);
                    if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                        tr += sh.position_offset;
                        delta_rot = Quat::from_rotation_z(sh.torso_counter_lean_deg.to_radians());
                    } else if lower.contains("thigh")
                        || lower.contains("hip")
                        || lower.contains("upperleg")
                        || lower == "leftleg"
                        || lower == "rightleg"
                    {
                        delta_rot = Quat::from_rotation_z(sh.push_hip_abduction_deg.to_radians());
                    }
                }
                DynamicActionBakeKind::PowerSlide(p) => {
                    let ps = evaluate_power_slide(t, &p)?;
                    let env = (PI * u).sin();
                    if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                        let drop_to_slide =
                            (bone.rest_local.translation.y - ps.pelvis_height_m).max(0.0);
                        tr.y -= drop_to_slide * env;
                        // Slide forward along Tessel's `+Z` front axis (`IM-27`).
                        tr.z += ps.distance_m * 0.25;
                        delta_rot =
                            Quat::from_rotation_x((ps.torso_lean_back_deg * env).to_radians());
                    } else if is_knee_bone(&lower) {
                        let flex = if is_right { 115.0 * env } else { 10.0 * env };
                        delta_rot = Quat::from_rotation_x(flex.to_radians());
                    }
                }
                DynamicActionBakeKind::KineticStrike(p) => {
                    let ks = evaluate_kinetic_strike_chain(u, &p);
                    if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                        delta_rot = Quat::from_rotation_y(ks.hip_yaw_deg.to_radians());
                    } else if lower.contains("spine")
                        || lower.contains("chest")
                        || lower.contains("torso")
                    {
                        delta_rot = Quat::from_rotation_y(ks.torso_yaw_deg.to_radians());
                    } else if is_right && is_primary_arm_bone(&lower) {
                        delta_rot = Quat::from_rotation_x(ks.shoulder_swing_deg.to_radians());
                    } else if is_right
                        && (lower.contains("elbow")
                            || lower.contains("forearm")
                            || lower.contains("lowerarm"))
                    {
                        delta_rot = Quat::from_rotation_x(ks.elbow_flex_deg.to_radians());
                    } else if is_right && (lower.contains("wrist") || lower.contains("hand")) {
                        delta_rot = Quat::from_rotation_x(ks.wrist_snap_deg.to_radians());
                    }
                }
                DynamicActionBakeKind::LandingRoll { .. } => {
                    if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                        delta_rot = Quat::from_rotation_x(TAU * u);
                    } else if is_knee_bone(&lower) {
                        delta_rot = Quat::from_rotation_x((115.0 * (PI * u).sin()).to_radians());
                    }
                }
                DynamicActionBakeKind::VaultMantle {
                    obstacle_height_m,
                    character_height_m,
                } => {
                    let h_obs = ensure_finite_f32(obstacle_height_m)?.max(0.0);
                    let h_char = ensure_finite_f32(character_height_m)?.max(0.3);
                    let kind = classify_parkour_obstacle(h_obs, h_char);
                    let lift = match kind {
                        ObstacleActionKind::StepUp => h_obs,
                        ObstacleActionKind::Vault => h_obs * 1.15,
                        ObstacleActionKind::Mantle => h_obs,
                        ObstacleActionKind::Blocked => 0.0,
                    };
                    if lower.contains("hips") || lower.contains("pelvis") || lower == "root" {
                        tr.y += lift * (PI * u).sin();
                        delta_rot = Quat::from_rotation_x((35.0 * (PI * u).sin()).to_radians());
                    } else if is_primary_arm_bone(&lower) {
                        delta_rot = Quat::from_rotation_x((95.0 * (PI * u).sin()).to_radians());
                    }
                }
            }

            let mut posed_rot = (bone.rest_local.rotation * delta_rot).normalize();
            // Do not clamp full-body root roll rotation during LandingRoll.
            if !matches!(action, DynamicActionBakeKind::LandingRoll { .. }) {
                if let Some(prof) = profile {
                    if let Ok(clamped) =
                        apply_soft_joint_limit(posed_rot, prof.twist_axis, &prof.limit)
                    {
                        posed_rot = clamped.clamped_quat;
                    }
                }
            }
            let rot_delta = (bone.rest_local.rotation.inverse() * posed_rot).normalize();
            keys.push(Keyframe {
                time_secs: t,
                translation: tr,
                rotation: rot_delta,
                scale: Vec3::ONE,
                interpolation: crate::character::KeyframeInterpolation::Linear,
            });
        }
        channels.push(BoneChannel {
            bone_id: bone.id,
            keyframes: keys,
        });
    }

    let mut clip = AnimationClip::new_empty(clip_name.to_string(), dur);
    clip.channels = channels;
    Ok(clip)
}
