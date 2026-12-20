use glam::{IVec3, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::nano::{ensure_finite_vec2, ensure_finite_vec3, DET_EPSILON, MATH_EPSILON, RAY_EPSILON};
use super::spatial2d::{Aabb2, Circle2};
use super::spatial3d::{Aabb3, BoundingSphere, Obb3};

/// 2D ray with origin and unit direction (`§2.5`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ray2 {
    pub origin: Vec2,
    pub dir: Vec2,
}

impl Ray2 {
    pub fn new(origin: Vec2, dir: Vec2) -> Result<Self, CoreError> {
        ensure_finite_vec2(origin)?;
        ensure_finite_vec2(dir)?;
        if dir.length_squared() <= DET_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            origin,
            dir: dir.normalize(),
        })
    }

    #[inline]
    pub fn point_at(&self, t: f32) -> Vec2 {
        self.origin + self.dir * t
    }
}

/// 3D ray with origin and unit direction (`§2.5`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ray3 {
    pub origin: Vec3,
    pub dir: Vec3,
}

impl Ray3 {
    pub fn new(origin: Vec3, dir: Vec3) -> Result<Self, CoreError> {
        ensure_finite_vec3(origin)?;
        ensure_finite_vec3(dir)?;
        if dir.length_squared() <= DET_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            origin,
            dir: dir.normalize(),
        })
    }

    #[inline]
    pub fn point_at(&self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }
}

/// 2D grid DDA hit result (`§2.5`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RayHit2 {
    pub distance: f32,
    pub point: Vec2,
    pub normal: Vec2,
    pub cell: [i32; 2],
}

/// 3D ray hit result (`§2.5`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RayHit3 {
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
    pub tag: u32,
}

/// 3D voxel DDA hit result (`§2.5`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoxelDdaHit {
    pub voxel: [i32; 3],
    pub normal: [i32; 3],
    pub distance: f32,
    pub point: Vec3,
}

/// Primitive geometry variants supported by [`cast_ray_primitives_nearest`], `any`, and `multi` (`§2.5`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RayPrimitive {
    Triangle {
        v0: Vec3,
        v1: Vec3,
        v2: Vec3,
        double_sided: bool,
        tag: u32,
    },
    Aabb {
        aabb: Aabb3,
        tag: u32,
    },
    Obb {
        obb: Obb3,
        tag: u32,
    },
    Sphere {
        sphere: BoundingSphere,
        tag: u32,
    },
    Plane {
        point: Vec3,
        normal: Vec3,
        tag: u32,
    },
    Capsule {
        a: Vec3,
        b: Vec3,
        radius: f32,
        tag: u32,
    },
}

