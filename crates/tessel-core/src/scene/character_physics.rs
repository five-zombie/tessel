use glam::{Mat4, Vec3};

use crate::mesh::MeshBvhTriangle;
use crate::scene::{BvhColliderCandidate, CollisionProfile, NodeId, SceneState, TwoLevelBvh};
use crate::voxel::VoxelCoord;

/// Default standing human test character height in meters (`§5.1`).
pub const DEFAULT_CHARACTER_HEIGHT_M: f32 = 1.75;
/// Standard architectural human-eye walkthrough camera height in meters (`TS7`, aligned with Issue #34).
pub const DEFAULT_HUMAN_EYE_HEIGHT_M: f32 = 1.65;
/// Default standing human test character capsule radius in meters (`§5.1`).
pub const DEFAULT_CHARACTER_RADIUS_M: f32 = 0.30;
/// Default maximum automatic stair riser step-up height in meters (`§5.1`).
pub const DEFAULT_STEP_UP_HEIGHT_M: f32 = 0.35;
/// Default maximum walkable ramp angle in degrees (`§5.1`).
pub const DEFAULT_MAX_SLOPE_DEG: f32 = 45.0;
/// Default walking speed in meters per second.
pub const DEFAULT_WALK_SPEED_MPS: f32 = 3.6;
/// Default sprint speed multiplier.
pub const DEFAULT_SPRINT_MULTIPLIER: f32 = 1.75;
/// Default jump vertical impulse velocity in meters per second (`~1.27 m` apex under `9.81 m/s²`).
pub const DEFAULT_JUMP_VELOCITY_MPS: f32 = 5.0;
/// Default downward gravitational acceleration in meters per second squared.
pub const DEFAULT_GRAVITY_MPS2: f32 = 9.81;
/// Default upward probe distance when measuring overhead headroom clearance in meters.
pub const DEFAULT_HEADROOM_PROBE_DISTANCE_M: f32 = 10.0;
/// Default ungrounded vertical drop distance from start position flagged as `fell_into_void`.
pub const DEFAULT_VOID_DROP_THRESHOLD_M: f32 = 3.0;

const MAX_PHYSICS_SUBSTEP_SECS: f32 = 1.0 / 60.0;
const MAX_FRAME_DT_SECS: f32 = 0.1;
const MAX_SIMULATED_DURATION_SECS: f32 = 60.0;
const MAX_DEPENETRATION_ITERS: usize = 8;
const MAX_VOXEL_CELLS_PER_QUERY: usize = 4096;
const CONTACT_SKIN_EPS: f32 = 1e-4;
const FLOOR_SNAP_MARGIN_M: f32 = 0.06;

/// Sub-Unit: Tunable physical dimensions and kinematic parameters for `Spawn Character Helper` (`§5.1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkthroughCharacterConfig {
    pub height: f32,
    pub radius: f32,
    pub step_up_height: f32,
    pub max_slope_deg: f32,
    pub walk_speed: f32,
    pub sprint_multiplier: f32,
    pub jump_velocity: f32,
    pub gravity: f32,
    pub eye_height_ratio: f32,
    /// Optional explicit override for studio collision-profile filtering:
    /// - `None` (default): enforces `is_collidable()` (`collision_profile != None`, `Occluder`,
    ///   `TransparentDivider`) whenever any modular `RenderRefEntry` marks colliders; otherwise
    ///   collides with all visible 3D meshes/voxels so standalone scenes also work immediately.
    /// - `Some(true)`: strictly collides only with `is_collidable()` studio refs.
    /// - `Some(false)`: collides with all visible 3D geometry.
    pub require_collision_profile: Option<bool>,
}

impl Default for WalkthroughCharacterConfig {
    fn default() -> Self {
        Self {
            height: DEFAULT_CHARACTER_HEIGHT_M,
            radius: DEFAULT_CHARACTER_RADIUS_M,
            step_up_height: DEFAULT_STEP_UP_HEIGHT_M,
            max_slope_deg: DEFAULT_MAX_SLOPE_DEG,
            walk_speed: DEFAULT_WALK_SPEED_MPS,
            sprint_multiplier: DEFAULT_SPRINT_MULTIPLIER,
            jump_velocity: DEFAULT_JUMP_VELOCITY_MPS,
            gravity: DEFAULT_GRAVITY_MPS2,
            eye_height_ratio: 0.90,
            require_collision_profile: None,
        }
    }
}

impl WalkthroughCharacterConfig {
    /// Human-eye architectural review preset (`1.65 m` eye level on a `1.75 m` standing capsule,
    /// `TS7` / Issue #34 alignment).
    pub fn human_eye() -> Self {
        Self {
            height: DEFAULT_CHARACTER_HEIGHT_M,
            eye_height_ratio: DEFAULT_HUMAN_EYE_HEIGHT_M / DEFAULT_CHARACTER_HEIGHT_M,
            ..Self::default()
        }
        .sanitized()
    }

    /// Returns effective eye elevation above `feet_position` in world meters.
    pub fn eye_height_m(&self) -> f32 {
        self.height * self.eye_height_ratio
    }

    pub fn sanitized(self) -> Self {
        let radius = if self.radius.is_finite() {
            self.radius.clamp(0.10, 1.50)
        } else {
            DEFAULT_CHARACTER_RADIUS_M
        };
        let min_height = radius * 2.0 + 0.05;
        let height = if self.height.is_finite() {
            self.height.clamp(min_height, 5.0)
        } else {
            DEFAULT_CHARACTER_HEIGHT_M.max(min_height)
        };
        let step_up_height = if self.step_up_height.is_finite() {
            self.step_up_height.clamp(0.0, (height * 0.45).min(1.0))
        } else {
            DEFAULT_STEP_UP_HEIGHT_M
        };
        let max_slope_deg = if self.max_slope_deg.is_finite() {
            self.max_slope_deg.clamp(5.0, 80.0)
        } else {
            DEFAULT_MAX_SLOPE_DEG
        };
        let walk_speed = if self.walk_speed.is_finite() {
            self.walk_speed.clamp(0.2, 25.0)
        } else {
            DEFAULT_WALK_SPEED_MPS
        };
        let sprint_multiplier = if self.sprint_multiplier.is_finite() {
            self.sprint_multiplier.clamp(1.0, 5.0)
        } else {
            DEFAULT_SPRINT_MULTIPLIER
        };
        let jump_velocity = if self.jump_velocity.is_finite() {
            self.jump_velocity.clamp(0.0, 25.0)
        } else {
            DEFAULT_JUMP_VELOCITY_MPS
        };
        let gravity = if self.gravity.is_finite() {
            self.gravity.clamp(0.5, 50.0)
        } else {
            DEFAULT_GRAVITY_MPS2
        };
        let eye_height_ratio = if self.eye_height_ratio.is_finite() {
            self.eye_height_ratio.clamp(0.5, 0.98)
        } else {
            0.90
        };
        Self {
            height,
            radius,
            step_up_height,
            max_slope_deg,
            walk_speed,
            sprint_multiplier,
            jump_velocity,
            gravity,
            eye_height_ratio,
            require_collision_profile: self.require_collision_profile,
        }
    }

    /// Minimum `normal.y` component for a surface to be considered walkable (`cos(max_slope_deg)`).
    pub fn min_floor_normal_y(&self) -> f32 {
        self.max_slope_deg.clamp(5.0, 80.0).to_radians().cos()
    }

    /// Resolves whether collider broadphase queries should filter strictly to `is_collidable()` refs.
    pub fn effective_require_collision_profile(&self, scene: &SceneState) -> bool {
        if let Some(explicit) = self.require_collision_profile {
            return explicit;
        }
        scene.render_refs.values().any(|r| r.is_collidable())
    }
}

/// Per-frame movement input for `Spawn Character Helper`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WalkthroughInput {
    /// Forward/backward movement intent (`+1.0` forward, `-1.0` backward).
    pub move_forward: f32,
    /// Strafe right/left movement intent (`+1.0` right, `-1.0` left).
    pub move_right: f32,
    /// Multiplies horizontal walking speed by `config.sprint_multiplier`.
    pub sprint: bool,
    /// Triggers a vertical jump impulse when grounded.
    pub jump_pressed: bool,
    /// Camera horizontal yaw (radians) aligning `move_forward` / `move_right` to view direction.
    pub yaw: f32,
}

/// Unit Anchor: Runtime kinematic physics state of the `Spawn Character Helper` capsule (`§5.1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkthroughCharacterState {
    /// World-space position of the bottom-most point of the character's feet.
    pub feet_position: Vec3,
    /// Current world-space linear velocity in meters per second.
    pub velocity: Vec3,
    /// Facing yaw in radians.
    pub yaw: f32,
    /// `true` when standing on a walkable surface (`normal.y >= cos(max_slope_deg)`).
    pub grounded: bool,
    /// Normal vector of the surface currently supporting the character.
    pub ground_normal: Vec3,
    /// Height delta (meters) of the most recent automatic stair step-up climb.
    pub last_step_height: f32,
    /// `true` if a solid wall, steep slope (`> max_slope_deg`), or overly tall step blocked movement.
    pub blocked_by_wall: bool,
    /// Scene node currently supporting the character when grounded (`None` on virtual grid or airborne).
    pub standing_on_node_id: Option<NodeId>,
    /// Scene node that blocked movement during the most recent step (`None` when unblocked).
    pub blocked_by_node_id: Option<NodeId>,
    /// Vertical clearance in meters from `feet_position.y` to the lowest overhead ceiling/lintel hit.
    pub headroom_clearance_m: Option<f32>,
    pub config: WalkthroughCharacterConfig,
}

impl WalkthroughCharacterState {
    pub fn new(feet_position: Vec3, yaw: f32, config: WalkthroughCharacterConfig) -> Self {
        let cfg = config.sanitized();
        let pos = if feet_position.is_finite() {
            feet_position
        } else {
            Vec3::ZERO
        };
        let safe_yaw = if yaw.is_finite() { yaw } else { 0.0 };
        Self {
            feet_position: pos,
            velocity: Vec3::ZERO,
            yaw: safe_yaw,
            grounded: false,
            ground_normal: Vec3::Y,
            last_step_height: 0.0,
            blocked_by_wall: false,
            standing_on_node_id: None,
            blocked_by_node_id: None,
            headroom_clearance_m: None,
            config: cfg,
        }
    }

    /// World-space eye position of the character (`feet_position + height * eye_height_ratio`).
    pub fn eye_position(&self) -> Vec3 {
        self.feet_position + Vec3::Y * (self.config.height * self.config.eye_height_ratio)
    }

    /// Slope angle in degrees of the ground surface supporting the character (`0.0` when airborne).
    pub fn ground_slope_deg(&self) -> f32 {
        if !self.grounded {
            return 0.0;
        }
        self.ground_normal.y.clamp(-1.0, 1.0).acos().to_degrees()
    }

    /// World-space vertical segment `(bottom_sphere_center, top_sphere_center)` defining the capsule.
    pub fn capsule_segment(&self) -> (Vec3, Vec3) {
        capsule_segment_at(self.feet_position, self.config)
    }

    /// World-space AABB enclosing the full standing capsule.
    pub fn world_aabb(&self) -> (Vec3, Vec3) {
        capsule_aabb_at(self.feet_position, self.config)
    }
}

