use glam::{Mat4, Vec3, Vec4};

use crate::vertex::CameraUniform;

/// Frustum-framing diagnostics for an axis-aligned world bounding box against an [`OrbitCamera`].
#[derive(Debug, Clone, PartialEq)]
pub struct CameraFramingReport {
    pub fully_in_frustum: bool,
    pub any_in_frustum: bool,
    pub clipped_sides: Vec<&'static str>,
    pub screen_coverage_x: f32,
    pub screen_coverage_y: f32,
    pub recommended_distance: f32,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

const MIN_PITCH: f32 = -1.52;
const MAX_PITCH: f32 = 1.52;
/// Minimum orbit camera distance from `target` (meters).
pub const MIN_CAMERA_DISTANCE: f32 = 0.25;
/// Maximum orbit camera distance from `target` (meters) for large-scale scenes.
pub const MAX_CAMERA_DISTANCE: f32 = 1000.0;
/// Default half-extent (meters) for bounded panning when the scene has no geometry.
pub const DEFAULT_PAN_BOUND_EXTENT: f32 = 150.0;
const MAX_PAN_DELTA_PX: f32 = 120.0;
const MIN_PAN_VIEWPORT_HEIGHT_PX: f32 = 64.0;
const MAX_WORLD_PAN_EXTENT: f32 = 2000.0;
const MIN_EFFECTIVE_FAR: f32 = 200.0;
const MAX_EFFECTIVE_FAR: f32 = 5000.0;

/// Axis constraint for bounded 3D camera panning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanAxisLock {
    /// Screen-plane pan (`right` + `up`) clamped inside [`PanBounds`].
    #[default]
    Free,
    /// Horizontal XZ plane pan (`Y` locked constant) aligned to camera yaw.
    Horizontal,
    /// Vertical world `Y` axis pan (`X` and `Z` locked constant).
    Vertical,
}

/// World-space AABB limits for clamping [`OrbitCamera::target`] during bounded panning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanBounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for PanBounds {
    fn default() -> Self {
        Self {
            min: Vec3::splat(-DEFAULT_PAN_BOUND_EXTENT),
            max: Vec3::splat(DEFAULT_PAN_BOUND_EXTENT),
        }
    }
}

impl PanBounds {
    /// Creates normalized finite pan bounds, falling back to `[-150, +150]` m on non-finite input.
    pub fn new(min: Vec3, max: Vec3) -> Self {
        if !min.is_finite() || !max.is_finite() {
            return Self::default();
        }
        let lo = min.min(max).clamp(
            Vec3::splat(-MAX_WORLD_PAN_EXTENT),
            Vec3::splat(MAX_WORLD_PAN_EXTENT),
        );
        let hi = min.max(max).clamp(
            Vec3::splat(-MAX_WORLD_PAN_EXTENT),
            Vec3::splat(MAX_WORLD_PAN_EXTENT),
        );
        Self { min: lo, max: hi }
    }

    /// Derives safe pan bounds from optional scene world AABB `(bmin, bmax)` plus an adaptive margin.
    /// Falls back to `[-150, +150]` m when the scene is empty or bounds are non-finite.
    pub fn from_scene_bounds(scene_bounds: Option<(Vec3, Vec3)>) -> Self {
        let Some((bmin, bmax)) = scene_bounds.filter(|(a, b)| a.is_finite() && b.is_finite())
        else {
            return Self::default();
        };
        let lo = bmin.min(bmax);
        let hi = bmin.max(bmax);
        let extent = hi - lo;
        let margin = (extent * 0.25).max(Vec3::splat(4.0)).min(Vec3::splat(50.0));
        Self::new(lo - margin, hi + margin)
    }

    /// Clamps a world-space point into `[self.min, self.max]`.
    pub fn clamp_point(&self, point: Vec3) -> Vec3 {
        let lo = self.min.min(self.max);
        let hi = self.min.max(self.max);
        point.clamp(lo, hi)
    }

    /// Returns `true` when `point` touches or exceeds any face of this AABB within `epsilon` meters.
    pub fn is_at_boundary(&self, point: Vec3, epsilon: f32) -> bool {
        if !point.is_finite() || !epsilon.is_finite() {
            return false;
        }
        let eps = epsilon.max(0.0);
        let lo = self.min.min(self.max);
        let hi = self.min.max(self.max);
        point.x <= lo.x + eps
            || point.x >= hi.x - eps
            || point.y <= lo.y + eps
            || point.y >= hi.y - eps
            || point.z <= lo.z + eps
            || point.z >= hi.z - eps
    }
}

/// Inner offset (meters, normalized to default `GIZMO_AXIS_LEN = 0.85`) of Move gizmo planar handles.
pub const GIZMO_PLANE_MIN: f32 = 0.20;
/// Outer offset (meters, normalized to default `GIZMO_AXIS_LEN = 0.85`) of Move gizmo planar handles.
pub const GIZMO_PLANE_MAX: f32 = 0.44;
/// Target fraction of visible viewport height occupied by a single gizmo axis (`~0.85m` at `d = 9m`, `fov = 45°`).
pub const GIZMO_SCREEN_HEIGHT_FRACTION: f32 = 0.114;
/// Minimum world-space gizmo axis length (meters) so gizmos never collapse when zoomed very close.
pub const MIN_GIZMO_WORLD_AXIS_LEN: f32 = 0.08;
/// Maximum world-space gizmo axis length (meters) for large-scale scenes (`MAX_CAMERA_DISTANCE = 1000m`).
pub const MAX_GIZMO_WORLD_AXIS_LEN: f32 = 250.0;

