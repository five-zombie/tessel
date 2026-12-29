use std::collections::BTreeMap;

use glam::Vec3;
use serde_json::{json, Value};
use tessel_core::{
    probe_headroom_clearance, spawn_walkthrough_character, SceneState, TwoLevelBvh,
    WalkthroughCharacterConfig, WalkthroughCharacterState, DEFAULT_CHARACTER_HEIGHT_M,
    DEFAULT_HEADROOM_PROBE_DISTANCE_M,
};

/// Height multiplier applied while crouching (`~1.085 m` for a `1.75 m` standing capsule).
pub const WALKTHROUGH_CROUCH_HEIGHT_RATIO: f32 = 0.62;
/// Minimum allowed walkthrough pitch angle in degrees (prevents gimbal lock).
pub const WALKTHROUGH_MIN_PITCH_DEG: f32 = -85.0;
/// Maximum allowed walkthrough pitch angle in degrees (prevents gimbal lock).
pub const WALKTHROUGH_MAX_PITCH_DEG: f32 = 85.0;
/// Orbit camera distance matching `tessel_render::MIN_CAMERA_DISTANCE` for first-person eye capture.
pub const WALKTHROUGH_EYE_CAMERA_DISTANCE_M: f32 = 0.25;
/// Hard cap on distinct workspace walkthrough sessions retained simultaneously in memory.
pub const MAX_WALKTHROUGH_WORKSPACE_SESSIONS: usize = 64;

/// Per-session read-only walkthrough capsule state & cached BVH (`WT2`, Issue #34).
///
/// Stored outside [`SceneState`] so walkthrough navigation, telemetry, and path validation never
/// mutate scene geometry, never bump `scene.revision`, and remain permitted while
/// `scene.view_renderer.active == true`.
#[derive(Debug, Clone)]
pub struct WalkthroughSessionState {
    pub character: Option<WalkthroughCharacterState>,
    pub pitch_deg: f32,
    pub crouching: bool,
    pub standing_height_m: f32,
    pub standing_eye_height_ratio: f32,
    pub bvh: TwoLevelBvh,
}

impl Default for WalkthroughSessionState {
    fn default() -> Self {
        let def = WalkthroughCharacterConfig::default();
        Self {
            character: None,
            pitch_deg: 0.0,
            crouching: false,
            standing_height_m: DEFAULT_CHARACTER_HEIGHT_M,
            standing_eye_height_ratio: def.eye_height_ratio,
            bvh: TwoLevelBvh::new(),
        }
    }
}

impl WalkthroughSessionState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronizes the cached collider BVH with `scene` and ensures a walkthrough character exists.
    /// Spawns a grounded default capsule at `(0, 0)` when no character has been initialized yet.
    pub fn ensure_character(&mut self, scene: &SceneState) -> &mut WalkthroughCharacterState {
        self.bvh.sync(scene);
        if self.character.is_none() {
            let cfg = WalkthroughCharacterConfig::default();
            let spawned = spawn_walkthrough_character(scene, &self.bvh, [0.0, 0.0], 0.0, 0.0, cfg);
            self.standing_height_m = spawned.config.height;
            self.standing_eye_height_ratio = spawned.config.eye_height_ratio;
            self.crouching = false;
            self.character = Some(spawned);
        }
        self.character.get_or_insert_with(|| {
            WalkthroughCharacterState::new(Vec3::ZERO, 0.0, WalkthroughCharacterConfig::default())
        })
    }

    /// Refreshes overhead headroom clearance and clears stale node IDs if scene nodes changed.
    pub fn refresh_telemetry(&mut self, scene: &SceneState) {
        self.bvh.sync(scene);
        let Some(ch) = self.character.as_mut() else {
            return;
        };
        if let Some(standing) = ch.standing_on_node_id {
            if !scene.nodes.contains_key(&standing) {
                ch.standing_on_node_id = None;
            }
        }
        if let Some(blocker) = ch.blocked_by_node_id {
            if !scene.nodes.contains_key(&blocker) {
                ch.blocked_by_node_id = None;
                ch.blocked_by_wall = false;
            }
        }
        ch.headroom_clearance_m =
            probe_headroom_clearance(ch, scene, &self.bvh, DEFAULT_HEADROOM_PROBE_DISTANCE_M);
    }

    /// Applies crouch or stand-up transition; standing up is blocked if overhead headroom is below
    /// `standing_height_m`.
    pub fn set_crouch(&mut self, scene: &SceneState, crouch: bool) -> bool {
        self.bvh.sync(scene);
        let Some(ch) = self.character.as_mut() else {
            return false;
        };
        if crouch {
            if !self.crouching {
                self.standing_height_m = ch.config.height;
                self.standing_eye_height_ratio = ch.config.eye_height_ratio;
                let min_h = ch.config.radius * 2.0 + 0.05;
                ch.config.height =
                    (self.standing_height_m * WALKTHROUGH_CROUCH_HEIGHT_RATIO).max(min_h);
                ch.config = ch.config.sanitized();
                self.crouching = true;
            }
            return true;
        }
        if self.crouching {
            let needed_height = self.standing_height_m.max(ch.config.radius * 2.0 + 0.05);
            let clearance = probe_headroom_clearance(ch, scene, &self.bvh, needed_height + 0.15);
            if clearance.is_some_and(|h| h + 1e-3 < needed_height) {
                ch.headroom_clearance_m = clearance;
                return false;
            }
            ch.config.height = needed_height;
            ch.config.eye_height_ratio = self.standing_eye_height_ratio;
            ch.config = ch.config.sanitized();
            self.crouching = false;
        }
        true
    }

    /// Computes a first-person eye-level orbit camera `(target, yaw_deg, pitch_deg, distance)`
    /// matching `apply_walkthrough_camera_pose` in `tessel-app`.
    pub fn eye_camera_pose(&self) -> Option<([f32; 3], f32, f32, f32)> {
        let ch = self.character.as_ref()?;
        Some(eye_camera_pose_for(
            ch.eye_position(),
            ch.yaw,
            self.pitch_deg,
        ))
    }

    /// Serializes the active walkthrough capsule telemetry matching Issue #34 (`WT2`).
    pub fn telemetry_json(&self, scene: &SceneState) -> Option<Value> {
        let ch = self.character.as_ref()?;
        let standing_name = ch
            .standing_on_node_id
            .and_then(|id| scene.nodes.get(&id).map(|n| n.name.clone()));
        let blocker_name = ch
            .blocked_by_node_id
            .and_then(|id| scene.nodes.get(&id).map(|n| n.name.clone()));
        let mut out = json!({
            "position": ch.feet_position.to_array(),
            "eye_position": ch.eye_position().to_array(),
            "yaw_deg": ch.yaw.to_degrees(),
            "pitch_deg": self.pitch_deg,
            "velocity": ch.velocity.to_array(),
            "capsule_radius_m": ch.config.radius,
            "capsule_height_m": ch.config.height,
            "step_up_height_m": ch.config.step_up_height,
            "is_grounded": ch.grounded,
            "standing_on_node_id": ch.standing_on_node_id.map(|id| id.0),
            "standing_on_node_name": standing_name,
            "ground_slope_deg": ch.ground_slope_deg(),
            "blocked_by_node_id": ch.blocked_by_node_id.map(|id| id.0),
            "blocked_by_node_name": blocker_name,
            "headroom_clearance_m": ch.headroom_clearance_m,
            "crouching": self.crouching,
            "view_renderer_active": scene.view_renderer.active,
            "active_helper": scene.view_renderer.active_helper,
        });
        crate::translator::sanitize_f32_json_value(&mut out);
        Some(out)
    }
}