/// Summary report returned by [`simulate_walkthrough_move`].
#[derive(Debug, Clone, PartialEq)]
pub struct WalkthroughMoveReport {
    pub start_position: Vec3,
    pub end_position: Vec3,
    pub distance_traveled_m: f32,
    pub simulated_duration_secs: f32,
    pub was_blocked: bool,
    pub blocked_by_node_id: Option<NodeId>,
    pub max_step_climbed_m: f32,
    pub fell_into_void: bool,
    pub headroom_clearance_m: Option<f32>,
}

/// Diagnostic report for a single segment in [`run_walkthrough_path`].
#[derive(Debug, Clone, PartialEq)]
pub struct WalkthroughPathSegmentReport {
    pub segment_index: usize,
    pub start: Vec3,
    pub target: Vec3,
    pub reached: Vec3,
    pub passed: bool,
    pub stuck_position: Option<Vec3>,
    pub blocking_node_id: Option<NodeId>,
    pub blocking_node_name: Option<String>,
    pub riser_exceeds_step_limit: bool,
    pub headroom_clearance_m: Option<f32>,
    pub headroom_below_capsule: bool,
    pub max_step_climbed_m: f32,
    pub fell_into_void: bool,
    pub failure_reason: Option<String>,
}

/// Aggregate report returned by [`run_walkthrough_path`].
#[derive(Debug, Clone, PartialEq)]
pub struct WalkthroughPathReport {
    pub passed: bool,
    pub segments: Vec<WalkthroughPathSegmentReport>,
    pub final_position: Vec3,
}

#[derive(Debug, Clone, Copy)]
struct CapsuleContact {
    normal: Vec3,
    penetration: f32,
    node_id: NodeId,
}

#[inline]
fn capsule_segment_at(feet: Vec3, cfg: WalkthroughCharacterConfig) -> (Vec3, Vec3) {
    let r = cfg.radius;
    let top_y = (cfg.height - r).max(r);
    (feet + Vec3::Y * r, feet + Vec3::Y * top_y)
}

#[inline]
fn capsule_center_at(feet: Vec3, cfg: WalkthroughCharacterConfig) -> Vec3 {
    feet + Vec3::Y * (cfg.height * 0.5)
}

#[inline]
fn capsule_aabb_at(feet: Vec3, cfg: WalkthroughCharacterConfig) -> (Vec3, Vec3) {
    let r = cfg.radius;
    (
        Vec3::new(feet.x - r, feet.y, feet.z - r),
        Vec3::new(feet.x + r, feet.y + cfg.height, feet.z + r),
    )
}

/// Spawns a grounded `WalkthroughCharacterState` near `(hint_x, hint_z)` by probing downward from
/// `start_y` against walkable colliders in `bvh`. Falls back to `y = 0.0` (or `start_y` if below
/// zero) when no floor collider exists underneath.
pub fn spawn_walkthrough_character(
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    hint_xz: [f32; 2],
    start_y: f32,
    yaw: f32,
    config: WalkthroughCharacterConfig,
) -> WalkthroughCharacterState {
    let cfg = config.sanitized();
    let x = if hint_xz[0].is_finite() {
        hint_xz[0]
    } else {
        0.0
    };
    let z = if hint_xz[1].is_finite() {
        hint_xz[1]
    } else {
        0.0
    };
    let probe_top = if start_y.is_finite() {
        start_y.max(0.5) + 2.0
    } else {
        3.0
    };
    let strict = cfg.effective_require_collision_profile(scene);
    let min_floor_y = cfg.min_floor_normal_y();

    let landed = probe_floor_height(
        scene,
        bvh,
        Vec3::new(x, probe_top, z),
        probe_top + 100.0,
        cfg.radius * 0.8,
        min_floor_y,
        strict,
    );

    let (feet_y, grounded, ground_normal, standing_on_node_id) = match landed {
        Some((hit_y, normal, node_id)) => (hit_y, true, normal, Some(node_id)),
        None if scene.environment.show_grid => (0.0, true, Vec3::Y, None),
        None => {
            let fallback_y = if start_y.is_finite() {
                start_y.max(0.0)
            } else {
                0.0
            };
            (fallback_y, false, Vec3::Y, None)
        }
    };

    let mut state = WalkthroughCharacterState::new(Vec3::new(x, feet_y, z), yaw, cfg);
    state.grounded = grounded;
    state.ground_normal = ground_normal;
    state.standing_on_node_id = standing_on_node_id;
    state.headroom_clearance_m =
        probe_headroom_clearance(&state, scene, bvh, DEFAULT_HEADROOM_PROBE_DISTANCE_M);
    state
}

/// Measures vertical headroom clearance (meters) from `state.feet_position.y` to the lowest
/// overhead downward-facing ceiling or lintel hit across the character's capsule footprint.
pub fn probe_headroom_clearance(
    state: &WalkthroughCharacterState,
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    max_distance: f32,
) -> Option<f32> {
    probe_headroom_hit(state, scene, bvh, max_distance).map(|(h, _)| h)
}

fn probe_headroom_hit(
    state: &WalkthroughCharacterState,
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    max_distance: f32,
) -> Option<(f32, NodeId)> {
    if !max_distance.is_finite() || max_distance <= 0.05 {
        return None;
    }
    let cfg = state.config.sanitized();
    let strict = cfg.effective_require_collision_profile(scene);
    let base_y = state.feet_position.y + 0.05;
    let probe_radius = (cfg.radius * 0.75).max(0.05);
    let qmin = Vec3::new(
        state.feet_position.x - probe_radius - 0.05,
        base_y - 0.05,
        state.feet_position.z - probe_radius - 0.05,
    );
    let qmax = Vec3::new(
        state.feet_position.x + probe_radius + 0.05,
        state.feet_position.y + max_distance + 0.05,
        state.feet_position.z + probe_radius + 0.05,
    );
    let colliders = bvh.query_colliders_aabb(qmin, qmax, strict);
    let mut tri_scratch = Vec::with_capacity(32);
    probe_headroom_in_colliders(
        scene,
        &colliders,
        Vec3::new(state.feet_position.x, base_y, state.feet_position.z),
        state.feet_position.y,
        max_distance,
        probe_radius,
        &mut tri_scratch,
    )
}

/// Advances the `Spawn Character Helper` physics simulation by `dt_secs` with deterministic
/// sub-stepping (`<= 1/60 s`):
/// - Solid wall blocking & smooth wall sliding against `collision_profile != None` and
///   `Occluder` / `TransparentDivider` surfaces.
/// - Automatic stair step-up (`<= config.step_up_height`) & walkable slope traversal (`<= max_slope_deg`).
/// - Deterministic jump impulse (`Space`), gravity, ceiling clamp, and ground check.
pub fn step_walkthrough_character(
    state: &mut WalkthroughCharacterState,
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    input: WalkthroughInput,
    dt_secs: f32,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    state.config = state.config.sanitized();
    if !state.feet_position.is_finite() {
        state.feet_position = Vec3::ZERO;
    }
    if !state.velocity.is_finite() {
        state.velocity = Vec3::ZERO;
    }

    let clamped_dt = dt_secs.min(MAX_FRAME_DT_SECS);
    let substeps = ((clamped_dt / MAX_PHYSICS_SUBSTEP_SECS).ceil() as usize).clamp(1, 8);
    let sub_dt = clamped_dt / (substeps as f32);

    let mut jump_pending = input.jump_pressed;
    state.blocked_by_wall = false;
    state.blocked_by_node_id = None;
    state.last_step_height = 0.0;

    for _ in 0..substeps {
        let sub_input = WalkthroughInput {
            jump_pressed: jump_pending,
            ..input
        };
        jump_pending = false;
        step_single_substep(state, scene, bvh, sub_input, sub_dt);
    }

    state.headroom_clearance_m =
        probe_headroom_clearance(state, scene, bvh, DEFAULT_HEADROOM_PROBE_DISTANCE_M);
}

/// Runs a deterministic multi-tick walkthrough move for `duration_secs` using fixed `1/60 s`
/// substeps (capped at `60.0 s`) and returns telemetry summarizing the movement.
pub fn simulate_walkthrough_move(
    state: &mut WalkthroughCharacterState,
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    input: WalkthroughInput,
    duration_secs: f32,
) -> WalkthroughMoveReport {
    let start_position = state.feet_position;
    let clamped_duration = if duration_secs.is_finite() && duration_secs > 0.0 {
        duration_secs.min(MAX_SIMULATED_DURATION_SECS)
    } else {
        0.0
    };
    let mut remaining = clamped_duration;
    let mut first_tick = true;
    let mut was_blocked = false;
    let mut blocked_by_node_id: Option<NodeId> = None;
    let mut max_step_climbed_m = 0.0f32;

    while remaining > 1e-6 {
        let dt = remaining.min(MAX_PHYSICS_SUBSTEP_SECS);
        let tick_input = WalkthroughInput {
            jump_pressed: first_tick && input.jump_pressed,
            ..input
        };
        first_tick = false;
        step_walkthrough_character(state, scene, bvh, tick_input, dt);
        if state.blocked_by_wall {
            was_blocked = true;
            if state.blocked_by_node_id.is_some() {
                blocked_by_node_id = state.blocked_by_node_id;
            }
        }
        if state.last_step_height > max_step_climbed_m {
            max_step_climbed_m = state.last_step_height;
        }
        remaining -= dt;
    }

    let headroom_clearance_m =
        probe_headroom_clearance(state, scene, bvh, DEFAULT_HEADROOM_PROBE_DISTANCE_M);
    state.headroom_clearance_m = headroom_clearance_m;

    let end_position = state.feet_position;
    let fell_into_void =
        !state.grounded && (start_position.y - end_position.y >= DEFAULT_VOID_DROP_THRESHOLD_M);

    WalkthroughMoveReport {
        start_position,
        end_position,
        distance_traveled_m: start_position.distance(end_position),
        simulated_duration_secs: clamped_duration,
        was_blocked,
        blocked_by_node_id,
        max_step_climbed_m,
        fell_into_void,
        headroom_clearance_m,
    }
}