/// Computes a world-space gizmo axis length at `world_origin` so Move & Scale gizmos maintain
/// a constant visual size on screen across both Perspective and Orthographic cameras (`G1`).
pub fn gizmo_world_axis_len(camera: &OrbitCamera, world_origin: Vec3) -> f32 {
    let safe_fov = if camera.fov_y_radians.is_finite() {
        camera.fov_y_radians.clamp(0.05, 2.8)
    } else {
        OrbitCamera::DEFAULT_FOV_Y_RADIANS
    };
    let tan_half_fov = (safe_fov * 0.5).tan();
    let world_height = if camera.orthographic {
        2.0 * (camera.safe_distance() * tan_half_fov).max(0.05)
    } else {
        let eff_dist = if world_origin.is_finite() {
            let cam_pos = camera.position();
            let forward = (camera.target - cam_pos).normalize_or_zero();
            let depth = (world_origin - cam_pos).dot(forward);
            if depth.is_finite() && depth > 0.05 {
                depth
            } else {
                let euclid = (world_origin - cam_pos).length();
                if euclid.is_finite() && euclid > 0.05 {
                    euclid
                } else {
                    camera.safe_distance()
                }
            }
        } else {
            camera.safe_distance()
        };
        2.0 * eff_dist * tan_half_fov
    };
    let len = world_height * GIZMO_SCREEN_HEIGHT_FRACTION;
    if len.is_finite() {
        len.clamp(MIN_GIZMO_WORLD_AXIS_LEN, MAX_GIZMO_WORLD_AXIS_LEN)
    } else {
        0.85
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoAxis {
    X,
    Y,
    Z,
    XY,
    XZ,
    YZ,
}

impl GizmoAxis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];
    pub const PLANES: [Self; 3] = [Self::XY, Self::XZ, Self::YZ];

    pub const fn is_plane(self) -> bool {
        matches!(self, Self::XY | Self::XZ | Self::YZ)
    }

    pub const fn dir(self) -> Vec3 {
        match self {
            Self::X | Self::YZ => Vec3::X,
            Self::Y | Self::XZ => Vec3::Y,
            Self::Z | Self::XY => Vec3::Z,
        }
    }

    /// Returns `(normal, axis_u, axis_v)` for planar handles (`XY`/`XZ`/`YZ`), or `None` for single axes.
    pub const fn plane_basis(self) -> Option<(Vec3, Vec3, Vec3)> {
        match self {
            Self::XY => Some((Vec3::Z, Vec3::X, Vec3::Y)),
            Self::XZ => Some((Vec3::Y, Vec3::X, Vec3::Z)),
            Self::YZ => Some((Vec3::X, Vec3::Y, Vec3::Z)),
            Self::X | Self::Y | Self::Z => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraPreset {
    Iso,
    Front,
    Back,
    Right,
    Left,
    Top,
}

/// Right-Handed Y-Up orbit camera for 3D viewport navigation.
#[derive(Debug, Clone, Copy)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub fov_y_radians: f32,
    pub near: f32,
    pub far: f32,
    pub orthographic: bool,
}

impl OrbitCamera {
    /// Default vertical field of view (`45°` in radians).
    pub const DEFAULT_FOV_Y_RADIANS: f32 = std::f32::consts::FRAC_PI_4;

    pub fn new() -> Self {
        Self {
            target: Vec3::new(0.0, 0.8, 0.0),
            yaw: 0.72,
            pitch: 0.45,
            distance: 9.0,
            fov_y_radians: Self::DEFAULT_FOV_Y_RADIANS,
            near: 0.05,
            far: 200.0,
            orthographic: false,
        }
    }

    /// Default pose for the interactive Scene Camera / Projector gizmo.
    pub fn default_showcase() -> Self {
        let mut cam = Self::new();
        cam.yaw = -0.65;
        cam.pitch = 0.28;
        cam.distance = 4.2;
        cam
    }

    pub fn set_orthographic(&mut self, orthographic: bool) {
        self.orthographic = orthographic;
    }

    pub fn set_telephoto(&mut self) {
        self.orthographic = false;
        self.fov_y_radians = 22.0_f32.to_radians();
    }

    /// Sets vertical FOV in degrees, clamping finite values into `15.0..=110.0`.
    pub fn set_fov_degrees(&mut self, fov_deg: f32) {
        if !fov_deg.is_finite() {
            return;
        }
        self.fov_y_radians = fov_deg.clamp(15.0, 110.0).to_radians();
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn safe_distance(&self) -> f32 {
        if self.distance.is_finite() {
            self.distance
                .clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE)
        } else {
            9.0
        }
    }

    pub fn position(&self) -> Vec3 {
        let dist = self.safe_distance();
        let cos_p = self.pitch.cos();
        let offset = Vec3::new(
            dist * cos_p * self.yaw.sin(),
            dist * self.pitch.sin(),
            dist * cos_p * self.yaw.cos(),
        );
        self.target + offset
    }

    pub fn orbit(&mut self, delta_x: f32, delta_y: f32) {
        if !delta_x.is_finite() || !delta_y.is_finite() {
            return;
        }
        self.yaw -= delta_x * 0.008;
        self.pitch = (self.pitch + delta_y * 0.008).clamp(MIN_PITCH, MAX_PITCH);
    }

    pub fn pan(&mut self, delta_x: f32, delta_y: f32) {
        if !delta_x.is_finite() || !delta_y.is_finite() {
            return;
        }
        let forward = (self.target - self.position()).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        let scale = self.safe_distance() * 0.0018;
        self.target += (-right * delta_x + up * delta_y) * scale;
    }

    /// Pans `self.target` with 1:1 FOV/viewport-height-calibrated sensitivity, per-frame delta
    /// spike clamping, optional axis locking ([`PanAxisLock`]), and AABB clamping ([`PanBounds`]).
    pub fn pan_bounded(
        &mut self,
        delta_x: f32,
        delta_y: f32,
        viewport_height_px: f32,
        bounds: PanBounds,
        axis_lock: PanAxisLock,
    ) {
        if !delta_x.is_finite() || !delta_y.is_finite() || !viewport_height_px.is_finite() {
            return;
        }
        if delta_x == 0.0 && delta_y == 0.0 {
            return;
        }
        let dx = delta_x.clamp(-MAX_PAN_DELTA_PX, MAX_PAN_DELTA_PX);
        let dy = delta_y.clamp(-MAX_PAN_DELTA_PX, MAX_PAN_DELTA_PX);
        let safe_h = viewport_height_px.max(MIN_PAN_VIEWPORT_HEIGHT_PX);
        let safe_fov = if self.fov_y_radians.is_finite() {
            self.fov_y_radians.clamp(0.05, 2.8)
        } else {
            Self::DEFAULT_FOV_Y_RADIANS
        };
        let world_height = 2.0 * self.safe_distance() * (safe_fov * 0.5).tan();
        let scale = world_height / safe_h;
        if !scale.is_finite() {
            return;
        }

        let delta_world = match axis_lock {
            PanAxisLock::Free => {
                let forward = (self.target - self.position()).normalize_or_zero();
                let mut right = forward.cross(Vec3::Y);
                if right.length_squared() < 1e-6 {
                    right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
                }
                let right = right.normalize_or_zero();
                let up = right.cross(forward).normalize_or_zero();
                (-right * dx + up * dy) * scale
            }
            PanAxisLock::Horizontal => {
                let horiz_forward =
                    Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos()).normalize_or_zero();
                let horiz_right =
                    Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin()).normalize_or_zero();
                (-horiz_right * dx + horiz_forward * dy) * scale
            }
            PanAxisLock::Vertical => Vec3::new(0.0, dy * scale, 0.0),
        };

        let next_target = bounds.clamp_point(self.target + delta_world);
        if next_target.is_finite() {
            self.target = next_target;
        }
    }

    /// Walks the camera target horizontally across the XZ plane (`Y` stays constant)
    /// relative to the current `yaw`, scaled proportionally to `safe_distance()`.
    pub fn walk(&mut self, forward_delta: f32, right_delta: f32) {
        if !forward_delta.is_finite() || !right_delta.is_finite() {
            return;
        }
        let forward = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos()).normalize_or_zero();
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin()).normalize_or_zero();
        let scale = self.safe_distance().max(1.0);
        self.target += (forward * forward_delta + right * right_delta) * scale;
    }

    /// Free-cam 3D noclip walkthrough (`§5.1`): translates `self.target` in world meters along
    /// camera-aligned horizontal `forward` / `right` and vertical world `+Y` (`Q`/`E`) without
    /// collision clamping, allowing creators to fly through walls and inspect internal joints.
    pub fn walk_noclip(&mut self, forward_m: f32, right_m: f32, up_m: f32) {
        if !forward_m.is_finite() || !right_m.is_finite() || !up_m.is_finite() {
            return;
        }
        let forward = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos()).normalize_or_zero();
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin()).normalize_or_zero();
        let next = self.target + forward * forward_m + right * right_m + Vec3::Y * up_m;
        if next.is_finite() {
            self.target = next;
        }
    }

    pub fn zoom(&mut self, scroll_delta: f32) {
        if !scroll_delta.is_finite() {
            return;
        }
        let factor = (1.0 - scroll_delta * 0.0015).clamp(0.7, 1.3);
        self.distance =
            (self.safe_distance() * factor).clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE);
    }

    pub fn zoom_step(&mut self, multiplier: f32) {
        if !multiplier.is_finite() || multiplier <= 0.0 {
            return;
        }
        self.distance =
            (self.safe_distance() * multiplier).clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE);
    }

    /// Sets orbit distance directly, clamping finite values into `[MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE]`.
    pub fn set_distance(&mut self, distance: f32) {
        if !distance.is_finite() {
            return;
        }
        self.distance = distance.clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE);
    }

    /// Computes adaptive `(near, far)` clip planes scaled to `self.distance` so large scenes
    /// never clip past `far` while preserving `Depth32Float` precision (`far / near` stays bounded).
    pub fn effective_clip_planes(&self) -> (f32, f32) {
        let dist = if self.distance.is_finite() {
            self.distance
                .clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE)
        } else {
            9.0
        };
        let base_far = if self.far.is_finite() {
            self.far.max(50.0)
        } else {
            MIN_EFFECTIVE_FAR
        };
        let eff_far = base_far
            .max(dist * 3.5 + 100.0)
            .clamp(MIN_EFFECTIVE_FAR, MAX_EFFECTIVE_FAR);
        let base_near = if self.near.is_finite() {
            self.near.max(0.01)
        } else {
            0.05
        };
        let eff_near = base_near.max(dist * 0.001).min(eff_far * 0.01);
        (eff_near, eff_far)
    }

    pub fn set_preset(&mut self, preset: CameraPreset) {
        match preset {
            CameraPreset::Iso => {
                self.yaw = 0.72;
                self.pitch = 0.45;
            }
            CameraPreset::Front => {
                self.yaw = 0.0;
                self.pitch = 0.05;
            }
            CameraPreset::Back => {
                self.yaw = std::f32::consts::PI;
                self.pitch = 0.05;
            }
            CameraPreset::Right => {
                self.yaw = std::f32::consts::FRAC_PI_2;
                self.pitch = 0.05;
            }
            CameraPreset::Left => {
                self.yaw = -std::f32::consts::FRAC_PI_2;
                self.pitch = 0.05;
            }
            CameraPreset::Top => {
                self.yaw = 0.0;
                self.pitch = MAX_PITCH;
            }
        }
    }

    /// Computes separate right-handed `(view, projection)` matrices (`z in [0, 1]`).
    pub fn view_and_projection(&self, aspect: f32) -> (Mat4, Mat4) {
        let safe_aspect = if aspect.is_finite() {
            aspect.clamp(0.01, 100.0)
        } else {
            1.0
        };
        let safe_fov = if self.fov_y_radians.is_finite() {
            self.fov_y_radians.clamp(0.05, 2.8)
        } else {
            Self::DEFAULT_FOV_Y_RADIANS
        };
        let dist = self.safe_distance();
        let (eff_near, eff_far) = self.effective_clip_planes();
        let view = Mat4::look_at_rh(self.position(), self.target, Vec3::Y);
        let proj = if self.orthographic {
            let half_h = (dist * (safe_fov * 0.5).tan()).max(0.05);
            let half_w = half_h * safe_aspect;
            Mat4::orthographic_rh(-half_w, half_w, -half_h, half_h, -eff_far * 0.5, eff_far)
        } else {
            Mat4::perspective_rh(safe_fov, safe_aspect, eff_near, eff_far)
        };
        (view, proj)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let (view, proj) = self.view_and_projection(aspect);
        proj * view
    }

    pub fn to_uniform(
        &self,
        aspect: f32,
        light_azimuth: f32,
        light_elevation: f32,
    ) -> CameraUniform {
        let vp = self.view_proj(aspect);
        let inv_vp = vp.inverse();
        let pos = self.position();
        let safe_az = if light_azimuth.is_finite() {
            light_azimuth
        } else {
            0.72
        };
        let safe_el = if light_elevation.is_finite() {
            light_elevation
        } else {
            0.92
        };
        let cos_e = safe_el.cos();
        let light_dir = Vec3::new(cos_e * safe_az.sin(), safe_el.sin(), cos_e * safe_az.cos())
            .normalize_or_zero();
        CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            inv_view_proj: inv_vp.to_cols_array_2d(),
            camera_pos: [pos.x, pos.y, pos.z, 1.0],
            light_dir: [light_dir.x, light_dir.y, light_dir.z, 0.0],
            section_plane: [0.0, 0.0, 0.0, 0.0],
        }
    }

    /// Computes a world-space picking ray `(origin, direction)` from normalized screen coords
    /// `uv` in `[0.0, 1.0]` (top-left origin).
    pub fn screen_ray(&self, uv: [f32; 2], aspect: f32) -> (Vec3, Vec3) {
        let ndc_x = uv[0] * 2.0 - 1.0;
        let ndc_y = 1.0 - uv[1] * 2.0;
        let inv_vp = self.view_proj(aspect).inverse();
        let near = inv_vp.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv_vp.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize_or_zero())
    }

    /// Evaluates whether the world-space AABB `[bmin, bmax]` fits inside this camera's frustum,
    /// returning which edges clip, estimated viewport coverage, and a recommended orbit distance.
    pub fn evaluate_bounds_framing(
        &self,
        bmin: Vec3,
        bmax: Vec3,
        aspect: f32,
    ) -> Option<CameraFramingReport> {
        if !bmin.is_finite() || !bmax.is_finite() {
            return None;
        }
        let safe_aspect = if aspect.is_finite() {
            aspect.clamp(0.01, 100.0)
        } else {
            1.0
        };
        let safe_fov = if self.fov_y_radians.is_finite() {
            self.fov_y_radians.clamp(0.05, 2.8)
        } else {
            Self::DEFAULT_FOV_Y_RADIANS
        };
        let vp = self.view_proj(safe_aspect);
        let r0 = vp.row(0);
        let r1 = vp.row(1);
        let r2 = vp.row(2);
        let r3 = vp.row(3);
        // Frustum planes in clip space (RH wgpu depth z in [0, 1]): plane · P >= 0 is inside.
        let planes = [
            ("left", r3 + r0),
            ("right", r3 - r0),
            ("bottom", r3 + r1),
            ("top", r3 - r1),
            ("near", r2),
            ("far", r3 - r2),
        ];

        let mut separated = false;
        let mut clipped_sides = Vec::new();
        for (name, p) in planes {
            let p_vert = Vec4::new(
                if p.x >= 0.0 { bmax.x } else { bmin.x },
                if p.y >= 0.0 { bmax.y } else { bmin.y },
                if p.z >= 0.0 { bmax.z } else { bmin.z },
                1.0,
            );
            let n_vert = Vec4::new(
                if p.x >= 0.0 { bmin.x } else { bmax.x },
                if p.y >= 0.0 { bmin.y } else { bmax.y },
                if p.z >= 0.0 { bmin.z } else { bmax.z },
                1.0,
            );
            if p.dot(p_vert) < 0.0 {
                separated = true;
            }
            if p.dot(n_vert) < 0.0 {
                clipped_sides.push(name);
            }
        }

        let cam_pos = self.position();
        let cam_inside_box = !self.orthographic
            && cam_pos.x >= bmin.x
            && cam_pos.x <= bmax.x
            && cam_pos.y >= bmin.y
            && cam_pos.y <= bmax.y
            && cam_pos.z >= bmin.z
            && cam_pos.z <= bmax.z;

        let (cov_x, cov_y) = if separated {
            (0.0, 0.0)
        } else if cam_inside_box {
            (1.0, 1.0)
        } else {
            let corners = [
                Vec3::new(bmin.x, bmin.y, bmin.z),
                Vec3::new(bmax.x, bmin.y, bmin.z),
                Vec3::new(bmin.x, bmax.y, bmin.z),
                Vec3::new(bmax.x, bmax.y, bmin.z),
                Vec3::new(bmin.x, bmin.y, bmax.z),
                Vec3::new(bmax.x, bmin.y, bmax.z),
                Vec3::new(bmin.x, bmax.y, bmax.z),
                Vec3::new(bmax.x, bmax.y, bmax.z),
            ];
            let clip_pts: [Vec4; 8] = corners.map(|pt| vp * Vec4::new(pt.x, pt.y, pt.z, 1.0));
            let in_front = |c: Vec4| -> bool {
                c.is_finite() && c.z >= 0.0 && (self.orthographic || c.w > 1e-6)
            };

            let mut min_ndc_x = f32::INFINITY;
            let mut max_ndc_x = f32::NEG_INFINITY;
            let mut min_ndc_y = f32::INFINITY;
            let mut max_ndc_y = f32::NEG_INFINITY;
            let mut record = |c: Vec4| {
                let inv_w = if self.orthographic {
                    1.0
                } else if c.w > 1e-6 {
                    1.0 / c.w
                } else {
                    return;
                };
                let nx = c.x * inv_w;
                let ny = c.y * inv_w;
                if nx.is_finite() && ny.is_finite() {
                    min_ndc_x = min_ndc_x.min(nx);
                    max_ndc_x = max_ndc_x.max(nx);
                    min_ndc_y = min_ndc_y.min(ny);
                    max_ndc_y = max_ndc_y.max(ny);
                }
            };

            for c in clip_pts {
                if in_front(c) {
                    record(c);
                }
            }

            // Clip the 12 AABB edges against the near plane (c.z >= 0) so boxes crossing the near
            // plane still produce accurate screen coverage.
            const EDGES: [(usize, usize); 12] = [
                (0, 1),
                (2, 3),
                (4, 5),
                (6, 7),
                (0, 2),
                (1, 3),
                (4, 6),
                (5, 7),
                (0, 4),
                (1, 5),
                (2, 6),
                (3, 7),
            ];
            for (i0, i1) in EDGES {
                let c0 = clip_pts[i0];
                let c1 = clip_pts[i1];
                let f0 = in_front(c0);
                let f1 = in_front(c1);
                if f0 != f1 {
                    let denom = c0.z - c1.z;
                    if denom.abs() > 1e-7 {
                        let t = (c0.z / denom).clamp(0.0, 1.0);
                        let ci = c0.lerp(c1, t);
                        if self.orthographic || ci.w > 1e-6 {
                            record(ci);
                        }
                    }
                }
            }

            let cx = if min_ndc_x.is_finite() && max_ndc_x.is_finite() {
                ((max_ndc_x.min(1.0) - min_ndc_x.max(-1.0)).max(0.0) * 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cy = if min_ndc_y.is_finite() && max_ndc_y.is_finite() {
                ((max_ndc_y.min(1.0) - min_ndc_y.max(-1.0)).max(0.0) * 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (cx, cy)
        };

        let half_ext = (bmax - bmin) * 0.5;
        let radius = half_ext.length().max(0.1);
        let half_fov_y = safe_fov * 0.5;
        let half_fov_x = (half_fov_y.tan() * safe_aspect).atan();
        let min_half_fov = half_fov_y.min(half_fov_x).max(0.05);
        let rec_dist = if self.orthographic {
            let eff_tan = (half_fov_y.tan() * safe_aspect.min(1.0)).max(0.05);
            (radius / eff_tan) * 1.15
        } else {
            (radius / min_half_fov.sin().max(0.05)) * 1.15
        }
        .clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE);

        Some(CameraFramingReport {
            fully_in_frustum: !separated && clipped_sides.is_empty(),
            any_in_frustum: !separated,
            clipped_sides,
            screen_coverage_x: cov_x,
            screen_coverage_y: cov_y,
            recommended_distance: rec_dist,
            bounds_min: bmin.to_array(),
            bounds_max: bmax.to_array(),
        })
    }
}

/// Closest parameter `s` along line `(line_origin + s * line_dir)` to ray `(ray_origin + t * ray_dir)`.
pub fn closest_point_on_axis(
    ray_origin: Vec3,
    ray_dir: Vec3,
    line_origin: Vec3,
    line_dir: Vec3,
) -> Option<(f32, f32)> {
    let w0 = line_origin - ray_origin;
    let a = line_dir.dot(line_dir);
    let b = line_dir.dot(ray_dir);
    let c = ray_dir.dot(ray_dir);
    let d = line_dir.dot(w0);
    let e = ray_dir.dot(w0);
    let denom = a * c - b * b;
    if denom.abs() < 1e-4 {
        return None;
    }
    let s = (b * e - c * d) / denom;
    let t = (a * e - b * d) / denom;
    if t < 0.0 {
        return None;
    }
    let p_line = line_origin + line_dir * s;
    let p_ray = ray_origin + ray_dir * t;
    Some((s, (p_line - p_ray).length()))
}

/// Intersects ray `(ray_origin + t * ray_dir)` with plane `(plane_origin, plane_normal)`.
/// Returns the world-space intersection point when `t >= 0.0` and the ray is not grazing-parallel.
pub fn intersect_ray_plane(
    ray_origin: Vec3,
    ray_dir: Vec3,
    plane_origin: Vec3,
    plane_normal: Vec3,
) -> Option<Vec3> {
    if !ray_origin.is_finite()
        || !ray_dir.is_finite()
        || !plane_origin.is_finite()
        || !plane_normal.is_finite()
    {
        return None;
    }
    let denom = ray_dir.dot(plane_normal);
    if denom.abs() < 1e-3 {
        return None;
    }
    let t = (plane_origin - ray_origin).dot(plane_normal) / denom;
    if !t.is_finite() || t < 0.0 {
        return None;
    }
    let hit = ray_origin + ray_dir * t;
    hit.is_finite().then_some(hit)
}

/// Picks the closest Move gizmo handle (`XY`/`XZ`/`YZ` planar square or `X`/`Y`/`Z` axis shaft)
/// at `gizmo_origin`.
pub fn pick_move_gizmo(
    ray_origin: Vec3,
    ray_dir: Vec3,
    gizmo_origin: Vec3,
    axis_len: f32,
    hit_radius: f32,
) -> Option<GizmoAxis> {
    let scale = (axis_len / 0.85).max(0.05);
    let p_min = GIZMO_PLANE_MIN * scale;
    let p_max = GIZMO_PLANE_MAX * scale;

    let mut best_plane: Option<(GizmoAxis, f32)> = None;
    for plane in GizmoAxis::PLANES {
        let Some((normal, axis_u, axis_v)) = plane.plane_basis() else {
            continue;
        };
        let Some(hit) = intersect_ray_plane(ray_origin, ray_dir, gizmo_origin, normal) else {
            continue;
        };
        let rel = hit - gizmo_origin;
        let u = rel.dot(axis_u);
        let v = rel.dot(axis_v);
        if (p_min..=p_max).contains(&u) && (p_min..=p_max).contains(&v) {
            let t = (hit - ray_origin).dot(ray_dir);
            if t >= 0.0 && best_plane.is_none_or(|(_, best_t)| t < best_t) {
                best_plane = Some((plane, t));
            }
        }
    }
    if let Some((plane, _)) = best_plane {
        return Some(plane);
    }

    let mut best: Option<(GizmoAxis, f32)> = None;
    for axis in GizmoAxis::ALL {
        let Some((s, dist)) = closest_point_on_axis(ray_origin, ray_dir, gizmo_origin, axis.dir())
        else {
            continue;
        };
        if s >= 0.05 * scale
            && s <= axis_len + 0.12 * scale
            && dist <= hit_radius
            && best.is_none_or(|(_, best_d)| dist < best_d)
        {
            best = Some((axis, dist));
        }
    }
    best.map(|(a, _)| a)
}

/// Active 3D transform gizmo mode for the selected scene node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransformGizmoMode {
    #[default]
    Move,
    Rotate,
    Scale,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_matrices_are_finite_and_invertible() {
        let mut cam = OrbitCamera::new();
        cam.orbit(40.0, -25.0);
        cam.pan(12.0, 8.0);
        cam.zoom(120.0);

        let vp = cam.view_proj(16.0 / 9.0);
        assert!(vp.is_finite());
        assert!(vp.inverse().is_finite());
        assert!(cam.distance >= MIN_CAMERA_DISTANCE && cam.distance <= MAX_CAMERA_DISTANCE);

        cam.set_orthographic(true);
        let ortho_vp = cam.view_proj(16.0 / 9.0);
        assert!(ortho_vp.is_finite());
        assert!(ortho_vp.inverse().is_finite());

        cam.set_telephoto();
        assert!(!cam.orthographic);
        assert!((cam.fov_y_radians.to_degrees() - 22.0).abs() < 1e-4);
        assert!(cam.view_proj(16.0 / 9.0).is_finite());
    }

    #[test]
    fn adaptive_clip_planes_scale_for_large_distance_and_reject_non_finite() {
        let mut cam = OrbitCamera::new();
        let (near_small, far_small) = cam.effective_clip_planes();
        assert!((near_small - 0.05).abs() < 1e-6);
        assert!((far_small - 200.0).abs() < 1e-6);

        cam.set_distance(500.0);
        assert!((cam.distance - 500.0).abs() < 1e-4);
        let (near_large, far_large) = cam.effective_clip_planes();
        assert!(far_large > 1500.0 && far_large <= MAX_EFFECTIVE_FAR);
        assert!(near_large >= 0.45 && far_large / near_large <= 5000.0);
        let vp = cam.view_proj(16.0 / 9.0);
        assert!(vp.is_finite() && vp.inverse().is_finite());

        // Non-finite zoom / orbit / pan / set_distance must not poison camera state.
        let before = (cam.yaw, cam.pitch, cam.distance, cam.target);
        cam.zoom(f32::NAN);
        cam.zoom_step(f32::INFINITY);
        cam.zoom_step(-2.0);
        cam.orbit(f32::NAN, 1.0);
        cam.pan(1.0, f32::INFINITY);
        cam.set_distance(f32::NAN);
        assert_eq!((cam.yaw, cam.pitch, cam.distance, cam.target), before);

        // to_uniform sanitizes non-finite light angles and default_showcase / set_fov_degrees work.
        let u = cam.to_uniform(16.0 / 9.0, f32::NAN, f32::INFINITY);
        assert!(u.light_dir.iter().all(|v| v.is_finite()));
        let mut sc = OrbitCamera::default_showcase();
        assert!((sc.distance - 4.2).abs() < 1e-6);
        sc.set_fov_degrees(80.0);
        assert!((sc.fov_y_radians.to_degrees() - 80.0).abs() < 1e-3);
        sc.set_fov_degrees(f32::NAN);
        assert!((sc.fov_y_radians.to_degrees() - 80.0).abs() < 1e-3);
    }

    #[test]
    fn evaluate_bounds_framing_detects_in_frustum_and_clipped_sides() {
        let mut cam = OrbitCamera::new();
        cam.target = Vec3::ZERO;
        cam.yaw = 0.0;
        cam.pitch = 0.0;
        cam.set_distance(6.0);

        // Unit box at origin fits comfortably at distance 6
        let ok = cam
            .evaluate_bounds_framing(Vec3::splat(-0.5), Vec3::splat(0.5), 16.0 / 9.0)
            .unwrap();
        assert!(ok.fully_in_frustum);
        assert!(ok.clipped_sides.is_empty());
        assert!(ok.screen_coverage_x > 0.0 && ok.screen_coverage_x < 1.0);
        assert!(ok.recommended_distance >= MIN_CAMERA_DISTANCE);

        // Huge box extending past camera clips left/right/top/bottom/near
        let clipped = cam
            .evaluate_bounds_framing(Vec3::splat(-10.0), Vec3::splat(10.0), 16.0 / 9.0)
            .unwrap();
        assert!(!clipped.fully_in_frustum);
        assert!(clipped.any_in_frustum);
        assert!(!clipped.clipped_sides.is_empty());
        assert_eq!(clipped.screen_coverage_x, 1.0);
        assert_eq!(clipped.screen_coverage_y, 1.0);
        assert!(clipped.recommended_distance > 10.0);

        // Object completely beyond the far clip plane must report any_in_frustum=false and 0 coverage
        let far_away = cam
            .evaluate_bounds_framing(
                Vec3::new(-1.0, -1.0, -500.0),
                Vec3::new(1.0, 1.0, -490.0),
                16.0 / 9.0,
            )
            .unwrap();
        assert!(!far_away.any_in_frustum);
        assert_eq!(far_away.screen_coverage_x, 0.0);
        assert_eq!(far_away.screen_coverage_y, 0.0);
        assert!(far_away.clipped_sides.contains(&"far"));

        // Portrait orthographic recommended_distance must widen distance for aspect < 1
        let mut ortho = OrbitCamera::new();
        ortho.set_orthographic(true);
        let land = ortho
            .evaluate_bounds_framing(Vec3::splat(-1.0), Vec3::splat(1.0), 1.5)
            .unwrap();
        let port = ortho
            .evaluate_bounds_framing(Vec3::splat(-1.0), Vec3::splat(1.0), 0.5)
            .unwrap();
        assert!(
            port.recommended_distance > land.recommended_distance * 1.5,
            "portrait ortho must pull back to fit horizontal span (port={}, land={})",
            port.recommended_distance,
            land.recommended_distance
        );
    }

    #[test]
    fn walk_moves_horizontally_relative_to_yaw_and_ignores_non_finite() {
        let mut cam = OrbitCamera::new();
        cam.target = Vec3::new(0.0, 2.5, 0.0);
        cam.yaw = 0.0;
        cam.distance = 4.0;

        cam.walk(0.5, 0.0);
        assert!((cam.target.x - 0.0).abs() < 1e-5);
        assert!((cam.target.y - 2.5).abs() < 1e-5);
        assert!((cam.target.z + 2.0).abs() < 1e-5);

        cam.walk(0.0, 0.25);
        assert!((cam.target.x - 1.0).abs() < 1e-5);
        assert!((cam.target.y - 2.5).abs() < 1e-5);

        cam.yaw = std::f32::consts::FRAC_PI_2;
        let prev_x = cam.target.x;
        cam.walk(0.5, 0.0);
        assert!((cam.target.x - (prev_x - 2.0)).abs() < 1e-4);
        assert!((cam.target.y - 2.5).abs() < 1e-5);

        let before = cam.target;
        cam.walk(f32::NAN, 1.0);
        cam.walk(1.0, f32::INFINITY);
        assert_eq!(cam.target, before);
    }

    #[test]
    fn walk_noclip_moves_freely_in_3d_including_vertical_qe_and_guards_non_finite() {
        let mut cam = OrbitCamera::new();
        cam.target = Vec3::new(1.0, 2.0, 3.0);
        cam.yaw = 0.0;
        cam.distance = 0.5;

        cam.walk_noclip(2.0, -1.5, 0.75);
        assert!((cam.target.x - (1.0 - 1.5)).abs() < 1e-5);
        assert!((cam.target.y - (2.0 + 0.75)).abs() < 1e-5);
        assert!((cam.target.z - (3.0 - 2.0)).abs() < 1e-5);

        let before = cam.target;
        cam.walk_noclip(f32::NAN, 1.0, 1.0);
        cam.walk_noclip(1.0, f32::INFINITY, 1.0);
        cam.walk_noclip(1.0, 1.0, f32::NEG_INFINITY);
        assert_eq!(cam.target, before);
    }

    #[test]
    fn pan_bounded_calibrates_fov_clamps_bounds_and_locks_axes() {
        // Default empty-scene bounds are [-150, +150] m.
        let empty_bounds = PanBounds::from_scene_bounds(None);
        assert_eq!(empty_bounds.min, Vec3::splat(-DEFAULT_PAN_BOUND_EXTENT));
        assert_eq!(empty_bounds.max, Vec3::splat(DEFAULT_PAN_BOUND_EXTENT));

        // Scene bounds include adaptive margin clamped to [4, 50] m.
        let small = PanBounds::from_scene_bounds(Some((Vec3::ZERO, Vec3::splat(2.0))));
        assert_eq!(small.min, Vec3::splat(-4.0));
        assert_eq!(small.max, Vec3::splat(6.0));

        // 1:1 FOV/viewport calibration at pitch = 0, yaw = 0.
        let mut cam = OrbitCamera::new();
        cam.target = Vec3::ZERO;
        cam.yaw = 0.0;
        cam.pitch = 0.0;
        cam.distance = 10.0;
        cam.fov_y_radians = std::f32::consts::FRAC_PI_2; // tan(45 deg) = 1.0 -> world_height = 20.0
        let wide = PanBounds::default();
        cam.pan_bounded(100.0, 50.0, 1000.0, wide, PanAxisLock::Free);
        // scale = 20 / 1000 = 0.02 m/px -> dx=100 => -2.0 on X, dy=50 => +1.0 on Y.
        assert!((cam.target.x + 2.0).abs() < 1e-4);
        assert!((cam.target.y - 1.0).abs() < 1e-4);
        assert!(cam.target.z.abs() < 1e-4);

        // Per-frame delta spike clamping caps extreme drag_delta at MAX_PAN_DELTA_PX.
        let mut cam_spike = OrbitCamera::new();
        cam_spike.target = Vec3::ZERO;
        cam_spike.yaw = 0.0;
        cam_spike.pitch = 0.0;
        cam_spike.distance = 10.0;
        cam_spike.fov_y_radians = std::f32::consts::FRAC_PI_2;
        let mut cam_capped = cam_spike;
        cam_spike.pan_bounded(10_000.0, -9_000.0, 1000.0, wide, PanAxisLock::Free);
        cam_capped.pan_bounded(
            MAX_PAN_DELTA_PX,
            -MAX_PAN_DELTA_PX,
            1000.0,
            wide,
            PanAxisLock::Free,
        );
        assert!((cam_spike.target - cam_capped.target).length() < 1e-5);

        // Horizontal XZ lock keeps Y strictly constant even at oblique 3/4 pitch.
        let mut cam_h = OrbitCamera::new();
        cam_h.target = Vec3::new(0.0, 3.5, 0.0);
        cam_h.yaw = 0.72;
        cam_h.pitch = 0.6;
        cam_h.distance = 12.0;
        cam_h.pan_bounded(40.0, 60.0, 800.0, wide, PanAxisLock::Horizontal);
        assert!((cam_h.target.y - 3.5).abs() < 1e-6);
        assert!(cam_h.target.x.abs() > 1e-4 || cam_h.target.z.abs() > 1e-4);

        // Vertical Y lock keeps X and Z strictly constant even with non-zero delta_x.
        let mut cam_v = OrbitCamera::new();
        cam_v.target = Vec3::new(2.0, 1.0, -3.0);
        cam_v.yaw = 0.72;
        cam_v.pitch = 0.6;
        cam_v.distance = 12.0;
        cam_v.pan_bounded(80.0, 50.0, 800.0, wide, PanAxisLock::Vertical);
        assert!((cam_v.target.x - 2.0).abs() < 1e-6);
        assert!((cam_v.target.z + 3.0).abs() < 1e-6);
        assert!(cam_v.target.y > 1.0);

        // Bounds clamping prevents target from leaving PanBounds.
        let tight = PanBounds::new(Vec3::splat(-5.0), Vec3::splat(5.0));
        let mut cam_tight = OrbitCamera::new();
        cam_tight.target = Vec3::new(4.9, 4.9, 0.0);
        cam_tight.distance = 100.0;
        cam_tight.pan_bounded(-120.0, 120.0, 600.0, tight, PanAxisLock::Free);
        assert!(cam_tight.target.x <= 5.0 + 1e-6 && cam_tight.target.x >= -5.0 - 1e-6);
        assert!(cam_tight.target.y <= 5.0 + 1e-6 && cam_tight.target.y >= -5.0 - 1e-6);
        assert!(cam_tight.target.z <= 5.0 + 1e-6 && cam_tight.target.z >= -5.0 - 1e-6);

        // Non-finite inputs must not mutate camera state.
        let before = cam_tight.target;
        cam_tight.pan_bounded(f32::NAN, 10.0, 800.0, tight, PanAxisLock::Free);
        cam_tight.pan_bounded(10.0, f32::INFINITY, 800.0, tight, PanAxisLock::Horizontal);
        cam_tight.pan_bounded(10.0, 10.0, f32::NAN, tight, PanAxisLock::Vertical);
        assert_eq!(cam_tight.target, before);

        // Boundary detection reports clamped edge contact accurately.
        assert!(tight.is_at_boundary(Vec3::new(5.0, 0.0, 0.0), 1e-3));
        assert!(tight.is_at_boundary(Vec3::new(0.0, -5.0, 0.0), 1e-3));
        assert!(!tight.is_at_boundary(Vec3::ZERO, 1e-3));
        assert!(!tight.is_at_boundary(Vec3::splat(f32::NAN), 1e-3));
    }

    #[test]
    fn ux1_move_gizmo_picks_planar_handles_and_intersects_planes() {
        let origin = Vec3::new(1.0, 2.0, 3.0);
        let mid = (GIZMO_PLANE_MIN + GIZMO_PLANE_MAX) * 0.5;

        // Ray straight down onto XZ plane square center picks GizmoAxis::XZ.
        let xz_hit = pick_move_gizmo(
            origin + Vec3::new(mid, 4.0, mid),
            Vec3::NEG_Y,
            origin,
            0.85,
            0.14,
        );
        assert_eq!(xz_hit, Some(GizmoAxis::XZ));

        // Ray from +Z onto XY plane square center picks GizmoAxis::XY.
        let xy_hit = pick_move_gizmo(
            origin + Vec3::new(mid, mid, 4.0),
            Vec3::NEG_Z,
            origin,
            0.85,
            0.14,
        );
        assert_eq!(xy_hit, Some(GizmoAxis::XY));

        // Ray from +X onto YZ plane square center picks GizmoAxis::YZ.
        let yz_hit = pick_move_gizmo(
            origin + Vec3::new(4.0, mid, mid),
            Vec3::NEG_X,
            origin,
            0.85,
            0.14,
        );
        assert_eq!(yz_hit, Some(GizmoAxis::YZ));

        // Ray onto outer X arrow tip still picks GizmoAxis::X.
        let x_hit = pick_move_gizmo(
            origin + Vec3::new(0.75, 0.0, 4.0),
            Vec3::NEG_Z,
            origin,
            0.85,
            0.14,
        );
        assert_eq!(x_hit, Some(GizmoAxis::X));

        // Grazing parallel ray safely returns None.
        assert!(
            intersect_ray_plane(Vec3::new(0.0, 1.0, 0.0), Vec3::X, Vec3::ZERO, Vec3::Y).is_none()
        );
        let pt = intersect_ray_plane(Vec3::new(2.0, 5.0, -3.0), Vec3::NEG_Y, Vec3::ZERO, Vec3::Y)
            .unwrap();
        assert!((pt - Vec3::new(2.0, 0.0, -3.0)).length() < 1e-5);
    }

    #[test]
    fn gizmo_world_axis_len_scales_proportionally_1x_vs_100x_perspective_and_ortho() {
        let mut cam_1x = OrbitCamera::new();
        cam_1x.target = Vec3::ZERO;
        cam_1x.set_distance(9.0);
        let len_1x_persp = gizmo_world_axis_len(&cam_1x, Vec3::ZERO);
        assert!(
            (len_1x_persp - 0.85).abs() < 0.05,
            "default distance should match ~0.85m, got {len_1x_persp}"
        );

        let mut cam_100x = cam_1x;
        cam_100x.set_distance(900.0);
        let len_100x_persp = gizmo_world_axis_len(&cam_100x, Vec3::ZERO);
        let ratio_persp = len_100x_persp / len_1x_persp;
        assert!(
            (ratio_persp - 100.0).abs() < 0.5,
            "100x camera distance should scale perspective gizmo ~100x, got ratio={ratio_persp}"
        );

        cam_1x.set_orthographic(true);
        cam_100x.set_orthographic(true);
        let len_1x_ortho = gizmo_world_axis_len(&cam_1x, Vec3::ZERO);
        let len_100x_ortho = gizmo_world_axis_len(&cam_100x, Vec3::ZERO);
        let ratio_ortho = len_100x_ortho / len_1x_ortho;
        assert!(
            (ratio_ortho - 100.0).abs() < 0.5,
            "100x camera distance should scale orthographic gizmo ~100x, got ratio={ratio_ortho}"
        );

        // Clamping & non-finite safety
        let mut cam_close = OrbitCamera::new();
        cam_close.set_distance(MIN_CAMERA_DISTANCE);
        assert!(gizmo_world_axis_len(&cam_close, cam_close.position()) >= MIN_GIZMO_WORLD_AXIS_LEN);
        assert!(gizmo_world_axis_len(&cam_1x, Vec3::splat(f32::NAN)).is_finite());
    }

    #[test]
    fn pick_move_gizmo_succeeds_at_100m_scale_with_screen_space_axis_len() {
        let mut cam = OrbitCamera::new();
        cam.target = Vec3::new(100.0, 20.0, -50.0);
        cam.set_distance(180.0);
        let origin = cam.target;
        let axis_len = gizmo_world_axis_len(&cam, origin);
        let scale = (axis_len / 0.85).max(0.05);
        assert!(
            axis_len > 10.0,
            "180m camera should produce >10m world axis, got {axis_len}"
        );

        // Pick near the X axis arrowhead tip at 100m+ scale.
        let hit_x = pick_move_gizmo(
            origin + Vec3::new(axis_len * 0.92, 0.0, 60.0),
            Vec3::NEG_Z,
            origin,
            axis_len,
            0.16 * scale,
        );
        assert_eq!(hit_x, Some(GizmoAxis::X));

        // Pick center of scaled XY planar square at 100m+ scale.
        let mid_plane = (GIZMO_PLANE_MIN + GIZMO_PLANE_MAX) * 0.5 * scale;
        let hit_xy = pick_move_gizmo(
            origin + Vec3::new(mid_plane, mid_plane, 60.0),
            Vec3::NEG_Z,
            origin,
            axis_len,
            0.16 * scale,
        );
        assert_eq!(hit_xy, Some(GizmoAxis::XY));
    }
}