/// Integer 2D Bresenham line traversal from `start` to `end` inclusive (`§2.5`).
pub fn bresenham_2d(start: [i32; 2], end: [i32; 2]) -> Vec<[i32; 2]> {
    let mut x0 = start[0] as i64;
    let mut y0 = start[1] as i64;
    let x1 = end[0] as i64;
    let y1 = end[1] as i64;

    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;

    let mut out = Vec::with_capacity((dx - dy) as usize + 1);
    loop {
        out.push([x0 as i32, y0 as i32]);
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
    out
}

/// 2D DDA grid traversal for `PixelCanvas` / top-down XZ occlusion (`§2.5`).
pub fn dda_2d_traverse(
    ray: Ray2,
    max_distance: f32,
    cell_size: f32,
    mut is_solid: impl FnMut(i32, i32) -> bool,
) -> Option<RayHit2> {
    if !max_distance.is_finite()
        || max_distance <= 0.0
        || !cell_size.is_finite()
        || cell_size <= MATH_EPSILON
    {
        return None;
    }
    let origin = ray.origin / cell_size;
    let dir = ray.dir;
    let max_t_grid = max_distance / cell_size;

    let mut cx = origin.x.floor() as i32;
    let mut cy = origin.y.floor() as i32;

    if is_solid(cx, cy) {
        return Some(RayHit2 {
            distance: 0.0,
            point: ray.origin,
            normal: -dir,
            cell: [cx, cy],
        });
    }

    let step_x = if dir.x >= 0.0 { 1 } else { -1 };
    let step_y = if dir.y >= 0.0 { 1 } else { -1 };

    let next_bx = if dir.x >= 0.0 {
        cx as f32 + 1.0
    } else {
        cx as f32
    };
    let next_by = if dir.y >= 0.0 {
        cy as f32 + 1.0
    } else {
        cy as f32
    };

    let mut t_max_x = if dir.x.abs() > MATH_EPSILON {
        (next_bx - origin.x) / dir.x
    } else {
        f32::INFINITY
    };
    let mut t_max_y = if dir.y.abs() > MATH_EPSILON {
        (next_by - origin.y) / dir.y
    } else {
        f32::INFINITY
    };

    let t_delta_x = if dir.x.abs() > MATH_EPSILON {
        (1.0 / dir.x).abs()
    } else {
        f32::INFINITY
    };
    let t_delta_y = if dir.y.abs() > MATH_EPSILON {
        (1.0 / dir.y).abs()
    } else {
        f32::INFINITY
    };

    let max_steps = ((max_t_grid * 2.0).ceil() as usize + 8).min(65_536);
    for _ in 0..max_steps {
        let (t_hit, normal) = if t_max_x < t_max_y {
            let t = t_max_x;
            cx = cx.checked_add(step_x)?;
            t_max_x += t_delta_x;
            (t, Vec2::new(-(step_x as f32), 0.0))
        } else {
            let t = t_max_y;
            cy = cy.checked_add(step_y)?;
            t_max_y += t_delta_y;
            (t, Vec2::new(0.0, -(step_y as f32)))
        };
        if t_hit > max_t_grid {
            break;
        }
        if is_solid(cx, cy) {
            let world_dist = t_hit * cell_size;
            return Some(RayHit2 {
                distance: world_dist,
                point: ray.point_at(world_dist),
                normal,
                cell: [cx, cy],
            });
        }
    }
    None
}

/// 2D Ray-AABB intersection returning `(distance, normal)`.
pub fn ray2_aabb(ray: Ray2, aabb: &Aabb2, max_t: f32) -> Option<(f32, Vec2)> {
    if !max_t.is_finite() || max_t <= RAY_EPSILON {
        return None;
    }
    let mut tmin = 0.0_f32;
    let mut tmax = max_t;
    let mut hit_axis = 0usize;
    let mut hit_sign = -1.0_f32;

    for axis in 0..2 {
        let d = ray.dir[axis];
        if d.abs() <= DET_EPSILON {
            if ray.origin[axis] < aabb.min[axis] || ray.origin[axis] > aabb.max[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d;
        let (t0, t1, s) = if inv >= 0.0 {
            (
                (aabb.min[axis] - ray.origin[axis]) * inv,
                (aabb.max[axis] - ray.origin[axis]) * inv,
                -1.0,
            )
        } else {
            (
                (aabb.max[axis] - ray.origin[axis]) * inv,
                (aabb.min[axis] - ray.origin[axis]) * inv,
                1.0,
            )
        };
        if t0 > tmin {
            tmin = t0;
            hit_axis = axis;
            hit_sign = s;
        }
        tmax = tmax.min(t1);
        if tmax < tmin {
            return None;
        }
    }
    if tmin > RAY_EPSILON && tmin <= max_t {
        let mut n = Vec2::ZERO;
        n[hit_axis] = hit_sign;
        Some((tmin, n))
    } else {
        None
    }
}

/// 2D Ray-Circle intersection returning `(distance, normal)`.
pub fn ray2_circle(ray: Ray2, circle: &Circle2, max_t: f32) -> Option<(f32, Vec2)> {
    if !max_t.is_finite() || max_t <= RAY_EPSILON {
        return None;
    }
    let oc = ray.origin - circle.center;
    let b = oc.dot(ray.dir);
    let c = oc.length_squared() - circle.radius * circle.radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let mut t = -b - sqrt_d;
    if t <= RAY_EPSILON {
        t = -b + sqrt_d;
    }
    if t > RAY_EPSILON && t <= max_t {
        let p = ray.point_at(t);
        let n = (p - circle.center).normalize_or_zero();
        Some((t, n))
    } else {
        None
    }
}

/// Möller–Trumbore Ray-Triangle intersection returning `(t, normal, [u, v])` (`§2.5`).
pub fn ray_triangle_moller_trumbore(
    ray: Ray3,
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
    max_t: f32,
    double_sided: bool,
) -> Option<(f32, Vec3, [f32; 2])> {
    if max_t.is_nan() || max_t <= RAY_EPSILON {
        return None;
    }
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let pvec = ray.dir.cross(e2);
    let det = e1.dot(pvec);
    if double_sided {
        if det.abs() < DET_EPSILON {
            return None;
        }
    } else if det < DET_EPSILON {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = ray.origin - v0;
    let u = tvec.dot(pvec) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(e1);
    let v = ray.dir.dot(qvec) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(qvec) * inv_det;
    if !t.is_finite() || t <= RAY_EPSILON || t > max_t {
        return None;
    }
    let raw_n = e1.cross(e2).normalize_or_zero();
    let normal = if double_sided && raw_n.dot(ray.dir) > 0.0 {
        -raw_n
    } else {
        raw_n
    };
    Some((t, normal, [u, v]))
}

/// 3D Ray-AABB slab intersection returning `(t, hit_normal)` (`§2.5`).
pub fn ray_aabb(ray: Ray3, aabb: &Aabb3, max_t: f32) -> Option<(f32, Vec3)> {
    if !ray.origin.is_finite()
        || !ray.dir.is_finite()
        || !aabb.min.is_finite()
        || !aabb.max.is_finite()
        || max_t.is_nan()
        || max_t <= RAY_EPSILON
    {
        return None;
    }
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    let mut hit_axis = 0usize;
    let mut hit_sign = -1.0_f32;
    let mut exit_axis = 0usize;
    let mut exit_sign = 1.0_f32;
    let mut any_slab = false;

    for axis in 0..3 {
        let d = ray.dir[axis];
        if d.abs() <= 1e-12 {
            if ray.origin[axis] < aabb.min[axis] || ray.origin[axis] > aabb.max[axis] {
                return None;
            }
            continue;
        }
        any_slab = true;
        let inv = 1.0 / d;
        let (t0, t1, enter_s, exit_s) = if inv >= 0.0 {
            (
                (aabb.min[axis] - ray.origin[axis]) * inv,
                (aabb.max[axis] - ray.origin[axis]) * inv,
                -1.0,
                1.0,
            )
        } else {
            (
                (aabb.max[axis] - ray.origin[axis]) * inv,
                (aabb.min[axis] - ray.origin[axis]) * inv,
                1.0,
                -1.0,
            )
        };
        if t0 > tmin {
            tmin = t0;
            hit_axis = axis;
            hit_sign = enter_s;
        }
        if t1 < tmax {
            tmax = t1;
            exit_axis = axis;
            exit_sign = exit_s;
        }
        if tmax < tmin {
            return None;
        }
    }
    if !any_slab || tmax <= RAY_EPSILON || tmin > max_t {
        return None;
    }
    if tmin > RAY_EPSILON {
        let mut normal = Vec3::ZERO;
        normal[hit_axis] = hit_sign;
        Some((tmin, normal))
    } else if tmax <= max_t {
        let mut normal = Vec3::ZERO;
        normal[exit_axis] = -exit_sign;
        Some((tmax, normal))
    } else {
        None
    }
}

/// 3D Ray-OBB intersection returning `(t, world_normal)` (`§2.5`).
pub fn ray_obb(ray: Ray3, obb: &Obb3, max_t: f32) -> Option<(f32, Vec3)> {
    let inv_q = obb.orientation.inverse();
    let local_origin = inv_q * (ray.origin - obb.center);
    let local_dir = (inv_q * ray.dir).normalize_or_zero();
    let local_ray = Ray3 {
        origin: local_origin,
        dir: local_dir,
    };
    let local_aabb = Aabb3 {
        min: -obb.half_extents,
        max: obb.half_extents,
    };
    let (t, local_n) = ray_aabb(local_ray, &local_aabb, max_t)?;
    let world_n = (obb.orientation * local_n).normalize_or_zero();
    Some((t, world_n))
}

/// 3D Ray-Sphere intersection returning `(t, outward_normal)` (`§2.5`).
pub fn ray_sphere(ray: Ray3, sphere: &BoundingSphere, max_t: f32) -> Option<(f32, Vec3)> {
    if max_t.is_nan() || max_t <= RAY_EPSILON {
        return None;
    }
    let oc = ray.origin - sphere.center;
    let b = oc.dot(ray.dir);
    let c = oc.length_squared() - sphere.radius * sphere.radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let mut t = -b - sqrt_d;
    if t <= RAY_EPSILON {
        t = -b + sqrt_d;
    }
    if t > RAY_EPSILON && t <= max_t {
        let p = ray.point_at(t);
        let n = (p - sphere.center).normalize_or_zero();
        Some((t, n))
    } else {
        None
    }
}

/// 3D Ray-Plane intersection returning `(t, facing_normal)` (`§2.5`).
pub fn ray_plane(
    ray: Ray3,
    plane_point: Vec3,
    plane_normal: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    if max_t.is_nan()
        || max_t <= RAY_EPSILON
        || !plane_point.is_finite()
        || !plane_normal.is_finite()
        || plane_normal.length_squared() <= DET_EPSILON
    {
        return None;
    }
    let n = plane_normal.normalize();
    let denom = ray.dir.dot(n);
    if denom.abs() <= DET_EPSILON {
        return None;
    }
    let t = (plane_point - ray.origin).dot(n) / denom;
    if t > RAY_EPSILON && t <= max_t {
        let hit_n = if denom < 0.0 { n } else { -n };
        Some((t, hit_n))
    } else {
        None
    }
}

/// 3D Ray-Capsule intersection returning nearest outer-surface `(t, normal)` (`§2.5`).
///
/// Partitions the capsule boundary cleanly into the open cylinder body and two outer endcap
/// hemispheres so rays starting inside an endcap or cylinder never report phantom interior hits
/// and always detect the true outer exit surface.
pub fn ray_capsule(ray: Ray3, pa: Vec3, pb: Vec3, radius: f32, max_t: f32) -> Option<(f32, Vec3)> {
    if max_t.is_nan()
        || max_t <= RAY_EPSILON
        || !pa.is_finite()
        || !pb.is_finite()
        || !radius.is_finite()
        || radius <= 0.0
    {
        return None;
    }
    let ba = pb - pa;
    let baba = ba.dot(ba);
    if baba <= DET_EPSILON {
        return ray_sphere(ray, &BoundingSphere { center: pa, radius }, max_t);
    }

    let mut best: Option<(f32, Vec3)> = None;
    let mut consider = |t: f32, n: Vec3| {
        if t.is_finite() && t > RAY_EPSILON && t <= max_t && best.is_none_or(|(bt, _)| t < bt) {
            best = Some((t, n));
        }
    };

    // 1. Open finite cylinder body (`0 < (p - pa) · ba < baba`), testing both entry and exit roots.
    let oa = ray.origin - pa;
    let bard = ba.dot(ray.dir);
    let baoa = ba.dot(oa);
    let rdoa = ray.dir.dot(oa);
    let oaoa = oa.dot(oa);

    let a = baba - bard * bard;
    let b = baba * rdoa - baoa * bard;
    let c = baba * oaoa - baoa * baoa - radius * radius * baba;
    let h = b * b - a * c;

    if h >= 0.0 && a.abs() > DET_EPSILON {
        let sqrt_h = h.sqrt();
        for t in [(-b - sqrt_h) / a, (-b + sqrt_h) / a] {
            if t > RAY_EPSILON && t <= max_t {
                let y = baoa + t * bard;
                if y > 0.0 && y < baba {
                    let p = ray.point_at(t);
                    let proj = pa + ba * (y / baba);
                    consider(t, (p - proj).normalize_or_zero());
                }
            }
        }
    }

    // 2. Outer hemispheres at `pa` (`(p - pa) · ba <= 0`) and `pb` (`(p - pb) · ba >= 0`).
    let cap_eps = 1e-5 * baba;
    let mut test_cap = |center: Vec3, sign: f32| {
        let oc = ray.origin - center;
        let bs = oc.dot(ray.dir);
        let cs = oc.length_squared() - radius * radius;
        let disc = bs * bs - cs;
        if disc < 0.0 {
            return;
        }
        let sqrt_d = disc.sqrt();
        for t in [-bs - sqrt_d, -bs + sqrt_d] {
            if t > RAY_EPSILON && t <= max_t {
                let p = ray.point_at(t);
                let axial = (p - center).dot(ba) * sign;
                if axial >= -cap_eps {
                    consider(t, (p - center).normalize_or_zero());
                }
            }
        }
    };
    test_cap(pa, -1.0);
    test_cap(pb, 1.0);

    best
}

/// 3D Voxel DDA (Amanatides & Woo) traversal (`§2.5`).
pub fn dda_3d_voxel_traverse(
    ray: Ray3,
    voxel_size: f32,
    bounds: Option<([i32; 3], [i32; 3])>,
    max_steps: u32,
    mut is_solid: impl FnMut(i32, i32, i32) -> bool,
) -> Option<VoxelDdaHit> {
    if !voxel_size.is_finite() || voxel_size <= MATH_EPSILON || max_steps == 0 {
        return None;
    }
    let mut origin = ray.origin / voxel_size;
    let dir = ray.dir;
    if !origin.is_finite() || origin.x.abs() > 1e8 || origin.y.abs() > 1e8 || origin.z.abs() > 1e8 {
        return None;
    }

    let mut t_offset = 0.0_f32;
    let mut entry_normal = IVec3::ZERO;
    if let Some((bmin_c, bmax_c)) = bounds {
        let aabb = Aabb3 {
            min: Vec3::new(bmin_c[0] as f32, bmin_c[1] as f32, bmin_c[2] as f32),
            max: Vec3::new(
                (bmax_c[0] + 1) as f32,
                (bmax_c[1] + 1) as f32,
                (bmax_c[2] + 1) as f32,
            ),
        };
        let local_ray = Ray3 { origin, dir };
        if !aabb.contains_point(origin) {
            let (t_enter, n) = ray_aabb(local_ray, &aabb, 1e8)?;
            let advance = (t_enter + 1e-4).max(0.0);
            origin += dir * advance;
            t_offset = advance;
            entry_normal = IVec3::new(n.x.round() as i32, n.y.round() as i32, n.z.round() as i32);
        }
    }

    let mut voxel = origin.floor().as_ivec3();
    let step = IVec3::new(
        if dir.x >= 0.0 { 1 } else { -1 },
        if dir.y >= 0.0 { 1 } else { -1 },
        if dir.z >= 0.0 { 1 } else { -1 },
    );

    let next_boundary = Vec3::new(
        if dir.x >= 0.0 {
            voxel.x as f32 + 1.0
        } else {
            voxel.x as f32
        },
        if dir.y >= 0.0 {
            voxel.y as f32 + 1.0
        } else {
            voxel.y as f32
        },
        if dir.z >= 0.0 {
            voxel.z as f32 + 1.0
        } else {
            voxel.z as f32
        },
    );

    let mut t_max = Vec3::new(
        if dir.x.abs() > MATH_EPSILON {
            (next_boundary.x - origin.x) / dir.x
        } else {
            f32::INFINITY
        },
        if dir.y.abs() > MATH_EPSILON {
            (next_boundary.y - origin.y) / dir.y
        } else {
            f32::INFINITY
        },
        if dir.z.abs() > MATH_EPSILON {
            (next_boundary.z - origin.z) / dir.z
        } else {
            f32::INFINITY
        },
    );

    let t_delta = Vec3::new(
        if dir.x.abs() > MATH_EPSILON {
            (1.0 / dir.x).abs()
        } else {
            f32::INFINITY
        },
        if dir.y.abs() > MATH_EPSILON {
            (1.0 / dir.y).abs()
        } else {
            f32::INFINITY
        },
        if dir.z.abs() > MATH_EPSILON {
            (1.0 / dir.z).abs()
        } else {
            f32::INFINITY
        },
    );

    let mut last_normal = entry_normal;
    let mut t_curr = 0.0_f32;
    for _ in 0..max_steps.min(16_384) {
        let outside_bounds = bounds.is_some_and(|(bmin_c, bmax_c)| {
            voxel.x < bmin_c[0]
                || voxel.x > bmax_c[0]
                || voxel.y < bmin_c[1]
                || voxel.y > bmax_c[1]
                || voxel.z < bmin_c[2]
                || voxel.z > bmax_c[2]
        });
        if outside_bounds && t_curr > 0.0 {
            break;
        }
        if !outside_bounds && is_solid(voxel.x, voxel.y, voxel.z) {
            let world_dist = (t_offset + t_curr) * voxel_size;
            return Some(VoxelDdaHit {
                voxel: [voxel.x, voxel.y, voxel.z],
                normal: [last_normal.x, last_normal.y, last_normal.z],
                distance: world_dist,
                point: ray.point_at(world_dist),
            });
        }

        if t_max.x < t_max.y {
            if t_max.x < t_max.z {
                t_curr = t_max.x;
                voxel.x = voxel.x.checked_add(step.x)?;
                t_max.x += t_delta.x;
                last_normal = IVec3::new(-step.x, 0, 0);
            } else {
                t_curr = t_max.z;
                voxel.z = voxel.z.checked_add(step.z)?;
                t_max.z += t_delta.z;
                last_normal = IVec3::new(0, 0, -step.z);
            }
        } else if t_max.y < t_max.z {
            t_curr = t_max.y;
            voxel.y = voxel.y.checked_add(step.y)?;
            t_max.y += t_delta.y;
            last_normal = IVec3::new(0, -step.y, 0);
        } else {
            t_curr = t_max.z;
            voxel.z = voxel.z.checked_add(step.z)?;
            t_max.z += t_delta.z;
            last_normal = IVec3::new(0, 0, -step.z);
        }
    }
    None
}

fn intersect_primitive(ray: Ray3, prim: &RayPrimitive, max_t: f32) -> Option<RayHit3> {
    match *prim {
        RayPrimitive::Triangle {
            v0,
            v1,
            v2,
            double_sided,
            tag,
        } => {
            let (d, n, uv) = ray_triangle_moller_trumbore(ray, v0, v1, v2, max_t, double_sided)?;
            Some(RayHit3 {
                distance: d,
                point: ray.point_at(d),
                normal: n,
                uv,
                tag,
            })
        }
        RayPrimitive::Aabb { aabb, tag } => {
            let (d, n) = ray_aabb(ray, &aabb, max_t)?;
            Some(RayHit3 {
                distance: d,
                point: ray.point_at(d),
                normal: n,
                uv: [0.0, 0.0],
                tag,
            })
        }
        RayPrimitive::Obb { obb, tag } => {
            let (d, n) = ray_obb(ray, &obb, max_t)?;
            Some(RayHit3 {
                distance: d,
                point: ray.point_at(d),
                normal: n,
                uv: [0.0, 0.0],
                tag,
            })
        }
        RayPrimitive::Sphere { sphere, tag } => {
            let (d, n) = ray_sphere(ray, &sphere, max_t)?;
            Some(RayHit3 {
                distance: d,
                point: ray.point_at(d),
                normal: n,
                uv: [0.0, 0.0],
                tag,
            })
        }
        RayPrimitive::Plane { point, normal, tag } => {
            let (d, n) = ray_plane(ray, point, normal, max_t)?;
            Some(RayHit3 {
                distance: d,
                point: ray.point_at(d),
                normal: n,
                uv: [0.0, 0.0],
                tag,
            })
        }
        RayPrimitive::Capsule { a, b, radius, tag } => {
            let (d, n) = ray_capsule(ray, a, b, radius, max_t)?;
            Some(RayHit3 {
                distance: d,
                point: ray.point_at(d),
                normal: n,
                uv: [0.0, 0.0],
                tag,
            })
        }
    }
}

/// Nearest-hit query over a slice of [`RayPrimitive`] (`§2.5`).
pub fn cast_ray_primitives_nearest(
    ray: Ray3,
    primitives: &[RayPrimitive],
    max_t: f32,
) -> Option<RayHit3> {
    let mut best_t = max_t;
    let mut best: Option<RayHit3> = None;
    for prim in primitives {
        if let Some(hit) = intersect_primitive(ray, prim, best_t) {
            if best.is_none() || hit.distance < best_t {
                best_t = hit.distance;
                best = Some(hit);
            }
        }
    }
    best
}

/// Fast any-hit occlusion query over [`RayPrimitive`] (`§2.5`).
pub fn cast_ray_primitives_any(ray: Ray3, primitives: &[RayPrimitive], max_t: f32) -> bool {
    primitives
        .iter()
        .any(|prim| intersect_primitive(ray, prim, max_t).is_some())
}

/// Multi-hit query returning all hits sorted ascending by distance (`§2.5`).
pub fn cast_ray_primitives_multi(
    ray: Ray3,
    primitives: &[RayPrimitive],
    max_t: f32,
) -> Vec<RayHit3> {
    let mut hits: Vec<RayHit3> = primitives
        .iter()
        .filter_map(|prim| intersect_primitive(ray, prim, max_t))
        .collect();
    hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    hits
}

/// Line-of-sight visibility check between `from` and `to` against `primitives` (`§2.5`).
pub fn line_of_sight_clear(from: Vec3, to: Vec3, primitives: &[RayPrimitive]) -> bool {
    let delta = to - from;
    let dist = delta.length();
    if !dist.is_finite() || dist <= RAY_EPSILON * 2.0 {
        return true;
    }
    let ray = Ray3 {
        origin: from,
        dir: delta / dist,
    };
    !cast_ray_primitives_any(ray, primitives, dist - RAY_EPSILON)
}

/// Estimates unobstructed sky/ambient visibility ratio `[0.0, 1.0]` over `sample_dirs` (`§2.5`).
pub fn sample_sky_visibility(
    origin: Vec3,
    surface_normal: Vec3,
    sample_dirs: &[Vec3],
    primitives: &[RayPrimitive],
    max_t: f32,
) -> f32 {
    if sample_dirs.is_empty() || !origin.is_finite() || !surface_normal.is_finite() {
        return 1.0;
    }
    let n = surface_normal.normalize_or_zero();
    let ray_origin = origin + n * (RAY_EPSILON * 4.0);
    let mut weight_sum = 0.0_f32;
    let mut open_sum = 0.0_f32;

    for &d in sample_dirs {
        if !d.is_finite() || d.length_squared() <= DET_EPSILON {
            continue;
        }
        let dir = d.normalize();
        let cos_w = dir.dot(n).max(0.0);
        if cos_w <= 0.0 {
            continue;
        }
        weight_sum += cos_w;
        let ray = Ray3 {
            origin: ray_origin,
            dir,
        };
        if !cast_ray_primitives_any(ray, primitives, max_t) {
            open_sum += cos_w;
        }
    }

    if weight_sum > MATH_EPSILON {
        (open_sum / weight_sum).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Fast Ray-AABB slab test using precomputed `inv_dir = 1.0 / dir`, returning entry distance `t`.
#[inline]
pub fn ray_aabb_entry(
    origin: Vec3,
    inv_dir: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    max_t: f32,
) -> Option<f32> {
    let mut tmin = 0.0_f32;
    let mut tmax = max_t;
    for axis in 0..3 {
        let inv = inv_dir[axis];
        if inv.is_infinite() {
            if origin[axis] < bmin[axis] || origin[axis] > bmax[axis] {
                return None;
            }
            continue;
        }
        let mut t0 = (bmin[axis] - origin[axis]) * inv;
        let mut t1 = (bmax[axis] - origin[axis]) * inv;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmax < tmin {
            return None;
        }
    }
    (tmax >= 0.0).then_some(tmin)
}

/// Ray-AABB slab test from `origin` and `dir`, returning entry distance `t`.
#[inline]
pub fn ray_aabb_distance(
    origin: Vec3,
    dir: Vec3,
    bmin: Vec3,
    bmax: Vec3,
    max_t: f32,
) -> Option<f32> {
    if !origin.is_finite()
        || !dir.is_finite()
        || !bmin.is_finite()
        || !bmax.is_finite()
        || max_t.is_nan()
        || max_t < 0.0
    {
        return None;
    }
    let mut tmin = 0.0_f32;
    let mut tmax = max_t;
    for axis in 0..3 {
        let d = dir[axis];
        if d.abs() <= 1e-12 {
            if origin[axis] < bmin[axis] || origin[axis] > bmax[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d;
        let mut t0 = (bmin[axis] - origin[axis]) * inv;
        let mut t1 = (bmax[axis] - origin[axis]) * inv;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmax < tmin {
            return None;
        }
    }
    (tmax >= 0.0).then_some(tmin)
}