/// Walks the character sequentially across `waypoints` in headless simulation, recording
/// per-segment diagnostics (blocking collider, riser exceeding `step_up_height`, low headroom
/// below capsule height, and void falls).
pub fn run_walkthrough_path(
    state: &mut WalkthroughCharacterState,
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    waypoints: &[Vec3],
) -> WalkthroughPathReport {
    let mut segments = Vec::with_capacity(waypoints.len());
    let mut all_passed = true;

    for (segment_index, &raw_target) in waypoints.iter().enumerate() {
        let target = if raw_target.is_finite() {
            raw_target
        } else {
            state.feet_position
        };
        let start = state.feet_position;
        let cfg = state.config.sanitized();
        let arrival_tol_xz = (cfg.radius * 0.85).max(0.25);
        let init_dx = target.x - start.x;
        let init_dz = target.z - start.z;
        let init_dist_xz = (init_dx * init_dx + init_dz * init_dz).sqrt();
        let max_ticks = (((init_dist_xz / cfg.walk_speed) * 2.5 + 1.0) / MAX_PHYSICS_SUBSTEP_SECS)
            .ceil() as usize;
        let max_ticks = max_ticks.clamp(60, 3600);

        let mut reached_xz = init_dist_xz <= arrival_tol_xz;
        let mut max_step_climbed_m = 0.0f32;
        let mut blocking_node_id: Option<NodeId> = None;
        let mut was_blocked = false;
        let mut min_headroom: Option<(f32, Option<NodeId>)> =
            probe_headroom_hit(state, scene, bvh, DEFAULT_HEADROOM_PROBE_DISTANCE_M)
                .map(|(h, nid)| (h, Some(nid)));

        let mut best_dist_xz = init_dist_xz;
        let mut stale_ticks = 0usize;
        let mut last_yaw = state.yaw;

        for _ in 0..max_ticks {
            let dx = target.x - state.feet_position.x;
            let dz = target.z - state.feet_position.z;
            let dist_xz = (dx * dx + dz * dz).sqrt();
            if dist_xz <= arrival_tol_xz {
                reached_xz = true;
                break;
            }

            let yaw = (-dx).atan2(-dz);
            last_yaw = yaw;
            step_walkthrough_character(
                state,
                scene,
                bvh,
                WalkthroughInput {
                    move_forward: 1.0,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw,
                },
                MAX_PHYSICS_SUBSTEP_SECS,
            );

            if state.blocked_by_wall {
                was_blocked = true;
                if state.blocked_by_node_id.is_some() {
                    blocking_node_id = state.blocked_by_node_id;
                }
            }
            if state.last_step_height > max_step_climbed_m {
                max_step_climbed_m = state.last_step_height;
            }
            if let Some((h, nid)) =
                probe_headroom_hit(state, scene, bvh, DEFAULT_HEADROOM_PROBE_DISTANCE_M)
            {
                if min_headroom.is_none_or(|(prev_h, _)| h < prev_h) {
                    min_headroom = Some((h, Some(nid)));
                }
            }

            let new_dx = target.x - state.feet_position.x;
            let new_dz = target.z - state.feet_position.z;
            let new_dist_xz = (new_dx * new_dx + new_dz * new_dz).sqrt();
            if new_dist_xz <= arrival_tol_xz {
                reached_xz = true;
                break;
            }
            if !state.grounded && start.y - state.feet_position.y >= DEFAULT_VOID_DROP_THRESHOLD_M {
                break;
            }
            if new_dist_xz + 0.005 < best_dist_xz {
                best_dist_xz = new_dist_xz;
                stale_ticks = 0;
            } else {
                stale_ticks += 1;
                if stale_ticks >= 20 {
                    break;
                }
            }
        }

        let fell_into_void =
            !state.grounded && start.y - state.feet_position.y >= DEFAULT_VOID_DROP_THRESHOLD_M;
        let mut headroom_clearance_m = min_headroom.map(|(h, _)| h);
        let mut headroom_below_capsule =
            headroom_clearance_m.is_some_and(|h| h + 1e-3 < cfg.height);
        let mut headroom_blocker_node_id = if headroom_below_capsule {
            min_headroom.and_then(|(_, nid)| nid)
        } else {
            None
        };

        let mut riser_exceeds_step_limit = false;
        if !reached_xz && was_blocked {
            let fwd = Vec3::new(-last_yaw.sin(), 0.0, -last_yaw.cos()).normalize_or_zero();
            if fwd.length_squared() > 1e-6 {
                let strict = cfg.effective_require_collision_profile(scene);
                // Check for a low lintel / doorway header directly ahead that blocked the upper capsule.
                if !headroom_below_capsule {
                    let ahead_origin =
                        state.feet_position + fwd * (cfg.radius + 0.15) + Vec3::Y * 0.05;
                    let probe_r = (cfg.radius * 0.5).max(0.05);
                    let qmin = Vec3::new(
                        ahead_origin.x - probe_r - 0.05,
                        ahead_origin.y - 0.05,
                        ahead_origin.z - probe_r - 0.05,
                    );
                    let qmax = Vec3::new(
                        ahead_origin.x + probe_r + 0.05,
                        state.feet_position.y + cfg.height + 0.1,
                        ahead_origin.z + probe_r + 0.05,
                    );
                    let ahead_colliders = bvh.query_colliders_aabb(qmin, qmax, strict);
                    let mut tri_scratch = Vec::with_capacity(32);
                    if let Some((h, nid)) = probe_headroom_in_colliders(
                        scene,
                        &ahead_colliders,
                        ahead_origin,
                        state.feet_position.y,
                        cfg.height + 0.05,
                        probe_r,
                        &mut tri_scratch,
                    ) {
                        if h + 1e-3 < cfg.height {
                            headroom_clearance_m =
                                Some(headroom_clearance_m.map_or(h, |prev| prev.min(h)));
                            headroom_below_capsule = true;
                            headroom_blocker_node_id = Some(nid);
                        }
                    }
                }
                let probe_pos =
                    state.feet_position + fwd * (cfg.radius + 0.15) + Vec3::Y * cfg.height;
                if let Some((ahead_y, _, ahead_nid)) = probe_floor_height(
                    scene,
                    bvh,
                    probe_pos,
                    cfg.height + 0.5,
                    cfg.radius * 0.5,
                    cfg.min_floor_normal_y(),
                    strict,
                ) {
                    let delta_y = ahead_y - state.feet_position.y;
                    if delta_y > cfg.step_up_height + 0.01 && delta_y <= cfg.height {
                        riser_exceeds_step_limit = true;
                        if blocking_node_id.is_none() {
                            blocking_node_id = Some(ahead_nid);
                        }
                    }
                }
            }
        }

        if blocking_node_id.is_none() && headroom_below_capsule {
            blocking_node_id = headroom_blocker_node_id;
        }
        let blocking_node_name =
            blocking_node_id.and_then(|nid| scene.nodes.get(&nid).map(|n| n.name.clone()));

        let failure_reason = if fell_into_void {
            Some("fell_into_void".to_string())
        } else if headroom_below_capsule {
            Some("headroom_below_capsule".to_string())
        } else if riser_exceeds_step_limit {
            Some("riser_exceeds_step_limit".to_string())
        } else if !reached_xz && was_blocked {
            Some("blocked_by_collider".to_string())
        } else if !reached_xz {
            Some("did_not_reach_waypoint".to_string())
        } else {
            None
        };

        let passed = failure_reason.is_none();
        if !passed {
            all_passed = false;
        }
        let stuck_position = (!passed).then_some(state.feet_position);

        segments.push(WalkthroughPathSegmentReport {
            segment_index,
            start,
            target,
            reached: state.feet_position,
            passed,
            stuck_position,
            blocking_node_id,
            blocking_node_name,
            riser_exceeds_step_limit,
            headroom_clearance_m,
            headroom_below_capsule,
            max_step_climbed_m,
            fell_into_void,
            failure_reason,
        });
    }

    WalkthroughPathReport {
        passed: all_passed,
        segments,
        final_position: state.feet_position,
    }
}

fn step_single_substep(
    state: &mut WalkthroughCharacterState,
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    input: WalkthroughInput,
    dt: f32,
) {
    let cfg = state.config;
    let strict = cfg.effective_require_collision_profile(scene);
    let min_floor_ny = cfg.min_floor_normal_y();

    let yaw = if input.yaw.is_finite() {
        input.yaw
    } else {
        state.yaw
    };
    state.yaw = yaw;

    // Horizontal wish direction matching `OrbitCamera::walk`: forward = (-sin(yaw), 0, -cos(yaw)).
    let fwd_in = if input.move_forward.is_finite() {
        input.move_forward.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let right_in = if input.move_right.is_finite() {
        input.move_right.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos()).normalize_or_zero();
    let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin()).normalize_or_zero();
    let wish_dir = (forward * fwd_in + right * right_in).normalize_or_zero();
    let speed = cfg.walk_speed
        * if input.sprint {
            cfg.sprint_multiplier
        } else {
            1.0
        };
    let move_xz = wish_dir * (speed * dt);
    state.velocity.x = wish_dir.x * speed;
    state.velocity.z = wish_dir.z * speed;

    let was_grounded = state.grounded;
    let mut jumped_this_step = false;
    if input.jump_pressed && state.grounded {
        state.velocity.y = cfg.jump_velocity;
        state.grounded = false;
        jumped_this_step = true;
    }

    // Apply deterministic gravity.
    state.velocity.y = (state.velocity.y - cfg.gravity * dt).max(-30.0);

    // Broadphase query covering horizontal sweep, vertical sweep, and step-up envelope.
    let (aabb_min, aabb_max) = capsule_aabb_at(state.feet_position, cfg);
    let sweep_pad_xz = move_xz.length() + cfg.radius + 0.25;
    let dy = state.velocity.y * dt;
    let pad_down = (-dy).max(0.0) + cfg.step_up_height + 0.25;
    let pad_up = dy.max(0.0) + cfg.step_up_height + 0.25;
    let colliders = bvh.query_colliders_aabb(
        Vec3::new(
            aabb_min.x - sweep_pad_xz,
            aabb_min.y - pad_down,
            aabb_min.z - sweep_pad_xz,
        ),
        Vec3::new(
            aabb_max.x + sweep_pad_xz,
            aabb_max.y + pad_up,
            aabb_max.z + sweep_pad_xz,
        ),
        strict,
    );

    let mut tri_scratch = Vec::with_capacity(64);

    // 1. Horizontal movement + wall sliding + automatic stair step-up.
    let mut stepped_up_this_substep = false;
    let mut stepped_on_node_id: Option<NodeId> = None;
    if move_xz.length_squared() > 1e-10 {
        let start_feet = state.feet_position;
        let (direct_feet, direct_wall_hit, direct_blocker) = resolve_horizontal_move(
            start_feet,
            move_xz,
            cfg,
            min_floor_ny,
            scene,
            &colliders,
            &mut tri_scratch,
        );

        let direct_progress = horizontal_progress(start_feet, direct_feet, wish_dir);
        let desired_progress = move_xz.length();

        let mut chosen_feet = direct_feet;
        let mut wall_blocked = direct_wall_hit;
        let mut wall_blocker = direct_blocker;

        if was_grounded
            && !jumped_this_step
            && direct_wall_hit
            && cfg.step_up_height > 1e-3
            && direct_progress + 1e-3 < desired_progress
        {
            if let Some((step_feet, step_delta, step_node_id)) = try_stair_step_up(
                start_feet,
                move_xz,
                cfg,
                min_floor_ny,
                scene,
                &colliders,
                &mut tri_scratch,
            ) {
                let step_progress = horizontal_progress(start_feet, step_feet, wish_dir);
                if step_progress > direct_progress + 1e-3 {
                    chosen_feet = step_feet;
                    wall_blocked = false;
                    wall_blocker = None;
                    stepped_up_this_substep = true;
                    stepped_on_node_id = Some(step_node_id);
                    state.last_step_height = step_delta;
                }
            }
        }

        state.feet_position = chosen_feet;
        if wall_blocked {
            state.blocked_by_wall = true;
            if wall_blocker.is_some() {
                state.blocked_by_node_id = wall_blocker;
            }
        }
    }

    if stepped_up_this_substep {
        state.velocity.y = 0.0;
        state.grounded = true;
        state.ground_normal = Vec3::Y;
        state.standing_on_node_id = stepped_on_node_id;
        return;
    }

    // 2. Vertical movement (gravity / jump / floor landing / ceiling clamp / steep slope slide).
    // Iterative deepest-contact resolution prevents multi-triangle / multi-voxel push summation.
    let prev_feet = state.feet_position;
    let mut trial_feet = prev_feet + Vec3::Y * (state.velocity.y * dt);
    let mut landed_ground = false;
    let mut landed_normal = Vec3::Y;
    let mut landed_node_id: Option<NodeId> = None;

    for _ in 0..MAX_DEPENETRATION_ITERS {
        let contacts = collect_capsule_contacts(
            trial_feet,
            prev_feet,
            cfg,
            scene,
            &colliders,
            &mut tri_scratch,
        );
        let Some(deepest) = contacts
            .into_iter()
            .filter(|c| c.penetration > CONTACT_SKIN_EPS)
            .max_by(|a, b| a.penetration.total_cmp(&b.penetration))
        else {
            break;
        };
        if deepest.normal.y >= min_floor_ny {
            // Walkable floor or ramp: push strictly upward out of the surface so slopes stay stable.
            let push_y = deepest.penetration / deepest.normal.y.max(0.25);
            trial_feet.y += push_y.min(deepest.penetration * 1.5);
            if state.velocity.y <= 0.0 {
                state.velocity.y = 0.0;
                landed_ground = true;
                landed_normal = deepest.normal;
                landed_node_id = Some(deepest.node_id);
            }
        } else if deepest.normal.y <= -0.5 {
            // Ceiling: push downward and cancel upward jump velocity.
            trial_feet += deepest.normal * deepest.penetration;
            if state.velocity.y > 0.0 {
                state.velocity.y = 0.0;
            }
        } else {
            // Steep slope (> max_slope_deg) or vertical wall: push away cleanly (slides down steep slopes).
            trial_feet += deepest.normal * deepest.penetration;
            if deepest.normal.y > 0.05 && state.velocity.y < 0.0 {
                let vn = state.velocity.dot(deepest.normal);
                if vn < 0.0 {
                    state.velocity -= deepest.normal * vn;
                }
                state.blocked_by_wall = true;
                state.blocked_by_node_id = Some(deepest.node_id);
            }
        }
    }

    state.feet_position = trial_feet;
    if landed_ground {
        state.grounded = true;
        state.ground_normal = landed_normal;
        state.standing_on_node_id = landed_node_id;
        return;
    }

    // 3. Step-down / downhill ramp grounding when walking off stairs without jumping.
    if was_grounded && !jumped_this_step && state.velocity.y <= 0.0 {
        let max_snap = cfg.step_up_height + FLOOR_SNAP_MARGIN_M;
        if let Some((floor_y, normal, node_id)) = probe_floor_height_in_colliders(
            scene,
            &colliders,
            state.feet_position + Vec3::Y * 0.08,
            max_snap + 0.08,
            cfg.radius,
            min_floor_ny,
            &mut tri_scratch,
        ) {
            let drop = state.feet_position.y - floor_y;
            if drop >= -0.02 && drop <= max_snap {
                state.feet_position.y = floor_y;
                state.velocity.y = 0.0;
                state.grounded = true;
                state.ground_normal = normal;
                state.standing_on_node_id = Some(node_id);
                return;
            }
        }
    }

    // 4. Static ground check (for zero-vertical-velocity contact resting on a floor or stair lip).
    if !jumped_this_step && state.velocity.y <= 0.0 {
        if let Some((floor_y, normal, node_id)) = probe_floor_height_in_colliders(
            scene,
            &colliders,
            state.feet_position + Vec3::Y * 0.05,
            0.09,
            cfg.radius,
            min_floor_ny,
            &mut tri_scratch,
        ) {
            if (state.feet_position.y - floor_y).abs() <= 0.05 {
                state.feet_position.y = floor_y;
                state.velocity.y = 0.0;
                state.grounded = true;
                state.ground_normal = normal;
                state.standing_on_node_id = Some(node_id);
                return;
            }
        }
    }

    // 5. Virtual grid floor safety net at y = 0.0 when `environment.show_grid` is enabled
    // and no real collider caught the character above or at ground level.
    if scene.environment.show_grid
        && !jumped_this_step
        && state.velocity.y <= 0.0
        && prev_feet.y >= -0.05
        && state.feet_position.y <= 0.05
    {
        state.feet_position.y = 0.0;
        state.velocity.y = 0.0;
        state.grounded = true;
        state.ground_normal = Vec3::Y;
        state.standing_on_node_id = None;
        return;
    }

    state.grounded = false;
    state.ground_normal = Vec3::Y;
    state.standing_on_node_id = None;
}