/// Computes an `OrbitCamera` pose whose `camera.position()` sits exactly at `eye_pos` looking
/// along `(yaw_rad, pitch_deg)`.
pub fn eye_camera_pose_for(
    eye_pos: Vec3,
    yaw_rad: f32,
    pitch_deg: f32,
) -> ([f32; 3], f32, f32, f32) {
    let clamped_pitch_deg = if pitch_deg.is_finite() {
        pitch_deg.clamp(WALKTHROUGH_MIN_PITCH_DEG, WALKTHROUGH_MAX_PITCH_DEG)
    } else {
        0.0
    };
    let safe_yaw = if yaw_rad.is_finite() { yaw_rad } else { 0.0 };
    let pitch_rad = clamped_pitch_deg.to_radians();
    let cos_p = pitch_rad.cos();
    let dist = WALKTHROUGH_EYE_CAMERA_DISTANCE_M;
    let offset = Vec3::new(
        dist * cos_p * safe_yaw.sin(),
        dist * pitch_rad.sin(),
        dist * cos_p * safe_yaw.cos(),
    );
    let safe_eye = if eye_pos.is_finite() {
        eye_pos
    } else {
        Vec3::ZERO
    };
    let target = safe_eye - offset;
    (
        target.to_array(),
        safe_yaw.to_degrees(),
        clamped_pitch_deg,
        dist,
    )
}

/// Workspace-isolated in-memory store holding per-session [`WalkthroughSessionState`]s (`WT2`).
#[derive(Debug, Default)]
pub struct WalkthroughSessionStore {
    default_session: WalkthroughSessionState,
    workspace_sessions: BTreeMap<String, WalkthroughSessionState>,
}

impl WalkthroughSessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, owner_workspace_id: Option<&str>) -> Option<&WalkthroughSessionState> {
        match owner_workspace_id {
            None => Some(&self.default_session),
            Some(ws_id) => self.workspace_sessions.get(ws_id),
        }
    }

    pub fn get_or_default_mut(
        &mut self,
        owner_workspace_id: Option<&str>,
    ) -> &mut WalkthroughSessionState {
        match owner_workspace_id {
            None => &mut self.default_session,
            Some(ws_id) => {
                if !self.workspace_sessions.contains_key(ws_id)
                    && self.workspace_sessions.len() >= MAX_WALKTHROUGH_WORKSPACE_SESSIONS
                {
                    if let Some(oldest_key) = self.workspace_sessions.keys().next().cloned() {
                        self.workspace_sessions.remove(&oldest_key);
                    }
                }
                self.workspace_sessions
                    .entry(ws_id.to_string())
                    .or_default()
            }
        }
    }

    pub fn purge_owner(&mut self, owner_workspace_id: &str) {
        self.workspace_sessions.remove(owner_workspace_id);
    }

    /// Returns optional walkthrough summary JSON for `tessel://scene/summary` whenever a
    /// walkthrough character has been initialized in the active session.
    pub fn summary_json(
        &self,
        owner_workspace_id: Option<&str>,
        scene: &SceneState,
    ) -> Option<Value> {
        self.get(owner_workspace_id)
            .and_then(|s| s.telemetry_json(scene))
    }
}
