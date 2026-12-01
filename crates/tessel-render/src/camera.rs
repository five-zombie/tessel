use glam::{Mat4, Vec3};

use crate::vertex::CameraUniform;

const MIN_PITCH: f32 = -1.52;
const MAX_PITCH: f32 = 1.52;
/// Minimum orbit camera distance from `target` (meters).
pub const MIN_CAMERA_DISTANCE: f32 = 0.25;
/// Maximum orbit camera distance from `target` (meters) for large-scale scenes.
pub const MAX_CAMERA_DISTANCE: f32 = 1000.0;
const MIN_EFFECTIVE_FAR: f32 = 200.0;
const MAX_EFFECTIVE_FAR: f32 = 5000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoAxis {
    X,
    Y,
    Z,
}

impl GizmoAxis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    pub const fn dir(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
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

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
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

/// Picks the closest X/Y/Z move gizmo axis handle at `gizmo_origin`.
pub fn pick_move_gizmo(
    ray_origin: Vec3,
    ray_dir: Vec3,
    gizmo_origin: Vec3,
    axis_len: f32,
    hit_radius: f32,
) -> Option<GizmoAxis> {
    let mut best: Option<(GizmoAxis, f32)> = None;
    for axis in GizmoAxis::ALL {
        let Some((s, dist)) = closest_point_on_axis(ray_origin, ray_dir, gizmo_origin, axis.dir())
        else {
            continue;
        };
        if s >= 0.05
            && s <= axis_len + 0.12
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
}