#[inline]
fn horizontal_progress(start: Vec3, end: Vec3, wish_dir: Vec3) -> f32 {
    let delta = Vec3::new(end.x - start.x, 0.0, end.z - start.z);
    delta.dot(wish_dir)
}

fn resolve_horizontal_move(
    start_feet: Vec3,
    move_xz: Vec3,
    cfg: WalkthroughCharacterConfig,
    min_floor_ny: f32,
    scene: &SceneState,
    colliders: &[BvhColliderCandidate],
    tri_scratch: &mut Vec<MeshBvhTriangle>,
) -> (Vec3, bool, Option<NodeId>) {
    let mut pos = start_feet + move_xz;
    let mut hit_wall = false;
    let mut blocker_node_id: Option<NodeId> = None;

    // Iterative deepest-contact depenetration avoids summing identical pushes across multi-triangle
    // or multi-voxel wall cells while converging cleanly in corners and ramps.
    for _ in 0..MAX_DEPENETRATION_ITERS {
        let contacts =
            collect_capsule_contacts(pos, start_feet, cfg, scene, colliders, tri_scratch);
        let Some(deepest) = contacts
            .into_iter()
            .filter(|c| c.penetration > CONTACT_SKIN_EPS)
            .max_by(|a, b| a.penetration.total_cmp(&b.penetration))
        else {
            break;
        };
        if deepest.normal.y >= min_floor_ny {
            // Walkable ramp or slight floor overlap: lift smoothly up the ramp surface.
            let lift_y =
                (deepest.penetration / deepest.normal.y.max(0.25)).min(cfg.step_up_height + 0.05);
            pos.y += lift_y;
        } else if deepest.normal.y > -0.5 {
            // Wall or steep slope (> max_slope_deg): resolve horizontally for smooth wall slide.
            let horiz_n = Vec3::new(deepest.normal.x, 0.0, deepest.normal.z).normalize_or_zero();
            if horiz_n.length_squared() > 1e-6 {
                let denom = horiz_n.dot(deepest.normal).max(0.25);
                let push = (deepest.penetration / denom).min(deepest.penetration * 2.0);
                pos += horiz_n * push;
                hit_wall = true;
                blocker_node_id = Some(deepest.node_id);
            } else {
                pos += deepest.normal * deepest.penetration;
                hit_wall = true;
                blocker_node_id = Some(deepest.node_id);
            }
        } else {
            // Ceiling contact while moving horizontally.
            pos += deepest.normal * deepest.penetration;
        }
    }

    (pos, hit_wall, blocker_node_id)
}

fn try_stair_step_up(
    start_feet: Vec3,
    move_xz: Vec3,
    cfg: WalkthroughCharacterConfig,
    min_floor_ny: f32,
    scene: &SceneState,
    colliders: &[BvhColliderCandidate],
    tri_scratch: &mut Vec<MeshBvhTriangle>,
) -> Option<(Vec3, f32, NodeId)> {
    let step_h = cfg.step_up_height;
    let raised_start = start_feet + Vec3::Y * step_h;

    // 1. Verify headroom above the character before stepping up (never clip into low ceilings).
    let headroom_contacts =
        collect_capsule_contacts(raised_start, start_feet, cfg, scene, colliders, tri_scratch);
    if headroom_contacts
        .iter()
        .any(|c| c.penetration > 0.02 && c.normal.y < -0.25)
    {
        return None;
    }

    // 2. Advance horizontally at the raised step height.
    let (raised_moved, _, _) = resolve_horizontal_move(
        raised_start,
        move_xz,
        cfg,
        min_floor_ny,
        scene,
        colliders,
        tri_scratch,
    );

    // 3. Probe downward across the full capsule footprint to land cleanly on the stair tread.
    let (floor_y, _normal, node_id) = probe_floor_height_in_colliders(
        scene,
        colliders,
        raised_moved + Vec3::Y * 0.04,
        step_h + 0.08,
        cfg.radius,
        min_floor_ny,
        tri_scratch,
    )?;

    let step_delta = floor_y - start_feet.y;
    if step_delta <= 0.005 || step_delta > step_h + 0.01 {
        return None;
    }

    let landed_feet = Vec3::new(raised_moved.x, floor_y, raised_moved.z);
    // Reject if the landed position is still deeply embedded in a ceiling or wall.
    let final_contacts = collect_capsule_contacts(
        landed_feet,
        raised_start,
        cfg,
        scene,
        colliders,
        tri_scratch,
    );
    if final_contacts
        .iter()
        .any(|c| c.penetration > 0.04 && c.normal.y < min_floor_ny)
    {
        return None;
    }

    Some((landed_feet, step_delta, node_id))
}

fn collect_capsule_contacts(
    feet: Vec3,
    prev_feet: Vec3,
    cfg: WalkthroughCharacterConfig,
    scene: &SceneState,
    colliders: &[BvhColliderCandidate],
    tri_scratch: &mut Vec<MeshBvhTriangle>,
) -> Vec<CapsuleContact> {
    let (seg_a, seg_b) = capsule_segment_at(feet, cfg);
    let prev_center = capsule_center_at(prev_feet, cfg);
    let (cap_min, cap_max) = capsule_aabb_at(feet, cfg);
    let mut contacts = Vec::new();

    for cand in colliders {
        if !aabbs_overlap(cap_min, cap_max, cand.world_bounds.0, cand.world_bounds.1) {
            continue;
        }
        if cand.is_voxel {
            collect_voxel_collider_contacts(
                scene,
                cand,
                seg_a,
                seg_b,
                prev_center,
                cfg.radius,
                cap_min,
                cap_max,
                &mut contacts,
            );
        } else if let Some(mesh_bvh) = &cand.mesh_bvh {
            if cand.collision_profile == CollisionProfile::ConvexOrBox {
                if let Some((lmin, lmax)) = mesh_bvh.aabb() {
                    collect_transformed_box_contacts(
                        lmin,
                        lmax,
                        cand.world_mat,
                        cand.node_id,
                        seg_a,
                        seg_b,
                        prev_center,
                        cfg.radius,
                        &mut contacts,
                    );
                }
            } else if let Some((local_min, local_max)) =
                transform_aabb_bounds(cand.inv_world, cap_min, cap_max)
            {
                tri_scratch.clear();
                mesh_bvh.query_aabb_triangles(local_min, local_max, tri_scratch);
                for tri in tri_scratch.iter() {
                    let w0 = cand.world_mat.transform_point3(tri.v0);
                    let w1 = cand.world_mat.transform_point3(tri.v1);
                    let w2 = cand.world_mat.transform_point3(tri.v2);
                    if let Some(c) = capsule_triangle_contact(
                        cand.node_id,
                        seg_a,
                        seg_b,
                        prev_center,
                        cfg.radius,
                        w0,
                        w1,
                        w2,
                    ) {
                        contacts.push(c);
                    }
                }
            }
        }
    }

    contacts
}

#[allow(clippy::too_many_arguments)]
fn collect_voxel_collider_contacts(
    scene: &SceneState,
    cand: &BvhColliderCandidate,
    seg_a: Vec3,
    seg_b: Vec3,
    prev_center: Vec3,
    radius: f32,
    cap_min: Vec3,
    cap_max: Vec3,
    out: &mut Vec<CapsuleContact>,
) {
    let Some(vol) = scene.voxel_volumes.get(&cand.node_id) else {
        return;
    };
    let s = scene.unit_scale;
    if !s.is_finite() || s <= 0.0 {
        return;
    }
    let Some((vmin, vmax)) = vol.bounds() else {
        return;
    };
    let Some((local_min, local_max)) = transform_aabb_bounds(cand.inv_world, cap_min, cap_max)
    else {
        return;
    };

    let ix_min = (local_min.x / s).floor() as i32;
    let iy_min = (local_min.y / s).floor() as i32;
    let iz_min = (local_min.z / s).floor() as i32;
    let ix_max = (local_max.x / s).ceil() as i32;
    let iy_max = (local_max.y / s).ceil() as i32;
    let iz_max = (local_max.z / s).ceil() as i32;

    let x0 = ix_min.max(vmin.x);
    let y0 = iy_min.max(vmin.y);
    let z0 = iz_min.max(vmin.z);
    let x1 = ix_max.min(vmax.x);
    let y1 = iy_max.min(vmax.y);
    let z1 = iz_max.min(vmax.z);
    if x0 > x1 || y0 > y1 || z0 > z1 {
        return;
    }

    let axis_aligned = is_axis_aligned_positive_scale(cand.world_mat);
    let mut visited = 0usize;
    for y in y0..=y1 {
        for z in z0..=z1 {
            for x in x0..=x1 {
                visited += 1;
                if visited > MAX_VOXEL_CELLS_PER_QUERY {
                    return;
                }
                if vol.get(VoxelCoord::new(x, y, z)).is_none() {
                    continue;
                }
                let lmin = Vec3::new(x as f32, y as f32, z as f32) * s;
                let lmax = Vec3::new((x + 1) as f32, (y + 1) as f32, (z + 1) as f32) * s;
                if axis_aligned {
                    let wmin = cand.world_mat.transform_point3(lmin);
                    let wmax = cand.world_mat.transform_point3(lmax);
                    if let Some(c) = capsule_aabb_contact(
                        cand.node_id,
                        seg_a,
                        seg_b,
                        prev_center,
                        radius,
                        wmin.min(wmax),
                        wmin.max(wmax),
                    ) {
                        out.push(c);
                    }
                } else {
                    collect_transformed_box_contacts(
                        lmin,
                        lmax,
                        cand.world_mat,
                        cand.node_id,
                        seg_a,
                        seg_b,
                        prev_center,
                        radius,
                        out,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_transformed_box_contacts(
    lmin: Vec3,
    lmax: Vec3,
    world_mat: Mat4,
    node_id: NodeId,
    seg_a: Vec3,
    seg_b: Vec3,
    prev_center: Vec3,
    radius: f32,
    out: &mut Vec<CapsuleContact>,
) {
    if is_axis_aligned_positive_scale(world_mat) {
        let wmin = world_mat.transform_point3(lmin);
        let wmax = world_mat.transform_point3(lmax);
        if let Some(c) = capsule_aabb_contact(
            node_id,
            seg_a,
            seg_b,
            prev_center,
            radius,
            wmin.min(wmax),
            wmin.max(wmax),
        ) {
            out.push(c);
        }
        return;
    }

    let c = [
        world_mat.transform_point3(Vec3::new(lmin.x, lmin.y, lmin.z)),
        world_mat.transform_point3(Vec3::new(lmax.x, lmin.y, lmin.z)),
        world_mat.transform_point3(Vec3::new(lmax.x, lmax.y, lmin.z)),
        world_mat.transform_point3(Vec3::new(lmin.x, lmax.y, lmin.z)),
        world_mat.transform_point3(Vec3::new(lmin.x, lmin.y, lmax.z)),
        world_mat.transform_point3(Vec3::new(lmax.x, lmin.y, lmax.z)),
        world_mat.transform_point3(Vec3::new(lmax.x, lmax.y, lmax.z)),
        world_mat.transform_point3(Vec3::new(lmin.x, lmax.y, lmax.z)),
    ];
    const BOX_TRIS: [(usize, usize, usize); 12] = [
        // -Z
        (0, 2, 1),
        (0, 3, 2),
        // +Z
        (4, 5, 6),
        (4, 6, 7),
        // -X
        (0, 4, 7),
        (0, 7, 3),
        // +X
        (1, 2, 6),
        (1, 6, 5),
        // -Y
        (0, 1, 5),
        (0, 5, 4),
        // +Y
        (3, 7, 6),
        (3, 6, 2),
    ];
    for (i0, i1, i2) in BOX_TRIS {
        if let Some(contact) = capsule_triangle_contact(
            node_id,
            seg_a,
            seg_b,
            prev_center,
            radius,
            c[i0],
            c[i1],
            c[i2],
        ) {
            out.push(contact);
        }
    }
}

fn probe_floor_height(
    scene: &SceneState,
    bvh: &TwoLevelBvh,
    top_origin: Vec3,
    max_distance: f32,
    probe_radius: f32,
    min_floor_ny: f32,
    strict: bool,
) -> Option<(f32, Vec3, NodeId)> {
    let qmin = Vec3::new(
        top_origin.x - probe_radius - 0.1,
        top_origin.y - max_distance,
        top_origin.z - probe_radius - 0.1,
    );
    let qmax = Vec3::new(
        top_origin.x + probe_radius + 0.1,
        top_origin.y + 0.1,
        top_origin.z + probe_radius + 0.1,
    );
    let colliders = bvh.query_colliders_aabb(qmin, qmax, strict);
    let mut tri_scratch = Vec::with_capacity(32);
    probe_floor_height_in_colliders(
        scene,
        &colliders,
        top_origin,
        max_distance,
        probe_radius,
        min_floor_ny,
        &mut tri_scratch,
    )
}

/// Multi-ray vertical footprint probe (center + 4 cardinal offsets inside capsule radius)
/// returning the highest walkable floor/stair tread hit `(hit_y, normal, node_id)` within `max_distance`.
fn probe_floor_height_in_colliders(
    scene: &SceneState,
    colliders: &[BvhColliderCandidate],
    top_origin: Vec3,
    max_distance: f32,
    probe_radius: f32,
    min_floor_ny: f32,
    tri_scratch: &mut Vec<MeshBvhTriangle>,
) -> Option<(f32, Vec3, NodeId)> {
    if colliders.is_empty() || max_distance <= 1e-4 {
        return None;
    }
    let diag = probe_radius * std::f32::consts::FRAC_1_SQRT_2;
    let offsets = [
        Vec3::ZERO,
        Vec3::new(probe_radius, 0.0, 0.0),
        Vec3::new(-probe_radius, 0.0, 0.0),
        Vec3::new(0.0, 0.0, probe_radius),
        Vec3::new(0.0, 0.0, -probe_radius),
        Vec3::new(diag, 0.0, diag),
        Vec3::new(-diag, 0.0, diag),
        Vec3::new(diag, 0.0, -diag),
        Vec3::new(-diag, 0.0, -diag),
    ];
    let ray_dir = -Vec3::Y;
    let mut best_hit: Option<(f32, Vec3, NodeId)> = None;

    let qmin = Vec3::new(
        top_origin.x - probe_radius - 0.05,
        top_origin.y - max_distance,
        top_origin.z - probe_radius - 0.05,
    );
    let qmax = Vec3::new(
        top_origin.x + probe_radius + 0.05,
        top_origin.y + 0.05,
        top_origin.z + probe_radius + 0.05,
    );

    for cand in colliders {
        if !aabbs_overlap(qmin, qmax, cand.world_bounds.0, cand.world_bounds.1) {
            continue;
        }
        if cand.is_voxel {
            let Some(vol) = scene.voxel_volumes.get(&cand.node_id) else {
                continue;
            };
            let s = scene.unit_scale;
            if !s.is_finite() || s <= 0.0 {
                continue;
            }
            for off in offsets {
                let ray_orig = top_origin + off;
                let local_orig = cand.inv_world.transform_point3(ray_orig);
                let local_dir_raw = cand.inv_world.transform_vector3(ray_dir);
                let local_len = local_dir_raw.length();
                if local_len <= 1e-8 || !local_orig.is_finite() || !local_dir_raw.is_finite() {
                    continue;
                }
                let local_dir = local_dir_raw / local_len;
                let local_max_t = max_distance * local_len;
                if let Some((lp, ln)) = crate::scene::spatial::raycast_voxel_volume_chunked(
                    vol,
                    s,
                    local_orig,
                    local_dir,
                    local_max_t,
                ) {
                    let wp = cand.world_mat.transform_point3(lp);
                    let mut wn = cand
                        .inv_world
                        .transpose()
                        .transform_vector3(ln)
                        .normalize_or_zero();
                    if wn.dot(ray_dir) > 0.0 {
                        wn = -wn;
                    }
                    if wn.y >= min_floor_ny
                        && wp.y <= top_origin.y + 1e-4
                        && wp.y >= top_origin.y - max_distance - 1e-4
                        && best_hit.is_none_or(|(by, _, _)| wp.y > by)
                    {
                        best_hit = Some((wp.y, wn, cand.node_id));
                    }
                }
            }
        } else if let Some(mesh_bvh) = &cand.mesh_bvh {
            if cand.collision_profile == CollisionProfile::ConvexOrBox {
                if let Some((lmin, lmax)) = mesh_bvh.aabb() {
                    for off in offsets {
                        let ray_orig = top_origin + off;
                        let local_orig = cand.inv_world.transform_point3(ray_orig);
                        let local_dir_raw = cand.inv_world.transform_vector3(ray_dir);
                        let local_len = local_dir_raw.length();
                        if local_len <= 1e-8 {
                            continue;
                        }
                        let local_dir = local_dir_raw / local_len;
                        if let Some((t, ln)) = ray_aabb_hit_with_normal(
                            local_orig,
                            local_dir,
                            lmin,
                            lmax,
                            max_distance * local_len,
                        ) {
                            let wp = cand.world_mat.transform_point3(local_orig + local_dir * t);
                            let mut wn = cand
                                .inv_world
                                .transpose()
                                .transform_vector3(ln)
                                .normalize_or_zero();
                            if wn.dot(ray_dir) > 0.0 {
                                wn = -wn;
                            }
                            if wn.y >= min_floor_ny && best_hit.is_none_or(|(by, _, _)| wp.y > by) {
                                best_hit = Some((wp.y, wn, cand.node_id));
                            }
                        }
                    }
                }
            } else if let Some((local_min, local_max)) =
                transform_aabb_bounds(cand.inv_world, qmin, qmax)
            {
                tri_scratch.clear();
                mesh_bvh.query_aabb_triangles(local_min, local_max, tri_scratch);
                for tri in tri_scratch.iter() {
                    let w0 = cand.world_mat.transform_point3(tri.v0);
                    let w1 = cand.world_mat.transform_point3(tri.v1);
                    let w2 = cand.world_mat.transform_point3(tri.v2);
                    let mut wn = (w1 - w0).cross(w2 - w0).normalize_or_zero();
                    if wn.y < 0.0 {
                        wn = -wn;
                    }
                    if wn.y < min_floor_ny {
                        continue;
                    }
                    for off in offsets {
                        let ray_orig = top_origin + off;
                        if let Some(t) =
                            intersect_ray_triangle_double_sided(ray_orig, ray_dir, w0, w1, w2)
                        {
                            if t >= 0.0 && t <= max_distance {
                                let hit_y = ray_orig.y - t;
                                if best_hit.is_none_or(|(by, _, _)| hit_y > by) {
                                    best_hit = Some((hit_y, wn, cand.node_id));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    best_hit
}

/// Multi-ray upward footprint probe returning `(clearance_m, node_id)` for the lowest overhead
/// ceiling/lintel surface relative to `feet_y`.
fn probe_headroom_in_colliders(
    scene: &SceneState,
    colliders: &[BvhColliderCandidate],
    origin: Vec3,
    feet_y: f32,
    max_distance: f32,
    probe_radius: f32,
    tri_scratch: &mut Vec<MeshBvhTriangle>,
) -> Option<(f32, NodeId)> {
    if colliders.is_empty() || max_distance <= 1e-4 {
        return None;
    }
    let offsets = [
        Vec3::ZERO,
        Vec3::new(probe_radius, 0.0, 0.0),
        Vec3::new(-probe_radius, 0.0, 0.0),
        Vec3::new(0.0, 0.0, probe_radius),
        Vec3::new(0.0, 0.0, -probe_radius),
    ];
    let ray_dir = Vec3::Y;
    let mut best_hit: Option<(f32, NodeId)> = None;

    let qmin = Vec3::new(
        origin.x - probe_radius - 0.05,
        origin.y - 0.05,
        origin.z - probe_radius - 0.05,
    );
    let qmax = Vec3::new(
        origin.x + probe_radius + 0.05,
        feet_y + max_distance + 0.05,
        origin.z + probe_radius + 0.05,
    );

    for cand in colliders {
        if !aabbs_overlap(qmin, qmax, cand.world_bounds.0, cand.world_bounds.1) {
            continue;
        }
        if cand.is_voxel {
            let Some(vol) = scene.voxel_volumes.get(&cand.node_id) else {
                continue;
            };
            let s = scene.unit_scale;
            if !s.is_finite() || s <= 0.0 {
                continue;
            }
            for off in offsets {
                let ray_orig = origin + off;
                let local_orig = cand.inv_world.transform_point3(ray_orig);
                let local_dir_raw = cand.inv_world.transform_vector3(ray_dir);
                let local_len = local_dir_raw.length();
                if local_len <= 1e-8 || !local_orig.is_finite() || !local_dir_raw.is_finite() {
                    continue;
                }
                let local_dir = local_dir_raw / local_len;
                let local_max_t = (max_distance * local_len).max(0.0);
                if let Some((lp, ln)) = crate::scene::spatial::raycast_voxel_volume_chunked(
                    vol,
                    s,
                    local_orig,
                    local_dir,
                    local_max_t,
                ) {
                    let wp = cand.world_mat.transform_point3(lp);
                    let mut wn = cand
                        .inv_world
                        .transpose()
                        .transform_vector3(ln)
                        .normalize_or_zero();
                    if wn.dot(ray_dir) > 0.0 {
                        wn = -wn;
                    }
                    let clearance = (wp.y - feet_y).max(0.0);
                    if wn.y <= -0.25
                        && wp.y >= origin.y - 1e-4
                        && clearance <= max_distance + 1e-4
                        && best_hit.is_none_or(|(bh, _)| clearance < bh)
                    {
                        best_hit = Some((clearance, cand.node_id));
                    }
                }
            }
        } else if let Some(mesh_bvh) = &cand.mesh_bvh {
            if cand.collision_profile == CollisionProfile::ConvexOrBox {
                if let Some((lmin, lmax)) = mesh_bvh.aabb() {
                    for off in offsets {
                        let ray_orig = origin + off;
                        let local_orig = cand.inv_world.transform_point3(ray_orig);
                        let local_dir_raw = cand.inv_world.transform_vector3(ray_dir);
                        let local_len = local_dir_raw.length();
                        if local_len <= 1e-8 {
                            continue;
                        }
                        let local_dir = local_dir_raw / local_len;
                        if let Some((t, ln)) = ray_aabb_hit_with_normal(
                            local_orig,
                            local_dir,
                            lmin,
                            lmax,
                            max_distance * local_len,
                        ) {
                            let wp = cand.world_mat.transform_point3(local_orig + local_dir * t);
                            let mut wn = cand
                                .inv_world
                                .transpose()
                                .transform_vector3(ln)
                                .normalize_or_zero();
                            if wn.dot(ray_dir) > 0.0 {
                                wn = -wn;
                            }
                            let clearance = (wp.y - feet_y).max(0.0);
                            if wn.y <= -0.25
                                && wp.y >= origin.y - 1e-4
                                && clearance <= max_distance + 1e-4
                                && best_hit.is_none_or(|(bh, _)| clearance < bh)
                            {
                                best_hit = Some((clearance, cand.node_id));
                            }
                        }
                    }
                }
            } else if let Some((local_min, local_max)) =
                transform_aabb_bounds(cand.inv_world, qmin, qmax)
            {
                tri_scratch.clear();
                mesh_bvh.query_aabb_triangles(local_min, local_max, tri_scratch);
                let flip_det = cand.world_mat.determinant() < 0.0;
                for tri in tri_scratch.iter() {
                    let w0 = cand.world_mat.transform_point3(tri.v0);
                    let w1 = cand.world_mat.transform_point3(tri.v1);
                    let w2 = cand.world_mat.transform_point3(tri.v2);
                    let mut wn = (w1 - w0).cross(w2 - w0).normalize_or_zero();
                    if flip_det {
                        wn = -wn;
                    }
                    if wn.y > -0.25 {
                        continue;
                    }
                    for off in offsets {
                        let ray_orig = origin + off;
                        if let Some(t) =
                            intersect_ray_triangle_double_sided(ray_orig, ray_dir, w0, w1, w2)
                        {
                            let hit_y = ray_orig.y + t;
                            let clearance = (hit_y - feet_y).max(0.0);
                            if t >= 0.0
                                && clearance <= max_distance
                                && best_hit.is_none_or(|(bh, _)| clearance < bh)
                            {
                                best_hit = Some((clearance, cand.node_id));
                            }
                        }
                    }
                }
            }
        }
    }

    best_hit
}

fn capsule_aabb_contact(
    node_id: NodeId,
    seg_a: Vec3,
    seg_b: Vec3,
    prev_center: Vec3,
    radius: f32,
    bmin: Vec3,
    bmax: Vec3,
) -> Option<CapsuleContact> {
    let seg_y_min = seg_a.y.min(seg_b.y);
    let seg_y_max = seg_a.y.max(seg_b.y);
    let cx = seg_a.x.clamp(bmin.x, bmax.x);
    let cz = seg_a.z.clamp(bmin.z, bmax.z);
    let (sy, cy) = if seg_y_max < bmin.y {
        (seg_y_max, bmin.y)
    } else if seg_y_min > bmax.y {
        (seg_y_min, bmax.y)
    } else {
        let overlap_mid = 0.5 * (seg_y_min.max(bmin.y) + seg_y_max.min(bmax.y));
        (overlap_mid, overlap_mid)
    };
    let p_seg = Vec3::new(seg_a.x, sy, seg_a.z);
    let p_box = Vec3::new(cx, cy, cz);
    let diff = p_seg - p_box;
    let dist_sq = diff.length_squared();
    if dist_sq >= radius * radius {
        return None;
    }
    if dist_sq > 1e-10 {
        let dist = dist_sq.sqrt();
        return Some(CapsuleContact {
            normal: diff / dist,
            penetration: radius - dist,
            node_id,
        });
    }

    // Capsule axis lies directly inside the AABB: resolve along minimum penetration face oriented
    // toward `prev_center` so thin walls never snap to the far side.
    let box_center = (bmin + bmax) * 0.5;
    let dx_neg = (p_seg.x - bmin.x).abs();
    let dx_pos = (bmax.x - p_seg.x).abs();
    let dy_neg = (p_seg.y - bmin.y).abs();
    let dy_pos = (bmax.y - p_seg.y).abs();
    let dz_neg = (p_seg.z - bmin.z).abs();
    let dz_pos = (bmax.z - p_seg.z).abs();

    let candidates = [
        (dx_neg, -Vec3::X),
        (dx_pos, Vec3::X),
        (dy_neg, -Vec3::Y),
        (dy_pos, Vec3::Y),
        (dz_neg, -Vec3::Z),
        (dz_pos, Vec3::Z),
    ];
    let to_prev = prev_center - box_center;
    let best = candidates
        .into_iter()
        .min_by(|(da, na), (db, nb)| {
            let pen_a = *da + if na.dot(to_prev) >= 0.0 { 0.0 } else { 0.25 };
            let pen_b = *db + if nb.dot(to_prev) >= 0.0 { 0.0 } else { 0.25 };
            pen_a.total_cmp(&pen_b)
        })
        .unwrap_or((0.0, Vec3::Y));

    Some(CapsuleContact {
        normal: best.1,
        penetration: radius + best.0,
        node_id,
    })
}

#[allow(clippy::too_many_arguments)]
fn capsule_triangle_contact(
    node_id: NodeId,
    seg_a: Vec3,
    seg_b: Vec3,
    prev_center: Vec3,
    radius: f32,
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
) -> Option<CapsuleContact> {
    let tri_cross = (v1 - v0).cross(v2 - v0);
    if tri_cross.length_squared() <= 1e-12 {
        return None;
    }
    let mut tri_n = tri_cross.normalize();
    let (p_seg, p_tri) = closest_points_segment_triangle(seg_a, seg_b, v0, v1, v2);
    let diff = p_seg - p_tri;
    let dist_sq = diff.length_squared();
    if dist_sq >= radius * radius {
        return None;
    }

    // Orient geometric normal toward the side the capsule originated from (`prev_center`) so
    // single-sided walls & floors never push the player through to the back side.
    if tri_n.dot(prev_center - v0) < 0.0 {
        tri_n = -tri_n;
    }

    if dist_sq > 1e-10 {
        let dist = dist_sq.sqrt();
        let mut normal = diff / dist;
        // If the capsule axis crossed the triangle plane, flip back toward `prev_center` side.
        if normal.dot(tri_n) < -0.25 && (p_seg - v0).dot(tri_n) < 0.0 {
            normal = tri_n;
            let signed_behind = -(p_seg - v0).dot(tri_n);
            return Some(CapsuleContact {
                normal,
                penetration: radius + signed_behind.max(0.0),
                node_id,
            });
        }
        Some(CapsuleContact {
            normal,
            penetration: radius - dist,
            node_id,
        })
    } else {
        Some(CapsuleContact {
            normal: tri_n,
            penetration: radius,
            node_id,
        })
    }
}

/// Exact closest point pair `(p_seg, p_tri)` between segment `[seg_a, seg_b]` and triangle `(v0, v1, v2)`.
fn closest_points_segment_triangle(
    seg_a: Vec3,
    seg_b: Vec3,
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
) -> (Vec3, Vec3) {
    // 1. Check direct interior intersection of segment with triangle plane.
    let seg_dir = seg_b - seg_a;
    let tri_n = (v1 - v0).cross(v2 - v0);
    let denom = seg_dir.dot(tri_n);
    if denom.abs() > 1e-10 {
        let t = (v0 - seg_a).dot(tri_n) / denom;
        if (0.0..=1.0).contains(&t) {
            let p = seg_a + seg_dir * t;
            let q = closest_point_on_triangle(p, v0, v1, v2);
            if (p - q).length_squared() <= 1e-10 {
                return (p, q);
            }
        }
    }

    // 2. Compare segment endpoints against triangle interior/boundary.
    let q_a = closest_point_on_triangle(seg_a, v0, v1, v2);
    let mut best_pair = (seg_a, q_a);
    let mut best_d2 = (seg_a - q_a).length_squared();

    let q_b = closest_point_on_triangle(seg_b, v0, v1, v2);
    let d2_b = (seg_b - q_b).length_squared();
    if d2_b < best_d2 {
        best_d2 = d2_b;
        best_pair = (seg_b, q_b);
    }

    // 3. Compare segment against all three triangle edges.
    for (e0, e1) in [(v0, v1), (v1, v2), (v2, v0)] {
        let (ps, pe) = closest_points_segment_segment(seg_a, seg_b, e0, e1);
        let d2 = (ps - pe).length_squared();
        if d2 < best_d2 {
            best_d2 = d2;
            best_pair = (ps, pe);
        }
    }

    best_pair
}

/// Closest point on triangle `(a, b, c)` to point `p` (Ericson, *Real-Time Collision Detection*).
fn closest_point_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(1e-12);
        return a + ab * v;
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(1e-12);
        return a + ac * w;
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-12);
        return b + (c - b) * w;
    }

    let denom = 1.0 / (va + vb + vc).max(1e-12);
    let v = vb * denom;
    let w = vc * denom;
    a + ab * v + ac * w
}

/// Closest point pair `(c1, c2)` between segments `[p1, q1]` and `[p2, q2]` (Ericson).
fn closest_points_segment_segment(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (Vec3, Vec3) {
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);

    let (s, t) = if a <= 1e-10 && e <= 1e-10 {
        (0.0, 0.0)
    } else if a <= 1e-10 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= 1e-10 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom.abs() > 1e-10 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };

    (p1 + d1 * s, p2 + d2 * t)
}

fn intersect_ray_triangle_double_sided(
    origin: Vec3,
    dir: Vec3,
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
) -> Option<f32> {
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = origin - v0;
    let u = tvec.dot(p) * inv_det;
    if !(-1e-5..=1.0 + 1e-5).contains(&u) {
        return None;
    }
    let q = tvec.cross(e1);
    let v = dir.dot(q) * inv_det;
    if v < -1e-5 || u + v > 1.0 + 1e-5 {
        return None;
    }
    let t = e2.dot(q) * inv_det;
    (t.is_finite() && t >= 0.0).then_some(t)
}

fn ray_aabb_hit_with_normal(
    origin: Vec3,
    dir: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    if origin.x >= bmin.x
        && origin.x <= bmax.x
        && origin.y >= bmin.y
        && origin.y <= bmax.y
        && origin.z >= bmin.z
        && origin.z <= bmax.z
    {
        return (max_t >= 0.0).then_some((0.0, Vec3::Y));
    }
    crate::math::ray_aabb(
        crate::math::Ray3 { origin, dir },
        &crate::math::Aabb3 {
            min: bmin,
            max: bmax,
        },
        max_t,
    )
}

#[inline]
fn is_axis_aligned_positive_scale(mat: Mat4) -> bool {
    let x = mat.x_axis;
    let y = mat.y_axis;
    let z = mat.z_axis;
    x.x > 1e-6
        && y.y > 1e-6
        && z.z > 1e-6
        && x.y.abs() <= 1e-5
        && x.z.abs() <= 1e-5
        && y.x.abs() <= 1e-5
        && y.z.abs() <= 1e-5
        && z.x.abs() <= 1e-5
        && z.y.abs() <= 1e-5
}

#[inline]
fn aabbs_overlap(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    crate::math::aabbs_overlap(a_min, a_max, b_min, b_max)
}

fn transform_aabb_bounds(mat: Mat4, min: Vec3, max: Vec3) -> Option<(Vec3, Vec3)> {
    crate::math::transform_aabb_finite(mat, min, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, HistoryStack};
    use crate::mesh::{Face, PolyMesh, PrimitiveKind};
    use crate::palette::PaletteIndex;
    use crate::scene::{GroupPath, GroupTypeFile, NodeId, OccluderRole, Transform};

    fn make_box_mesh(min: Vec3, max: Vec3) -> PolyMesh {
        let mat = PaletteIndex::new(1).unwrap();
        let vertices = vec![
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(min.x, max.y, max.z),
        ];
        let faces = vec![
            Face {
                vertices: vec![0, 3, 2, 1],
                material: mat,
                uvs: vec![],
            },
            Face {
                vertices: vec![4, 5, 6, 7],
                material: mat,
                uvs: vec![],
            },
            Face {
                vertices: vec![0, 4, 7, 3],
                material: mat,
                uvs: vec![],
            },
            Face {
                vertices: vec![1, 2, 6, 5],
                material: mat,
                uvs: vec![],
            },
            Face {
                vertices: vec![0, 1, 5, 4],
                material: mat,
                uvs: vec![],
            },
            Face {
                vertices: vec![3, 7, 6, 2],
                material: mat,
                uvs: vec![],
            },
        ];
        PolyMesh {
            vertices,
            faces,
            ..Default::default()
        }
    }

    fn make_ramp_mesh(x_half: f32, z_start: f32, z_end: f32, y_top: f32) -> PolyMesh {
        let mat = PaletteIndex::new(1).unwrap();
        // Wedge rising from y=0 at z_start to y=y_top at z_end (with z_end < z_start).
        let vertices = vec![
            Vec3::new(-x_half, 0.0, z_start),
            Vec3::new(x_half, 0.0, z_start),
            Vec3::new(x_half, y_top, z_end),
            Vec3::new(-x_half, y_top, z_end),
            Vec3::new(-x_half, 0.0, z_end),
            Vec3::new(x_half, 0.0, z_end),
        ];
        let faces = vec![
            // Sloped top surface
            Face {
                vertices: vec![0, 1, 2, 3],
                material: mat,
                uvs: vec![],
            },
            // Back vertical wall
            Face {
                vertices: vec![3, 2, 5, 4],
                material: mat,
                uvs: vec![],
            },
            // Bottom
            Face {
                vertices: vec![0, 4, 5, 1],
                material: mat,
                uvs: vec![],
            },
        ];
        PolyMesh {
            vertices,
            faces,
            ..Default::default()
        }
    }

    fn add_mesh_with_ref(
        scene: &mut SceneState,
        history: &mut HistoryStack,
        name: &str,
        mesh: PolyMesh,
        group: &str,
        profile: CollisionProfile,
        role: OccluderRole,
    ) -> NodeId {
        let main_gp = GroupPath::studio_group(group).unwrap();
        let child_gp = main_gp.join("items").unwrap();
        history
            .execute(
                scene,
                Command::CreateStudioGroup {
                    group_path: main_gp,
                    name: group.into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                scene,
                Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: format!("{group}_items"),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::ImportLowPolyMesh {
                        name: name.into(),
                        mesh: Box::new(mesh),
                    }),
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        let mut entry = scene.render_refs[&child_gp].clone();
        entry.collision_profile = profile;
        entry.occluder_role = role;
        history
            .execute(scene, Command::UpsertRenderRef(entry))
            .unwrap();
        nid
    }

    #[test]
    fn mf5c_character_wall_collision_blocks_occluder_and_transparent_divider_but_skips_non_collidable(
    ) {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        // Floor slab: y in [-0.2, 0.0]
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Floor",
            make_box_mesh(Vec3::new(-10.0, -0.2, -10.0), Vec3::new(10.0, 0.0, 10.0)),
            "floor",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );
        // Solid wall at z in [-1.4, -1.0] (marked Occluder)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Wall",
            make_box_mesh(Vec3::new(-4.0, 0.0, -1.4), Vec3::new(4.0, 3.0, -1.0)),
            "wall",
            CollisionProfile::None,
            OccluderRole::Occluder,
        );
        // Non-collidable decorative prop at z in [-0.7, -0.5] (Occludee + CollisionProfile::None)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Curtain",
            make_box_mesh(Vec3::new(-4.0, 0.0, -0.7), Vec3::new(4.0, 2.5, -0.5)),
            "curtain",
            CollisionProfile::None,
            OccluderRole::Occludee,
        );

        let bvh = TwoLevelBvh::build(&scene);
        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.5],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        assert!(ch.grounded);
        assert!(ch.feet_position.y.abs() < 0.03);

        // Walk forward (-Z) for 1.5 seconds: must pass through non-collidable curtain at z=-0.5
        // and stop cleanly in front of the Occluder wall at z=-1.0 + radius (0.30) = -0.70.
        for _ in 0..90 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 1.0,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
        }
        assert!(ch.blocked_by_wall, "wall must block forward movement");
        assert!(
            ch.feet_position.z >= -1.0 + ch.config.radius - 0.03,
            "character penetrated wall: z={}",
            ch.feet_position.z
        );
        assert!(
            ch.feet_position.z < -0.5,
            "character should have passed non-collidable curtain: z={}",
            ch.feet_position.z
        );

        // Diagonal walk against wall must slide smoothly along +X while remaining outside wall.
        let x_before = ch.feet_position.x;
        for _ in 0..30 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 1.0,
                    move_right: 1.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
        }
        assert!(ch.feet_position.x > x_before + 0.5, "should slide along +X");
        assert!(
            ch.feet_position.z >= -1.0 + ch.config.radius - 0.03,
            "must stay outside wall while sliding: z={}",
            ch.feet_position.z
        );
    }

    #[test]
    fn mf5c_character_stair_step_up_climbs_valid_risers_and_blocks_excessive_riser() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        // Base floor
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Floor",
            make_box_mesh(Vec3::new(-5.0, -0.2, -10.0), Vec3::new(5.0, 0.0, 5.0)),
            "floor",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );
        // Step 1: 0.25m high (<= 0.35m step_up_height)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Step1",
            make_box_mesh(Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 0.25, -1.0)),
            "step1",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );
        // Step 2: 0.50m high (+0.25m above Step 1)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Step2",
            make_box_mesh(Vec3::new(-3.0, 0.0, -4.5), Vec3::new(3.0, 0.50, -2.5)),
            "step2",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );
        // Tall defect riser: 1.05m high (+0.55m above Step 2, exceeds 0.35m limit!)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "TooTallStep",
            make_box_mesh(Vec3::new(-3.0, 0.0, -6.5), Vec3::new(3.0, 1.05, -4.5)),
            "too_tall",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );

        let bvh = TwoLevelBvh::build(&scene);
        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.0],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );

        for _ in 0..180 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 1.0,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
        }
        // Must climb onto Step 2 (y ≈ 0.50) and get blocked in front of TooTallStep at z=-4.5!
        assert!(
            (ch.feet_position.y - 0.50).abs() < 0.05,
            "expected character on Step 2 (y=0.50), got y={}",
            ch.feet_position.y
        );
        assert!(
            ch.feet_position.z >= -4.5 + ch.config.radius - 0.05,
            "expected character blocked before TooTallStep (z=-4.5), got z={}",
            ch.feet_position.z
        );
        assert!(ch.blocked_by_wall);
    }

    #[test]
    fn mf5c_character_ramp_slope_traversal_and_jump_gravity_landing() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Floor",
            make_box_mesh(Vec3::new(-6.0, -0.2, -12.0), Vec3::new(6.0, 0.0, 6.0)),
            "floor",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );
        // Walkable ~26.5 deg ramp: rise 1.5m over 3.0m run (z from -1.0 to -4.0)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "GentleRamp",
            make_ramp_mesh(2.5, -1.0, -4.0, 1.5),
            "ramp",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );
        // Flat landing deck at top of ramp (y=1.5, z from -4.0 to -7.0)
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Deck",
            make_box_mesh(Vec3::new(-2.5, 0.0, -7.0), Vec3::new(2.5, 1.5, -4.0)),
            "deck",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );

        let bvh = TwoLevelBvh::build(&scene);
        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.2],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );

        // Walk smoothly up the ramp onto the y=1.5 deck.
        for _ in 0..120 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 1.0,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
        }
        assert!(
            ch.feet_position.y > 1.35 && ch.grounded,
            "expected character atop 1.5m ramp deck, got pos={:?} grounded={}",
            ch.feet_position,
            ch.grounded
        );

        // Trigger jump and verify airborne apex > deck + 1.0m followed by grounded landing.
        let deck_y = ch.feet_position.y;
        let mut max_y = deck_y;
        let mut was_airborne = false;
        for step in 0..100 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 0.0,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: step == 0,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
            if !ch.grounded {
                was_airborne = true;
            }
            max_y = max_y.max(ch.feet_position.y);
        }
        assert!(was_airborne, "jump must leave the ground");
        assert!(
            max_y > deck_y + 1.0,
            "jump apex should exceed 1.0m above deck: deck_y={deck_y}, max_y={max_y}"
        );
        assert!(ch.grounded, "character must land back on deck");
        assert!((ch.feet_position.y - deck_y).abs() < 0.05);
    }

    #[test]
    fn mf5c_character_collides_with_voxel_wall_and_standalone_scene_fallback() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        // Standalone scene with NO render_refs -> auto-collides with all visible 3D geometry.
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "FloorCube".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let floor_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: floor_id,
                    transform: Transform {
                        translation: Vec3::new(0.0, -0.5, 0.0),
                        scale: Vec3::new(10.0, 1.0, 10.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();

        // Add a solid Voxel wall across x=-10..10, y=0..20, z=-12..-10 (at unit_scale 0.1 -> z=-1.2..-1.0)
        history
            .execute(
                &mut scene,
                Command::CreateVoxelVolume {
                    name: "VoxelWall".into(),
                },
            )
            .unwrap();
        let vox_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::FillVoxelBox {
                    node_id: vox_id,
                    min: VoxelCoord::new(-10, 0, -12),
                    max: VoxelCoord::new(10, 20, -11),
                    color: Some(PaletteIndex::new(2).unwrap()),
                    hollow: false,
                },
            )
            .unwrap();

        let bvh = TwoLevelBvh::build(&scene);
        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.5],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        assert!(ch.grounded);

        for _ in 0..90 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 1.0,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
        }
        assert!(ch.blocked_by_wall);
        // Voxel wall spans z=[-1.2, -1.0]; capsule must stop at z >= -1.0 + radius (-0.70)
        assert!(
            ch.feet_position.z >= -1.0 + ch.config.radius - 0.04,
            "character penetrated voxel wall: z={}",
            ch.feet_position.z
        );
    }

    #[test]
    fn virtual_grid_floor_grounds_walkthrough_character_on_empty_scene_when_grid_enabled() {
        let mut scene = SceneState::new();
        scene.environment.show_grid = true;
        let bvh = TwoLevelBvh::build(&scene);

        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [1.5, -2.0],
            1.5,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        assert!(ch.grounded);
        assert!(ch.feet_position.y.abs() < 1e-4);

        // Jump and fall back onto virtual grid floor at y = 0.0
        step_walkthrough_character(
            &mut ch,
            &scene,
            &bvh,
            WalkthroughInput {
                move_forward: 1.0,
                move_right: 0.0,
                sprint: false,
                jump_pressed: true,
                yaw: 0.0,
            },
            1.0 / 60.0,
        );
        assert!(!ch.grounded);
        assert!(ch.feet_position.y > 0.0);

        for _ in 0..120 {
            step_walkthrough_character(
                &mut ch,
                &scene,
                &bvh,
                WalkthroughInput {
                    move_forward: 0.5,
                    move_right: 0.0,
                    sprint: false,
                    jump_pressed: false,
                    yaw: 0.0,
                },
                1.0 / 60.0,
            );
        }
        assert!(ch.grounded, "character should land on virtual grid y = 0.0");
        assert!(ch.feet_position.y.abs() < 1e-4);

        // Disabling grid removes the virtual floor safety net.
        scene.environment.show_grid = false;
        let mut void_ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.0],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        assert!(!void_ch.grounded);
        for _ in 0..60 {
            step_walkthrough_character(
                &mut void_ch,
                &scene,
                &bvh,
                WalkthroughInput::default(),
                1.0 / 60.0,
            );
        }
        assert!(!void_ch.grounded);
        assert!(void_ch.feet_position.y < -0.5);
    }

    #[test]
    fn wt1_telemetry_records_standing_blocking_nodes_headroom_and_void_drop() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let floor_id = add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Floor",
            make_box_mesh(Vec3::new(-5.0, -0.2, -5.0), Vec3::new(5.0, 0.0, 5.0)),
            "floor",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );
        let wall_id = add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Wall",
            make_box_mesh(Vec3::new(-4.0, 0.0, -2.4), Vec3::new(4.0, 3.0, -2.0)),
            "wall",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );
        // Low ceiling slab above a separate standing spot at x=3.0, z=0.0 (below 1.75m capsule height).
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "LowCeiling",
            make_box_mesh(Vec3::new(2.0, 1.50, -1.0), Vec3::new(4.0, 1.70, 1.0)),
            "ceiling",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );

        let bvh = TwoLevelBvh::build(&scene);
        // Verify headroom ray detects the 1.50m ceiling directly overhead when standing on floor.
        let mut under_ch =
            WalkthroughCharacterState::new(Vec3::new(3.0, 0.0, 0.0), 0.0, Default::default());
        step_walkthrough_character(
            &mut under_ch,
            &scene,
            &bvh,
            WalkthroughInput::default(),
            1.0 / 60.0,
        );
        assert_eq!(under_ch.standing_on_node_id, Some(floor_id));
        let headroom = under_ch
            .headroom_clearance_m
            .expect("low ceiling must be detected");
        assert!(
            (headroom - 1.50).abs() < 0.05,
            "expected headroom ~1.50m, got {headroom}"
        );

        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.0],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        assert_eq!(ch.standing_on_node_id, Some(floor_id));
        assert!(ch.ground_slope_deg().abs() < 1.0);

        let report = simulate_walkthrough_move(
            &mut ch,
            &scene,
            &bvh,
            WalkthroughInput {
                move_forward: 1.0,
                move_right: 0.0,
                sprint: false,
                jump_pressed: false,
                yaw: 0.0,
            },
            1.5,
        );
        assert!(report.was_blocked);
        assert_eq!(report.blocked_by_node_id, Some(wall_id));
        assert!(!report.fell_into_void);
        assert!(report.distance_traveled_m > 1.0);

        // Empty scene with grid disabled must flag fell_into_void.
        let mut empty = SceneState::new();
        empty.environment.show_grid = false;
        let empty_bvh = TwoLevelBvh::build(&empty);
        let mut void_ch = spawn_walkthrough_character(
            &empty,
            &empty_bvh,
            [0.0, 0.0],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        let void_report = simulate_walkthrough_move(
            &mut void_ch,
            &empty,
            &empty_bvh,
            WalkthroughInput::default(),
            1.5,
        );
        assert!(void_report.fell_into_void);
        assert_eq!(void_ch.standing_on_node_id, None);
        assert_eq!(void_report.headroom_clearance_m, None);
    }

    #[test]
    fn wt1_waypoint_runner_diagnoses_pass_wall_riser_and_low_ceiling() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "Floor",
            make_box_mesh(Vec3::new(-6.0, -0.2, -12.0), Vec3::new(6.0, 0.0, 6.0)),
            "floor",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );
        // Valid 0.25m step at z in [-3.0, -1.5]
        add_mesh_with_ref(
            &mut scene,
            &mut history,
            "GoodStep",
            make_box_mesh(Vec3::new(-2.0, 0.0, -3.0), Vec3::new(2.0, 0.25, -1.5)),
            "good_step",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );
        // Too-tall riser (+0.55m above GoodStep) at z in [-5.0, -3.0]
        let tall_id = add_mesh_with_ref(
            &mut scene,
            &mut history,
            "TallRiser",
            make_box_mesh(Vec3::new(-2.0, 0.0, -5.0), Vec3::new(2.0, 0.80, -3.0)),
            "tall_riser",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occludee,
        );
        // Low lintel along a separate lane at x=3.5, z in [-3.5, -2.5], y=1.40..1.80
        let lintel_id = add_mesh_with_ref(
            &mut scene,
            &mut history,
            "LowLintel",
            make_box_mesh(Vec3::new(2.5, 1.40, -3.5), Vec3::new(4.5, 1.80, -2.5)),
            "lintel",
            CollisionProfile::StaticTrimesh,
            OccluderRole::Occluder,
        );

        let bvh = TwoLevelBvh::build(&scene);
        let mut ch = spawn_walkthrough_character(
            &scene,
            &bvh,
            [0.0, 0.0],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        let report = run_walkthrough_path(
            &mut ch,
            &scene,
            &bvh,
            &[Vec3::new(0.0, 0.25, -2.2), Vec3::new(0.0, 0.80, -4.2)],
        );
        assert!(!report.passed);
        assert_eq!(report.segments.len(), 2);
        assert!(report.segments[0].passed, "first segment should pass");
        assert!(report.segments[0].max_step_climbed_m > 0.1);
        assert!(!report.segments[1].passed);
        assert!(report.segments[1].riser_exceeds_step_limit);
        assert!(!report.segments[1].headroom_below_capsule);
        assert_eq!(
            report.segments[1].failure_reason.as_deref(),
            Some("riser_exceeds_step_limit")
        );
        assert_eq!(report.segments[1].blocking_node_id, Some(tall_id));
        assert_eq!(
            report.segments[1].blocking_node_name.as_deref(),
            Some("TallRiser")
        );

        // Low headroom lane check.
        let mut ch2 = spawn_walkthrough_character(
            &scene,
            &bvh,
            [3.5, -1.5],
            1.0,
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        let low_report = run_walkthrough_path(&mut ch2, &scene, &bvh, &[Vec3::new(3.5, 0.0, -3.0)]);
        assert!(!low_report.passed);
        assert!(low_report.segments[0].headroom_below_capsule);
        assert_eq!(low_report.segments[0].blocking_node_id, Some(lintel_id));
        assert_eq!(
            low_report.segments[0].blocking_node_name.as_deref(),
            Some("LowLintel")
        );
    }
}
