use std::f32::consts::{FRAC_PI_3, PI};

use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};

use super::*;

#[test]
fn numeric_guards_and_snapping_work_deterministically() {
    assert!(ensure_finite_f32(1.0).is_ok());
    assert!(ensure_finite_f32(f32::NAN).is_err());
    assert!(ensure_finite_vec2(Vec2::ONE).is_ok());
    assert!(ensure_finite_vec2(Vec2::new(f32::INFINITY, 0.0)).is_err());
    assert!(ensure_finite_vec3(Vec3::ZERO).is_ok());
    assert!(ensure_finite_quat(Quat::IDENTITY).is_ok());
    assert!(ensure_finite_quat(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)).is_err());

    assert_eq!(safe_clamp(5.0, 10.0, 2.0).unwrap(), 5.0);
    assert!((remap_range(5.0, 0.0, 10.0, 100.0, 200.0) - 150.0).abs() < 1e-5);
    assert_eq!(smoothstep(0.0, 1.0, 0.5), 0.5);
    assert_eq!(smootherstep(0.0, 1.0, 0.5), 0.5);

    assert!((snap_to_grid_f32(1.27, 0.25) - 1.25).abs() < 1e-5);
    let snapped = snap_to_grid_vec3(Vec3::new(0.14, 0.26, -0.39), 0.25);
    assert!((snapped - Vec3::new(0.25, 0.25, -0.5)).length() < 1e-5);
    assert!((snap_angle_deg(44.0, 15.0) - 45.0).abs() < 1e-5);
    assert!((wrap_angle_deg(190.0) - (-170.0)).abs() < 1e-4);
    assert!((wrap_angle_rad(PI + 0.5) - (-PI + 0.5)).abs() < 1e-4);
}

#[test]
fn transform_aiming_normal_matrix_and_pivot_recenter() {
    // Roll-free aiming along +X and zenith (+Y) singularity fallback
    let q_right = quat_from_direction(Vec3::X, None).unwrap();
    assert!(((q_right * Vec3::Z) - Vec3::X).length() < 1e-5);
    assert!((q_right * Vec3::Y - Vec3::Y).length() < 1e-5);

    let q_up = quat_from_direction(Vec3::Y, None).unwrap();
    assert!(((q_up * Vec3::Z) - Vec3::Y).length() < 1e-5);

    let q_neg_z = quat_from_neg_z_direction(Vec3::X, None).unwrap();
    assert!(((q_neg_z * Vec3::NEG_Z) - Vec3::X).length() < 1e-5);

    let q_look = look_at_quat(Vec3::ZERO, Vec3::new(0.0, 0.0, 5.0), Vec3::Y).unwrap();
    assert!(((q_look * Vec3::Z) - Vec3::Z).length() < 1e-5);

    // Euler <-> Quat explicit matrix reference + round-trip (`IM-23`)
    let deg = Vec3::new(15.0, 45.0, -10.0);
    let q_eul = euler_deg_to_quat(deg, EulerRot::YXZ).unwrap();
    let q_ref = Quat::from_rotation_y(45.0f32.to_radians())
        * Quat::from_rotation_x(15.0f32.to_radians())
        * Quat::from_rotation_z((-10.0f32).to_radians());
    assert!(
        q_eul.angle_between(q_ref) < 1e-4,
        "YXZ euler_deg_to_quat must match Ry(45)*Rx(15)*Rz(-10), angle err={}",
        q_eul.angle_between(q_ref)
    );
    let round = quat_to_euler_deg(q_eul, EulerRot::YXZ).unwrap();
    assert!((round - deg).length() < 1e-3);

    // Shortest-path slerp across antipodal hemispheres
    let qa = Quat::IDENTITY;
    let qb = -Quat::from_rotation_y(FRAC_PI_3);
    let mid = quat_slerp_safe(qa, qb, 0.5);
    assert!((mid.angle_between(Quat::from_rotation_y(FRAC_PI_3 * 0.5))).abs() < 1e-4);

    // Local <-> World <-> Parent
    let parent_world = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
    let child_local = Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0));
    let child_world = parent_local_to_world_matrix(parent_world, child_local).unwrap();
    let wp = local_to_world_point(child_world, Vec3::Z).unwrap();
    assert!((wp - Vec3::new(10.0, 2.0, 1.0)).length() < 1e-5);
    let lp = world_to_local_point(child_world, wp).unwrap();
    assert!((lp - Vec3::Z).length() < 1e-5);
    let recovered_local = world_to_parent_local_matrix(child_world, parent_world).unwrap();
    assert!((recovered_local.w_axis.truncate() - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-5);

    // Non-uniform scale normal matrix preserves orthogonality to scaled tangent
    let non_uniform = Mat4::from_scale(Vec3::new(2.0, 0.5, 1.0));
    let nmat = safe_normal_matrix(non_uniform).unwrap();
    let tangent = non_uniform.transform_vector3(Vec3::new(1.0, -1.0, 0.0));
    let normal = transform_normal_safe(nmat, Vec3::new(1.0, 1.0, 0.0).normalize()).unwrap();
    assert!(tangent.dot(normal).abs() < 1e-5);
    assert!(safe_normal_matrix(Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0))).is_err());

    // Pivot re-centering
    let mut pts = vec![Vec3::new(2.0, 2.0, 2.0), Vec3::new(4.0, 6.0, 4.0)];
    let shift = recenter_points_by_pivot(&mut pts, PivotAnchor::BottomCenter).unwrap();
    assert!((shift - Vec3::new(3.0, 2.0, 3.0)).length() < 1e-5);
    assert!((pts[0] - Vec3::new(-1.0, 0.0, -1.0)).length() < 1e-5);
    assert!((pts[1] - Vec3::new(1.0, 4.0, 1.0)).length() < 1e-5);
}

#[test]
fn procedural_splines_easings_and_noise_are_deterministic_and_bounded() {
    let q0 = eval_quadratic_bezier(
        Vec3::ZERO,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
        0.5,
    );
    assert!((q0 - Vec3::new(0.5, 1.0, 0.0)).length() < 1e-5);
    let qt = eval_quadratic_bezier_tangent(
        Vec3::ZERO,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
        0.5,
    );
    assert!((qt - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5);

    let c0 = eval_cubic_bezier(
        Vec3::ZERO,
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::new(3.0, 3.0, 0.0),
        Vec3::new(3.0, 0.0, 0.0),
        0.5,
    );
    assert!((c0 - Vec3::new(1.5, 2.25, 0.0)).length() < 1e-5);

    let cr_pts = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 2.0, 0.0),
        Vec3::new(3.0, 1.0, 0.0),
        Vec3::new(4.0, 0.0, 0.0),
    ];
    let chain = sample_catmull_rom_chain(&cr_pts, 4, false, 0.5).unwrap();
    assert_eq!(chain.len(), 13);
    assert!((chain[0] - cr_pts[0]).length() < 1e-5);
    assert!((chain[12] - cr_pts[3]).length() < 1e-5);

    for kind in [
        EasingKind::Linear,
        EasingKind::InQuad,
        EasingKind::OutQuad,
        EasingKind::InOutCubic,
        EasingKind::OutSine,
        EasingKind::InExpo,
        EasingKind::SmootherStep,
    ] {
        assert!((ease(kind, 0.0) - 0.0).abs() < 1e-5);
        assert!((ease(kind, 1.0) - 1.0).abs() < 1e-5);
    }

    let mut r1 = SeededRng::new(42);
    let mut r2 = SeededRng::new(42);
    for _ in 0..10 {
        assert_eq!(r1.next_u64(), r2.next_u64());
        let v = r1.next_f32();
        let _ = r2.next_f32();
        assert!((0.0..1.0).contains(&v));
    }

    let fbm_p = FbmParams::default();
    for i in 0..16 {
        let p2 = Vec2::new(i as f32 * 0.37, i as f32 * -0.41);
        let p3 = Vec3::new(p2.x, i as f32 * 0.23, p2.y);
        assert!((-1.0..=1.0).contains(&value_noise_2d(p2, 7)));
        assert!((-1.0..=1.0).contains(&value_noise_3d(p3, 7)));
        assert!((-1.0..=1.0).contains(&simplex_noise_2d(p2, 7)));
        assert!((-1.0..=1.0).contains(&simplex_noise_3d(p3, 7)));
        let w2 = worley_noise_2d(p2, 7, WorleyMetric::Euclidean);
        let w3 = worley_noise_3d(p3, 7, WorleyMetric::Euclidean);
        assert!(w2.f1 <= w2.f2 && w2.edge >= 0.0);
        assert!(w3.f1 <= w3.f2 && w3.edge >= 0.0);
        assert!((-1.0..=1.0).contains(&fbm_2d(p2, fbm_p, NoiseKind::Simplex)));
        assert!((-1.0..=1.0).contains(&fbm_3d(p3, fbm_p, NoiseKind::WorleyEdge)));
    }
}

#[test]
fn spatial_2d_intersections_hull_poisson_and_packing() {
    let square = [
        Vec2::new(0.0, 0.0),
        Vec2::new(4.0, 0.0),
        Vec2::new(4.0, 4.0),
        Vec2::new(0.0, 4.0),
    ];
    assert!(point_in_polygon_2d(Vec2::new(2.0, 2.0), &square));
    assert!(!point_in_polygon_2d(Vec2::new(5.0, 2.0), &square));
    assert!((polygon_area_2d(&square) - 16.0).abs() < 1e-5);
    assert!((distance_to_polygon_2d(Vec2::new(6.0, 2.0), &square) - 2.0).abs() < 1e-5);

    let tri = [
        Vec2::new(3.0, 1.0),
        Vec2::new(6.0, 1.0),
        Vec2::new(4.5, 3.0),
    ];
    assert!(polygons_intersect_2d(&square, &tri));

    let cloud = [
        Vec2::new(0.0, 0.0),
        Vec2::new(2.0, 0.0),
        Vec2::new(1.0, 0.5),
        Vec2::new(2.0, 2.0),
        Vec2::new(0.0, 2.0),
        Vec2::new(1.0, 1.0),
    ];
    let hull = convex_hull_2d(&cloud);
    assert_eq!(hull.len(), 4);

    let bounds = Aabb2::new(Vec2::ZERO, Vec2::splat(10.0)).unwrap();
    let samples = poisson_disk_2d(bounds, 1.5, 64, 16, 123).unwrap();
    assert!(samples.len() >= 10);
    for i in 0..samples.len() {
        assert!(bounds.contains_point(samples[i]));
        for j in (i + 1)..samples.len() {
            assert!(samples[i].distance(samples[j]) >= 1.5 - 1e-4);
        }
    }

    let footprints = vec![
        Vec2::new(2.0, 3.0),
        Vec2::new(3.0, 1.0),
        Vec2::new(2.5, 2.0),
        Vec2::new(1.5, 2.5),
    ];
    let packed = pack_footprints_2d(&footprints, 5.0, 0.25).unwrap();
    assert_eq!(packed.len(), footprints.len());
    for i in 0..packed.len() {
        assert!(packed[i].max.x <= 5.0 + 1e-5);
        for j in (i + 1)..packed.len() {
            assert!(packed[i].overlap_area(&packed[j]) < 1e-5);
        }
    }
}

#[test]
fn spatial_3d_bounds_clearance_metrics_and_mesh_volume() {
    let a = Aabb3::new(Vec3::ZERO, Vec3::splat(2.0)).unwrap();
    let b = Aabb3::new(Vec3::new(5.0, 0.0, 0.0), Vec3::new(7.0, 2.0, 2.0)).unwrap();
    let rep_sep = aabb_clearance_and_penetration(&a, &b);
    assert!(!rep_sep.overlaps);
    assert!((rep_sep.clearance - 3.0).abs() < 1e-5);

    let c = Aabb3::new(Vec3::new(1.5, 0.0, 0.0), Vec3::new(3.5, 2.0, 2.0)).unwrap();
    let rep_ov = aabb_clearance_and_penetration(&a, &c);
    assert!(rep_ov.overlaps);
    assert!((rep_ov.penetration_depth - 0.5).abs() < 1e-5);

    // OBB rotated 45 deg around Y
    let obb_a = Obb3::new(Vec3::ZERO, Vec3::ONE, Quat::from_rotation_y(PI * 0.25)).unwrap();
    let obb_b = Obb3::new(Vec3::new(4.0, 0.0, 0.0), Vec3::ONE, Quat::IDENTITY).unwrap();
    let obb_rep = obb_clearance_and_penetration(&obb_a, &obb_b);
    assert!(!obb_rep.overlaps);
    // Max x of rotated unit box is sqrt(2) ~= 1.4142; box B min x is 3.0 -> clearance ~= 1.5858
    assert!((obb_rep.clearance - (3.0 - std::f32::consts::SQRT_2)).abs() < 1e-3);

    // Auto-frame & grounded snap
    assert!((compute_grounded_snap_delta_y(2.5, 1.0, 0.1).unwrap() - (-1.4)).abs() < 1e-5);
    let cam = compute_auto_frame_camera(&a, Vec3::new(0.0, -0.5, 1.0), PI / 3.0, 16.0 / 9.0, 0.75)
        .unwrap();
    assert!(cam.distance > 1.0 && (cam.target - Vec3::ONE).length() < 1e-5);

    // SpatialHashGrid3D
    let mut grid = SpatialHashGrid3D::new(2.0).unwrap();
    grid.insert_point(Vec3::new(0.5, 0.5, 0.5), 1usize).unwrap();
    grid.insert_point(Vec3::new(10.0, 0.5, 0.5), 2usize)
        .unwrap();
    assert_eq!(grid.query_radius(Vec3::ZERO, 2.0), vec![&1usize]);

    // Density & Nearest-Neighbor Index
    let uniform_pts = vec![
        Vec2::new(1.0, 1.0),
        Vec2::new(3.0, 1.0),
        Vec2::new(1.0, 3.0),
        Vec2::new(3.0, 3.0),
    ];
    let nn = nearest_neighbor_index_2d(&uniform_pts, 16.0).unwrap();
    assert_eq!(nn.classification, SpatialDistributionClass::Uniform);
    assert!(nn.r_nn > 1.5);
    assert!(
        (poisson_min_spacing_from_density_2d(nn.rho_2d) - (0.65_f32 / 0.25).sqrt()).abs() < 1e-5
    );
    assert!((voxel_occupancy_ratio(64, [4, 4, 4]) - 1.0).abs() < 1e-5);
    assert!((poly_density(100, 25.0) - 4.0).abs() < 1e-5);

    // Signed Mesh Volume & Center of Mass for a CCW unit cube [0, 1]^3
    let verts = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(1.0, 0.0, 1.0),
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::new(0.0, 1.0, 1.0),
    ];
    let tris = [
        [0, 2, 1],
        [0, 3, 2], // -Z
        [4, 5, 6],
        [4, 6, 7], // +Z
        [0, 1, 5],
        [0, 5, 4], // -Y
        [3, 6, 2],
        [3, 7, 6], // +Y
        [0, 4, 7],
        [0, 7, 3], // -X
        [1, 2, 6],
        [1, 6, 5], // +X
    ];
    let vol = signed_mesh_volume_and_com(&verts, &tris).unwrap();
    assert!((vol.signed_volume - 1.0).abs() < 1e-4);
    assert!((vol.surface_area - 6.0).abs() < 1e-4);
    assert!((vol.center_of_mass - Vec3::splat(0.5)).length() < 1e-4);
    assert!(!vol.has_inverted_winding);

    let flipped: Vec<[usize; 3]> = tris.iter().map(|&[a, b, c]| [a, c, b]).collect();
    let vol_inv = signed_mesh_volume_and_com(&verts, &flipped).unwrap();
    assert!(vol_inv.has_inverted_winding);
    assert!((vol_inv.signed_volume + 1.0).abs() < 1e-4);

    // Screen-projected coverage Auto-LOD
    let cov = screen_projected_coverage(1.0, 10.0, PI / 3.0);
    assert!(cov > 0.15 && cov < 0.2);
    assert_eq!(select_lod_by_coverage(cov, &[0.5, 0.1, 0.02]), 1);
}

#[test]
fn terrain_sampling_walkability_shaping_and_erosion() {
    // Sloped ramp z in [0, 10] rising from y=0 to y=5
    let mut grid = TerrainGrid::new(Vec2::ZERO, Vec2::new(10.0, 10.0), 11, 11, 0.0).unwrap();
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            grid.heights[r * grid.cols + c] = r as f32 * 0.5;
        }
    }
    assert!((grid.sample_height_bilinear(5.0, 5.0) - 2.5).abs() < 1e-4);
    assert!((grid.sample_height_bicubic(5.0, 5.0) - 2.5).abs() < 1e-4);

    let frame = grid.sample_surface_frame(5.0, 5.0);
    assert!((frame.slope_deg - 26.565).abs() < 0.2);
    assert!(frame.normal.y > 0.8 && frame.normal.z < 0.0);

    let walk_ok = grid
        .check_walkability(Vec2::new(5.0, 4.0), Vec2::new(5.0, 4.5), 35.0, 0.5)
        .unwrap();
    assert!(walk_ok.walkable);
    let walk_steep = grid
        .check_walkability(Vec2::new(5.0, 4.0), Vec2::new(5.0, 4.5), 15.0, 0.5)
        .unwrap();
    assert!(!walk_steep.walkable && walk_steep.is_cliff);

    assert_eq!(
        classify_height_band(2.5, &TerrainHeightBands::default()),
        TerrainHeightBand::Grass
    );

    // Brush raise + terrace + spline flatten + thermal/hydraulic erosion
    grid.apply_brush(
        Vec2::new(5.0, 5.0),
        3.0,
        1.0,
        EasingKind::SmoothStep,
        TerrainBrushKind::Raise,
    )
    .unwrap();
    assert!(grid.sample_height_bilinear(5.0, 5.0) > 3.4);

    grid.quantize_terraces(1.0, 1.0).unwrap();
    for &h in &grid.heights {
        assert!((h - h.round()).abs() < 1e-4);
    }

    let road = [Vec3::new(0.0, 2.0, 5.0), Vec3::new(10.0, 2.0, 5.0)];
    grid.flatten_along_spline(&road, 1.0, 1.0).unwrap();
    assert!((grid.sample_height_bilinear(5.0, 5.0) - 2.0).abs() < 1e-4);

    let pre_erosion = grid.heights.clone();
    grid.apply_thermal_erosion(4, 30.0, 0.25).unwrap();
    grid.apply_hydraulic_erosion(50, 99, 0.3, 4.0, 0.3, 0.3)
        .unwrap();
    assert!(grid.heights.iter().all(|h| h.is_finite()));
    let max_erosion_delta = grid
        .heights
        .iter()
        .zip(pre_erosion.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_erosion_delta > 1e-3,
        "thermal + hydraulic erosion must measurably reshape sloped terrain, delta={max_erosion_delta}"
    );
}

#[test]
fn ray_2d_and_3d_primitives_and_voxel_dda_work_accurately() {
    let line = bresenham_2d([0, 0], [3, 2]);
    assert_eq!(line.first(), Some(&[0, 0]));
    assert_eq!(line.last(), Some(&[3, 2]));

    let r2 = Ray2::new(Vec2::new(0.5, 0.5), Vec2::X).unwrap();
    let dda2 = dda_2d_traverse(r2, 20.0, 1.0, |x, _y| x == 4).unwrap();
    assert_eq!(dda2.cell, [4, 0]);
    assert!((dda2.distance - 3.5).abs() < 1e-4);
    assert!((dda2.normal - Vec2::NEG_X).length() < 1e-4);

    let tri_ray = Ray3::new(Vec3::new(0.25, 0.25, 2.0), Vec3::NEG_Z).unwrap();
    let (t_tri, n_tri, _) = ray_triangle_moller_trumbore(
        tri_ray,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        10.0,
        false,
    )
    .unwrap();
    assert!((t_tri - 2.0).abs() < 1e-5);
    assert!((n_tri - Vec3::Z).length() < 1e-5);

    let obb = Obb3::new(Vec3::ZERO, Vec3::ONE, Quat::from_rotation_y(PI * 0.25)).unwrap();
    let (t_obb, _) = ray_obb(
        Ray3::new(Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z).unwrap(),
        &obb,
        20.0,
    )
    .unwrap();
    assert!((t_obb - (5.0 - std::f32::consts::SQRT_2)).abs() < 1e-3);

    let (t_cap, n_cap) = ray_capsule(
        Ray3::new(Vec3::new(2.0, 0.5, 0.0), Vec3::NEG_X).unwrap(),
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        0.5,
        10.0,
    )
    .unwrap();
    assert!((t_cap - 1.5).abs() < 1e-4);
    assert!((n_cap - Vec3::X).length() < 1e-4);

    // 3D Voxel DDA (Amanatides-Woo)
    let vhit = dda_3d_voxel_traverse(
        Ray3::new(Vec3::new(0.05, 0.05, 5.0), Vec3::NEG_Z).unwrap(),
        0.1,
        Some(([0, 0, 0], [10, 10, 10])),
        128,
        |x, y, z| x == 0 && y == 0 && z == 0,
    )
    .unwrap();
    assert_eq!(vhit.voxel, [0, 0, 0]);
    assert_eq!(vhit.normal, [0, 0, 1]);

    // Multi-hit, any-hit, nearest-hit, LOS, sky visibility
    let prims = [
        RayPrimitive::Sphere {
            sphere: BoundingSphere::new(Vec3::new(0.0, 0.0, 0.0), 1.0).unwrap(),
            tag: 1,
        },
        RayPrimitive::Plane {
            point: Vec3::new(0.0, 0.0, -4.0),
            normal: Vec3::Z,
            tag: 2,
        },
    ];
    let ray = Ray3::new(Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z).unwrap();
    let nearest = cast_ray_primitives_nearest(ray, &prims, 20.0).unwrap();
    assert_eq!(nearest.tag, 1);
    let multi = cast_ray_primitives_multi(ray, &prims, 20.0);
    assert_eq!(multi.len(), 2);
    assert_eq!(multi[0].tag, 1);
    assert_eq!(multi[1].tag, 2);
    assert!(!line_of_sight_clear(
        Vec3::new(0.0, 0.0, 5.0),
        Vec3::new(0.0, 0.0, -5.0),
        &prims
    ));
    let sky = sample_sky_visibility(
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::Y,
        &[Vec3::Y, Vec3::new(0.5, 0.5, 0.0)],
        &prims,
        10.0,
    );
    assert!((sky - 1.0).abs() < 1e-5);
}

fn count_boundary_and_non_manifold(mesh: &crate::mesh::PolyMesh) -> (usize, usize) {
    let mut edge_counts: std::collections::BTreeMap<(usize, usize), u32> =
        std::collections::BTreeMap::new();
    for face in &mesh.faces {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            let key = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }
    let boundary = edge_counts.values().filter(|&&c| c == 1).count();
    let non_manifold = edge_counts.values().filter(|&&c| c > 2).count();
    (boundary, non_manifold)
}

#[test]
fn m2_surface_deformations_quad_sphere_half_cylinder_and_beveled_cube() {
    // 1. Cube -> Quad Sphere (N=4 -> 192 tris, N=8 -> 768 tris), watertight & exact radius
    let sphere_n4 = generate_quad_sphere_mesh(&QuadSphereParams {
        center: Vec3::new(0.0, 1.0, 0.0),
        radius: 2.0,
        subdivisions: 4,
        morph: 1.0,
        ..QuadSphereParams::default()
    })
    .unwrap();
    assert_eq!(sphere_n4.triangle_count(), quad_sphere_triangle_count(4));
    assert_eq!(sphere_n4.triangle_count(), 192);
    assert_eq!(count_boundary_and_non_manifold(&sphere_n4), (0, 0));
    for v in &sphere_n4.vertices {
        assert!(((v.distance(Vec3::new(0.0, 1.0, 0.0))) - 2.0).abs() < 1e-4);
    }
    assert_eq!(sphere_n4.proxy_normals.len(), sphere_n4.vertices.len());

    // Morph = 0.0 matches cube corners at distance sqrt(3) * R
    let cube_morph = generate_quad_sphere_mesh(&QuadSphereParams {
        radius: 1.0,
        subdivisions: 2,
        morph: 0.0,
        ..QuadSphereParams::default()
    })
    .unwrap();
    let max_dist = cube_morph
        .vertices
        .iter()
        .map(|v| v.length())
        .fold(0.0f32, f32::max);
    assert!((max_dist - 3.0f32.sqrt()).abs() < 1e-4);

    // 2. Cube -> All-Quad Half-Cylinder: exact flat cut plane z'=0 and circular arc R=1.5
    let half_cyl = generate_half_cylinder_mesh(&HalfCylinderParams {
        center: Vec3::ZERO,
        radius: 1.5,
        height: 2.0,
        radial_subdivisions: 6,
        height_subdivisions: 1,
        morph: 1.0,
        ..HalfCylinderParams::default()
    })
    .unwrap();
    assert_eq!(count_boundary_and_non_manifold(&half_cyl), (0, 0));
    assert!(half_cyl.vertices.iter().all(|v| v.z >= -1e-4));
    let curved_pt = half_cylinder_cube_point(Vec3::new(1.0, 0.0, 0.5), 1.5, 2.0, 1.0);
    assert!((Vec2::new(curved_pt.x, curved_pt.z).length() - 1.5).abs() < 1e-4);
    let flat_pt = half_cylinder_cube_point(Vec3::new(0.4, 0.0, -1.0), 1.5, 2.0, 1.0);
    assert!(flat_pt.z.abs() < 1e-5);
    assert_eq!(
        half_cylinder_analytic_normal(HalfCylinderRegion::FlatCutPlane, Vec3::ZERO),
        Vec3::NEG_Z
    );

    // 3. Bevel of Cube: edge-only subdivision gives exact 44 tris at s=1, watertight, Lk profiles
    let bevel_s1 = generate_beveled_cube_mesh(&BeveledCubeParams {
        center: Vec3::ZERO,
        half_extents: Vec3::splat(1.0),
        bevel_radius: 0.2,
        profile_k: 1.0,
        edge_segments: 1,
        ..BeveledCubeParams::default()
    })
    .unwrap();
    assert_eq!(bevel_s1.triangle_count(), 44);
    assert_eq!(bevel_s1.triangle_count(), beveled_cube_triangle_count(1));
    assert_eq!(count_boundary_and_non_manifold(&bevel_s1), (0, 0));

    // Round fillet (k=2) vs concave (k=0.5) projection check
    let corner_round = bevel_cube_point(Vec3::splat(1.0), Vec3::splat(1.0), 0.2, 2.0);
    let corner_concave = bevel_cube_point(Vec3::splat(1.0), Vec3::splat(1.0), 0.2, 0.5);
    assert!(corner_concave.length() < corner_round.length());
    let bevel_s3 = generate_beveled_cube_mesh(&BeveledCubeParams {
        edge_segments: 3,
        profile_k: 2.0,
        ..BeveledCubeParams::default()
    })
    .unwrap();
    assert_eq!(bevel_s3.triangle_count(), beveled_cube_triangle_count(3));
    assert_eq!(count_boundary_and_non_manifold(&bevel_s3), (0, 0));
}

#[test]
fn m2_sdf_cutouts_all_five_conditions_and_analytic_openings() {
    // Analytic opening formulas for 1/2 and 1/3 fractions
    assert!((cylinder_fraction_opening_width(1.0, 0.5) - 2.0).abs() < 1e-5);
    let expected_third = 4.0 * (1.0f32 / 3.0 * 2.0 / 3.0).sqrt();
    assert!((cylinder_fraction_opening_width(1.0, 1.0 / 3.0) - expected_third).abs() < 1e-4);
    assert!((sphere_fraction_opening_radius(1.0, 0.5) - 1.0).abs() < 1e-5);

    // Smooth vs hard subtraction continuity
    let hard = sdf_subtract_hard(-0.1, -0.05);
    let smooth = sdf_subtract_smooth(-0.1, -0.05, 0.2);
    assert!(smooth >= hard);

    // 1. Box cutout in 10x cube
    let box_res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::Box {
            center: Vec3::new(0.0, 0.0, 4.7),
            half_extents: Vec3::splat(0.5),
            corner_radius: 0.08,
        },
        smooth_k: 0.05,
        local_resolution: 12,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert!(box_res.mesh.triangle_count() > 24);
    assert_eq!(count_boundary_and_non_manifold(&box_res.mesh), (0, 0));
    assert!(
        crate::mesh::validate_mesh_topology(&box_res.mesh).is_clean,
        "box SDF cutout mesh must pass full topology validation"
    );
    let box_tris: Vec<[usize; 3]> = box_res
        .mesh
        .faces
        .iter()
        .flat_map(|f| {
            (1..f.vertices.len().saturating_sub(1))
                .map(|k| [f.vertices[0], f.vertices[k], f.vertices[k + 1]])
        })
        .collect();
    let carved_vol = signed_mesh_volume_and_com(&box_res.mesh.vertices, &box_tris)
        .unwrap()
        .signed_volume;
    assert!(
        carved_vol > 990.0 && carved_vol < 999.9,
        "box cutout must carve measurable volume from 10x10x10 host (1000 m^3), got {carved_vol}"
    );

    // 2. Fractional cylinder cutout (1/3)
    let cyl_res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::CylinderFraction {
            face_axis: CutoutFaceAxis::PosZ,
            center_uv: [0.0, 0.0],
            radius: 1.0,
            fraction: 1.0 / 3.0,
            axis_length: 2.0,
        },
        smooth_k: 0.0,
        local_resolution: 12,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert!((cyl_res.opening_metric.unwrap() - expected_third).abs() < 1e-4);
    assert_eq!(count_boundary_and_non_manifold(&cyl_res.mesh), (0, 0));

    // 3. Fractional sphere cutout (1/2 hemisphere)
    let sph_res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::SphereFraction {
            face_axis: CutoutFaceAxis::PosZ,
            center_uv: [0.0, 0.0],
            radius: 1.0,
            fraction: 0.5,
        },
        smooth_k: 0.0,
        local_resolution: 12,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert!((sph_res.opening_metric.unwrap() - 1.0).abs() < 1e-4);
    assert_eq!(count_boundary_and_non_manifold(&sph_res.mesh), (0, 0));

    // 4. Organic noise-displaced spline cutout
    let org_res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::Organic {
            base: Box::new(OrganicCutoutBase::SplineSwept {
                points: vec![Vec3::new(-0.6, 0.0, 4.8), Vec3::new(0.6, 0.2, 4.8)],
                radii: vec![0.4, 0.25],
            }),
            noise_amplitude: 0.08,
            noise_frequency: 2.0,
            octaves: 3,
            seed: 7,
        },
        smooth_k: 0.04,
        local_resolution: 10,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert_eq!(count_boundary_and_non_manifold(&org_res.mesh), (0, 0));

    // 5. Thin slit cutout enforces local_cell_size <= slit_width / 2
    let slit_res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::ThinSlit {
            curve_points: vec![
                Vec3::new(-0.6, 0.0, 4.9),
                Vec3::new(0.0, 0.15, 4.9),
                Vec3::new(0.6, 0.0, 4.9),
            ],
            slit_width: 0.12,
            depth: 0.25,
        },
        smooth_k: 0.0,
        local_resolution: 16,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert!(slit_res.local_cell_size <= 0.061);
    assert_eq!(count_boundary_and_non_manifold(&slit_res.mesh), (0, 0));
}

#[test]
fn m2_knife_cut_ribbon_relief_roots_and_parametric_blade() {
    // 1. Knife-cut V-Groove & S-curve U-Groove
    let w = resolve_knife_half_width(0.1, None, 90.0).unwrap();
    assert!((w - 0.1).abs() < 1e-5);
    assert!(eval_tapered_groove_depth(0.1, 0.0, 0.15).abs() < 1e-6);
    assert!((eval_tapered_groove_depth(0.1, 0.5, 0.15) - 0.1).abs() < 1e-5);
    let dh_v = eval_groove_displacement(0.0, 0.5, 0.1, 0.05, 0.15, GrooveProfileKind::VGroove, 0.0);
    assert!((dh_v + 0.1).abs() < 1e-5);

    let knife_res = generate_knife_cut_mesh(&KnifeCutParams {
        host_half_extents: Vec3::splat(1.0),
        points_2d: vec![
            Vec2::new(-0.5, -0.3),
            Vec2::new(-0.15, 0.25),
            Vec2::new(0.15, -0.25),
            Vec2::new(0.5, 0.3),
        ],
        profile: GrooveProfileKind::VGroove,
        max_depth: 0.08,
        blade_angle_deg: 60.0,
        tip_taper: 0.15,
        lip_ridge_height: 0.006,
        subdivisions_per_segment: 3,
        ..KnifeCutParams::default()
    })
    .unwrap();
    assert!(knife_res.groove_length > 1.0);
    assert!(!knife_res.mesh.crease_edges.is_empty());
    assert!(knife_res.mesh.triangle_count() < 400);
    assert_eq!(
        count_boundary_and_non_manifold(&knife_res.mesh),
        (0, 0),
        "S-curve knife_cut mesh must be watertight with zero non-manifold edges"
    );
    assert!(
        crate::mesh::validate_mesh_topology(&knife_res.mesh).is_clean,
        "S-curve knife_cut mesh must pass topology validation"
    );
    // SDF fallback evaluates negative inside the carved groove
    let sdf_in = sdf_knife_groove_wedge(
        Vec3::new(0.0, 0.0, 0.99),
        Vec3::splat(1.0),
        CutoutFaceAxis::PosZ,
        &[Vec2::new(-0.5, 0.0), Vec2::new(0.5, 0.0)],
        0.1,
        0.08,
        0.1,
        GrooveProfileKind::VGroove,
    );
    assert!(sdf_in < 0.0);

    // 2. Murray's Law & Surface-Crawling Roots over a cube + Weld Seam + Ridged Noise
    let (r1, r2) = murrays_law_child_radii(0.1, 0.35);
    assert!((r1.powi(3) + r2.powi(3) - 0.1f32.powi(3)).abs() < 1e-6);
    let vein_a = ridged_vein_noise_3d(Vec3::new(0.3, 0.5, 0.7), 2.0, 6.0, 1);
    let vein_b = ridged_vein_noise_3d(Vec3::new(1.1, -0.4, 0.2), 2.0, 6.0, 1);
    assert!(vein_a > 0.0 && vein_a <= 1.0 && vein_b > 0.0 && vein_b <= 1.0);
    assert!(
        (vein_a - vein_b).abs() > 1e-4,
        "ridged_vein_noise_3d must vary spatially"
    );
    assert!(evaluate_slope_lump_mask(Vec3::Y, 30.0));
    assert!(!evaluate_slope_lump_mask(Vec3::X, 30.0));

    let host_cube = generate_beveled_cube_mesh(&BeveledCubeParams {
        half_extents: Vec3::splat(0.5),
        bevel_radius: 0.05,
        edge_segments: 1,
        ..BeveledCubeParams::default()
    })
    .unwrap();
    let root_res = generate_creeping_roots_mesh(
        Some(&host_cube),
        &CreepingRootParams {
            start_point: Vec3::new(0.0, 0.0, 0.5),
            start_direction: Vec3::Y,
            steps: 12,
            branch_depth: 2,
            ..CreepingRootParams::default()
        },
    )
    .unwrap();
    assert!(root_res.branch_count >= 3);
    assert_eq!(count_boundary_and_non_manifold(&root_res.mesh), (0, 0));

    let weld_res = generate_weld_seam_mesh(&WeldSeamParams {
        points: vec![Vec3::new(-0.4, 0.0, 0.5), Vec3::new(0.4, 0.0, 0.5)],
        surface_normal: Vec3::Z,
        base_radius: 0.02,
        ripple_amplitude: 0.25,
        ripple_frequency: 6.0,
        embed_fraction: 0.25,
        radial_sides: 6,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert_eq!(count_boundary_and_non_manifold(&weld_res.mesh), (0, 0));

    // 3. Parametric Blade: all grind & tip styles stay within Low/Mid-Poly budget (~300..1100 tris)
    for (grind, tip) in [
        (BladeGrindKind::Flat, BladeTipKind::DropPoint),
        (
            BladeGrindKind::Hollow { power: 1.8 },
            BladeTipKind::ClipPoint,
        ),
        (BladeGrindKind::Convex { power: 0.6 }, BladeTipKind::Tanto),
        (BladeGrindKind::DoubleEdgeDagger, BladeTipKind::SpearDagger),
    ] {
        let blade = generate_blade_mesh(&BladeParams {
            grind,
            tip,
            fuller: Some(BladeFullerParams::default()),
            serration: Some(BladeSerrationParams::default()),
            ..BladeParams::default()
        })
        .unwrap();
        let tris = blade.triangle_count();
        assert!(
            (250..=1200).contains(&tris),
            "unexpected blade tri count: {tris}"
        );
        assert!(!blade.crease_edges.is_empty());
        assert_eq!(count_boundary_and_non_manifold(&blade), (0, 0));
    }
}

#[test]
fn m3_causal_graph_scene_relations_multihop_cycles_dirty_and_lineage() {
    use crate::character::CharacterRig;
    use crate::command::{Command, HistoryStack};
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;
    use crate::scene::{
        DecalNode, GroupPath, GroupTypeFile, SceneLight, SceneLightKind, SceneState, Transform,
    };

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Build a realistic studio scene: MainGroup -> ChildGroup -> Mesh (palette #4) + Light + Decal + Rig
    let main_gp = GroupPath::studio_group("arena").unwrap();
    let child_gp = main_gp.join("props").unwrap();
    history
        .execute(&mut scene, Command::SetStudioWorkspace(true))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: main_gp.clone(),
                name: "Arena".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: child_gp.clone(),
                name: "Props".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "Pillar".into(),
                    kind: PrimitiveKind::Cube,
                    size: 2.0,
                    material: PaletteIndex::new(4).unwrap(),
                }),
            },
        )
        .unwrap();
    let pillar_id = scene.selected_node.unwrap();

    // Attach prefab metadata, a point light illuminating the pillar, and a decal projecting onto it.
    let mut extras = std::collections::BTreeMap::new();
    extras.insert("prefab".into(), "stone_pillar_v1".into());
    history
        .execute(
            &mut scene,
            Command::SetNodeExtras {
                node_id: pillar_id,
                extras,
            },
        )
        .unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp.clone(),
                parent_node: None,
                command: Box::new(Command::AddLightNode {
                    name: "Torch".into(),
                    light: SceneLight {
                        kind: SceneLightKind::Point,
                        range: 10.0,
                        ..SceneLight::default()
                    },
                    transform: Transform {
                        translation: Vec3::new(0.0, 2.0, 2.0),
                        ..Transform::default()
                    },
                    parent: None,
                }),
            },
        )
        .unwrap();
    let light_id = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp.clone(),
                parent_node: None,
                command: Box::new(Command::AddDecalNode {
                    name: "MossPatch".into(),
                    decal: DecalNode {
                        box_extents: [2.5, 2.5, 2.5],
                        texture_id: Some("moss_albedo".into()),
                        ..DecalNode::default()
                    },
                    transform: Transform {
                        translation: Vec3::new(0.0, 1.0, 0.0),
                        ..Transform::default()
                    },
                    parent: None,
                }),
            },
        )
        .unwrap();
    let decal_id = scene.selected_node.unwrap();

    // Attach rig bone binding
    let rig = CharacterRig::biped_template();
    let root_bone = rig.bones[0].id;
    history
        .execute(&mut scene, Command::SetCharacterRig { rig: Some(rig) })
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::BindNodeToBone {
                node_id: pillar_id,
                bone_id: Some(root_bone),
            },
        )
        .unwrap();

    let graph = CausalGraph::from_scene(&scene);
    assert!(graph.detect_cycles().is_empty());
    assert!(graph.topological_order().is_ok());

    // Multi-hop trace from MaterialSlot(4) inward -> Pillar -> ChildGroup -> MainGroup
    let trace_in = graph
        .trace(
            &CausalEntityId::MaterialSlot(PaletteIndex::new(4).unwrap()),
            TraversalDirection::In,
            3,
            None,
        )
        .unwrap();
    let entities: Vec<&CausalEntityId> = trace_in.nodes.iter().map(|n| &n.entity).collect();
    assert!(entities.contains(&&CausalEntityId::Node(pillar_id)));
    assert!(entities.contains(&&CausalEntityId::ChildGroup(child_gp.as_str().to_string())));
    assert!(entities.contains(&&CausalEntityId::MainGroup(main_gp.as_str().to_string())));

    // Check Illuminates & ProjectsOnto edges
    let pillar_in = graph
        .trace(
            &CausalEntityId::Node(pillar_id),
            TraversalDirection::In,
            1,
            None,
        )
        .unwrap();
    assert!(pillar_in
        .edges
        .iter()
        .any(|e| e.from == CausalEntityId::Node(light_id)
            && e.relation == CausalRelation::Illuminates));
    assert!(pillar_in
        .edges
        .iter()
        .any(|e| e.from == CausalEntityId::Node(decal_id)
            && e.relation == CausalRelation::ProjectsOnto));

    // Dirty propagation from MaterialSlot(4) impacts Pillar, ChildGroup, MainGroup
    let dirty = graph
        .propagate_dirty(
            &[CausalEntityId::MaterialSlot(PaletteIndex::new(4).unwrap())],
            None,
            Some(&scene),
        )
        .unwrap();
    assert!(!dirty.has_cycles);
    assert!(dirty.dirty_nodes.contains(&pillar_id));
    assert!(dirty.dirty_groups.contains(&child_gp.as_str().to_string()));
    assert!(dirty.dirty_groups.contains(&main_gp.as_str().to_string()));

    // Dirty propagation from Light impacts Pillar
    let light_dirty = graph
        .propagate_dirty(&[CausalEntityId::Node(light_id)], None, Some(&scene))
        .unwrap();
    assert!(light_dirty.dirty_nodes.contains(&pillar_id));
    assert!(light_dirty.dirty_lights.contains(&light_id));

    // Cycle detection & non-looping propagation on synthetic cyclic graph
    let mut cyclic = CausalGraph::new();
    let a = CausalEntityId::Prefab("A".into());
    let b = CausalEntityId::Prefab("B".into());
    cyclic.add_edge(a.clone(), CausalRelation::DependsOn, b.clone());
    cyclic.add_edge(b.clone(), CausalRelation::DependsOn, a.clone());
    assert_eq!(cyclic.detect_cycles().len(), 1);
    assert!(cyclic.topological_order().is_err());
    let cyc_dirty = cyclic
        .propagate_dirty(std::slice::from_ref(&a), None, None)
        .unwrap();
    assert!(cyc_dirty.has_cycles);
    assert_eq!(cyc_dirty.impacted_entities.len(), 2);

    // Command lineage captures mutations on pillar_id
    let lineage = extract_command_lineage(&history, Some(&CausalEntityId::Node(pillar_id)));
    assert!(lineage
        .iter()
        .any(|entry| entry.command_kind == "BindNodeToBone"));
}

#[test]
fn m4_deformers_shell_curves_curvature_uv_ik_spring_and_three_point_lights() {
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    let cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);

    // 1. Bend, Twist, Taper, and FFD Lattice
    let bent = deform_mesh_bend(
        &cube,
        &BendDeformParams {
            axis: DeformAxis::Y,
            curve_axis: DeformAxis::X,
            angle_rad: std::f32::consts::FRAC_PI_2,
            origin_fraction: 0.0,
        },
    )
    .unwrap();
    assert_eq!(bent.vertices.len(), cube.vertices.len());
    assert!(bent
        .vertices
        .iter()
        .zip(cube.vertices.iter())
        .any(|(a, b)| a.distance(*b) > 0.05));

    let twisted = deform_mesh_twist(
        &cube,
        &TwistDeformParams {
            axis: DeformAxis::Y,
            max_angle_rad: std::f32::consts::FRAC_PI_2,
            origin_fraction: 0.0,
        },
    )
    .unwrap();
    assert!(twisted
        .vertices
        .iter()
        .zip(cube.vertices.iter())
        .any(|(a, b)| a.distance(*b) > 0.05));

    let tapered = deform_mesh_taper(
        &cube,
        &TaperDeformParams {
            axis: DeformAxis::Y,
            start_scale: 1.0,
            end_scale: 0.25,
            power: 1.0,
        },
    )
    .unwrap();
    let (_, tmax) = tapered.bounds();
    assert!(tmax.x <= 0.51);

    let (bmin, bmax) = cube.bounds();
    let mut ffd = FfdLattice3D::from_bounds_identity(bmin, bmax, [3, 3, 3]).unwrap();
    // Identity FFD preserves points exactly.
    let id_cube = deform_mesh_ffd(&cube, &ffd).unwrap();
    for (a, b) in id_cube.vertices.iter().zip(cube.vertices.iter()) {
        assert!(a.distance(*b) < 1e-4);
    }
    ffd.offset_control_point(2, 2, 2, Vec3::new(0.4, 0.2, 0.0))
        .unwrap();
    let ffd_cube = deform_mesh_ffd(&cube, &ffd).unwrap();
    assert!(ffd_cube.bounds().1.x > cube.bounds().1.x + 0.1);

    // 2. Shell / Solidify (open plane bridges rim cleanly into closed box)
    let plane = create_primitive(PrimitiveKind::Plane, 1.0, PaletteIndex::DEFAULT_ACTIVE);
    let shell = solidify_mesh_shell(
        &plane,
        &ShellSolidifyParams {
            thickness: 0.1,
            offset: -1.0,
            miter_limit: 2.5,
            rim_bridge: true,
            inner_material: None,
        },
    )
    .unwrap();
    assert_eq!(shell.outer_face_count, plane.faces.len());
    assert_eq!(shell.inner_face_count, plane.faces.len());
    assert!(shell.rim_face_count >= 4);

    // 3. Catenary, Helix & Golden-Angle Phyllotaxis
    let cat = sample_catenary_curve(&CatenaryParams {
        start: Vec3::new(-2.0, 2.0, 0.0),
        end: Vec3::new(2.0, 2.0, 0.0),
        sag: 0.5,
        segments: 20,
    })
    .unwrap();
    assert_eq!(cat.len(), 21);
    assert!((cat[0].y - 2.0).abs() < 1e-4);
    assert!((cat[20].y - 2.0).abs() < 1e-4);
    assert!((cat[10].y - 1.5).abs() < 0.03);

    let helix = sample_helix_curve(&HelixParams::default()).unwrap();
    assert_eq!(helix.len(), 49);
    assert!(helix.last().unwrap().y > helix.first().unwrap().y + 1.0);

    let phyllo = generate_phyllotaxis_points(&PhyllotaxisParams {
        count: 32,
        surface: PhyllotaxisSurface::Dome,
        ..PhyllotaxisParams::default()
    })
    .unwrap();
    assert_eq!(phyllo.len(), 32);
    assert!(((phyllo[2].angle_rad - phyllo[1].angle_rad) - GOLDEN_ANGLE_RAD).abs() < 1e-5);

    // 4. Mean Curvature (1/R dimension) & UV Texel Density (`IM-24`, `IM-31`)
    let curv = compute_mesh_mean_curvature(&cube);
    assert_eq!(curv.samples.len(), cube.vertices.len());
    assert_eq!(curv.convex_vertex_count, cube.vertices.len());
    let big_cube = create_primitive(PrimitiveKind::Cube, 2.0, PaletteIndex::DEFAULT_ACTIVE);
    let big_curv = compute_mesh_mean_curvature(&big_cube);
    let ratio_h = big_curv.samples[0].mean_curvature / curv.samples[0].mean_curvature;
    assert!(
        (ratio_h - 0.5).abs() < 1e-3,
        "2x larger cube must have 0.5x mean curvature (m^-1), got ratio={ratio_h}"
    );
    // Mesh without UVs must report uniformity_ratio == 0.0 (not false-positive 1.0).
    let no_uv_rep = analyze_mesh_uv_texel_density(&cube, 512);
    assert_eq!(no_uv_rep.uniformity_ratio, 0.0);

    let mut cube_uv = cube.clone();
    for face in &mut cube_uv.faces {
        face.uvs = vec![[0.0, 0.0], [0.5, 0.0], [0.5, 0.5], [0.0, 0.5]];
    }
    let uv_rep = analyze_mesh_uv_texel_density(&cube_uv, 512);
    assert_eq!(uv_rep.face_count, cube_uv.faces.len());
    assert!(uv_rep.mean_texels_per_meter > 10.0);
    assert!(uv_rep.uniformity_ratio > 0.99);
    assert_eq!(uv_rep.flipped_face_count, 0);

    // 5. Analytic 2-Bone IK & Damped Harmonic Spring
    let ik = solve_analytic_two_bone_ik(
        Vec3::ZERO,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(0.0, -0.6, 0.4),
        Vec3::Z,
    )
    .unwrap();
    assert!(!ik.clamped);
    assert!(ik.end_position.distance(Vec3::new(0.0, -0.6, 0.4)) < 1e-3);

    let mut sp = DampedSpringState3D {
        position: Vec3::ZERO,
        velocity: Vec3::ZERO,
    };
    let sp_params = DampedSpringParams {
        angular_freq_omega: 12.0,
        damping_ratio_zeta: 1.0,
    };
    for _ in 0..30 {
        sp = step_damped_spring_3d(sp, Vec3::new(1.0, 0.0, 0.0), 0.05, &sp_params);
    }
    assert!(sp.position.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-3);

    // 6. 3-Point Studio Light Solver
    let lights = solve_three_point_studio_lights(
        Vec3::splat(-1.0),
        Vec3::splat(1.0),
        Vec3::new(0.0, 1.5, 5.0),
        ThreePointLightPreset::NeutralStudio,
    )
    .unwrap();
    assert!(lights.key.light.intensity > lights.fill.light.intensity);
    let key_xz = Vec2::new(lights.key.direction.x, lights.key.direction.z);
    let rim_xz = Vec2::new(lights.rim.direction.x, lights.rim.direction.z);
    assert!(key_xz.dot(rim_xz) < 0.0);
}

#[test]
fn m5_anatomy_swing_twist_limits_balance_gait_froude_and_dynamic_actions() {
    // 1. Swing-Twist Decomposition & Soft-Limit Clamping (Elbow Hinge 0..+145°)
    let q = Quat::from_euler(glam::EulerRot::XYZ, 0.7, 0.4, -0.3);
    let st = decompose_swing_twist(q, Vec3::Y).unwrap();
    let reconstructed = st.swing * st.twist;
    assert!(q.angle_between(reconstructed) < 1e-3);

    let profiles = anatomical_joint_profiles(AnatomySpecies::Humanoid);
    let elbow = match_anatomical_profile("LeftElbow", &profiles).unwrap();
    // Hyperextension (+45° backward in Tessel's +Y Up, +Z Front convention) must be blocked at <= 0°.
    let bad_elbow = Quat::from_rotation_x(45.0f32.to_radians());
    let clamped = apply_soft_joint_limit(bad_elbow, elbow.twist_axis, &elbow.limit).unwrap();
    assert!(clamped.was_clamped);
    let decomp_after = decompose_swing_twist(clamped.clamped_quat, elbow.twist_axis).unwrap();
    assert!(decomp_after.swing_x_rad <= 1e-3);

    // Coupled anatomical helpers (clavicle, DIP, eye Listing's law, avian wing Z-fold & head hold)
    assert!(compute_clavicle_elevation_deg(135.0) > 10.0);
    assert!((compute_coupled_finger_dip_deg(80.0) - 52.0).abs() < 1e-3);
    let eyes = compute_eye_vergence_and_eyelid(
        Vec3::new(-0.032, 1.65, 0.0),
        Vec3::new(0.032, 1.65, 0.0),
        Vec3::Z,
        Vec3::Y,
        Vec3::new(0.0, 1.85, 1.5),
        0.4,
    )
    .unwrap();
    assert_eq!(eyes.roll_deg, 0.0);
    assert!(eyes.upper_eyelid_pitch_deg > 0.0);
    let (wf_h, wf_u, wf_m) = compute_avian_wing_zfold(1.0);
    assert!(wf_h > 0.0 && wf_u > 0.0 && wf_m < 0.0);
    assert!(
        compute_avian_head_stabilization(0.1, 0.5) > compute_avian_head_stabilization(0.6, 0.5)
    );

    // 2. Center of Mass & Support Polygon
    let bal = evaluate_center_of_mass_balance(
        &[
            MassPoint {
                position: Vec3::new(0.0, 1.0, 0.0),
                mass: 50.0,
            },
            MassPoint {
                position: Vec3::new(0.0, 1.6, 0.0),
                mass: 10.0,
            },
        ],
        &[Vec2::new(-0.18, 0.0), Vec2::new(0.18, 0.0)],
    )
    .unwrap();
    assert!(bal.is_balanced);
    assert!(
        bal.signed_margin_m > 0.04,
        "balanced CoM strictly inside support polygon must have positive margin > 0.04m, got {}",
        bal.signed_margin_m
    );
    let unbal = evaluate_center_of_mass_balance(
        &[MassPoint {
            position: Vec3::new(0.8, 1.0, 0.0),
            mass: 60.0,
        }],
        &[Vec2::new(-0.18, 0.0), Vec2::new(0.18, 0.0)],
    )
    .unwrap();
    assert!(!unbal.is_balanced);
    assert!(
        unbal.signed_margin_m < -0.5,
        "off-balance CoM must report negative signed margin, got {}",
        unbal.signed_margin_m
    );

    // 3. Froude Number Gait Classification & Quadruped/Avian Gait
    assert_eq!(classify_gait_by_froude(1.4, 0.9, 9.81), GaitMode::Walk);
    assert_eq!(classify_gait_by_froude(3.2, 0.9, 9.81), GaitMode::JogTrot);
    assert_eq!(
        classify_gait_by_froude(7.5, 0.9, 9.81),
        GaitMode::SprintGallop
    );

    let q_gallop = evaluate_gait_frame(AnatomySpecies::Quadruped, 9.0, 0.45, 0.25, Some(5.0), 9.81);
    assert_eq!(q_gallop.mode, GaitMode::SprintGallop);
    assert_eq!(q_gallop.limbs.len(), 4);
    assert!(q_gallop.banking_lean_deg.abs() > 5.0);

    // 4. Dynamic Actions (Jump, Side-Hop, Power Slide, Kinetic Strike, Landing Roll, Parkour)
    let jump = solve_jump_ballistics(&JumpBallisticsParams {
        apex_height_m: 0.6,
        horizontal_speed_mps: 4.0,
        start_y: 0.0,
        landing_y: 0.0,
        gravity: 9.81,
    })
    .unwrap();
    assert!(jump.reachable_landing);
    assert!((jump.takeoff_vy_mps - (2.0 * 9.81 * 0.6f32).sqrt()).abs() < 1e-3);
    assert!(jump.horizontal_distance_m > 2.5);

    let slide_ice = evaluate_power_slide(
        0.5,
        &PowerSlideParams {
            initial_speed_mps: 6.0,
            slope_deg: 20.0,
            friction: SurfaceFrictionPreset::Ice,
            gravity: 9.81,
        },
    )
    .unwrap();
    assert!(slide_ice.is_accelerating_downhill);
    assert!(slide_ice.acceleration_mps2 > 0.0);

    let strike = evaluate_kinetic_strike_chain(0.45, &KineticChainParams::default());
    assert_eq!(strike.phase, StrikePhase::Strike);
    assert!(strike.tip_speed_mps > 5.0);

    let roll = evaluate_landing_roll(2.5, 4.0, 0.32);
    assert!(roll.requires_roll);
    assert_eq!(
        classify_parkour_obstacle(0.5, 1.75),
        ObstacleActionKind::StepUp
    );
    assert_eq!(
        classify_parkour_obstacle(1.2, 1.75),
        ObstacleActionKind::Vault
    );
    assert_eq!(
        classify_parkour_obstacle(1.8, 1.75),
        ObstacleActionKind::Mantle
    );
}

#[test]
fn m6_dynamics_foliage_rope_capstan_cloth_facial_gerstner_voronoi_blondel_and_socket_snap() {
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    // 1. Foliage wind sway preserves base (w_pin=0) AND strictly displaces top (`IM-23`)
    let bush = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
    let wind = FoliageWindParams::default();
    let swayed = apply_foliage_sway_to_mesh(&bush, 1.1, &wind).unwrap();
    let (bmin, bmax) = bush.bounds();
    let mut max_top_disp = 0.0f32;
    for (a, b) in bush.vertices.iter().zip(swayed.vertices.iter()) {
        if (a.y - bmin.y).abs() < 1e-4 {
            assert!(a.distance(*b) < 1e-5);
        } else if (a.y - bmax.y).abs() < 1e-4 {
            max_top_disp = max_top_disp.max(a.distance(*b));
        }
    }
    assert!(
        max_top_disp > 1e-3,
        "foliage sway must displace top vertices, got max_top_disp={max_top_disp}"
    );

    // 2. Capstan friction & Verlet Rope/Whip + Tree-Cylinder Wrapping + Bone Chain Bake
    let hold = capstan_holding_tension(10.0, 0.5, std::f32::consts::TAU);
    assert!(hold > 10.0 * 20.0);

    let r_params = VerletRopeParams::default();
    let mut rope =
        VerletRopeState::new_chain(Vec3::new(0.0, 2.5, 0.0), Vec3::X, &r_params).unwrap();
    let tree = [CylinderCollider {
        a: Vec3::new(1.0, 0.0, 0.0),
        b: Vec3::new(1.0, 3.0, 0.0),
        radius: 0.25,
    }];
    let mut frames = vec![rope.positions.clone()];
    for _ in 0..16 {
        step_verlet_rope(
            &mut rope,
            1.0 / 30.0,
            Vec3::new(0.0, 2.5, 0.0),
            Vec3::new(0.0, 0.0, 4.0),
            &[],
            &tree,
            &r_params,
        )
        .unwrap();
        frames.push(rope.positions.clone());
    }
    assert!(rope.positions[0].distance(Vec3::new(0.0, 2.5, 0.0)) < 1e-5);
    let tube =
        build_rope_swept_tube_mesh(&rope.positions, 0.02, 6, PaletteIndex::DEFAULT_ACTIVE).unwrap();
    assert!(tube.triangle_count() >= (rope.positions.len() - 1) * 6 * 2);
    assert_eq!(count_boundary_and_non_manifold(&tube), (0, 0));
    let (bones, clip) = bake_rope_frames_to_bone_chain(&frames, 30.0, "RopeWhip").unwrap();
    assert_eq!(bones.len(), rope.positions.len() - 1);
    assert_eq!(clip.channels.len(), bones.len());

    // 3. Verlet Cloth Grid + Capsule Collision
    let c_params = VerletClothGridParams::default();
    let mut cloth = VerletClothGridState::new_hanging(Vec3::new(0.0, 1.5, 0.0), &c_params).unwrap();
    let cap = [CapsuleCollider {
        a: Vec3::new(0.0, 0.5, 0.02),
        b: Vec3::new(0.0, 1.3, 0.02),
        radius: 0.22,
    }];
    step_verlet_cloth_grid(&mut cloth, 0.032, Vec3::new(0.0, 0.0, 3.0), &cap, &c_params).unwrap();
    for (i, &p) in cloth.positions.iter().enumerate() {
        if cloth.inv_masses[i] > 0.0 {
            let (_, hit) =
                resolve_point_capsule_collision(p, c_params.particle_radius * 0.9, &cap[0]);
            assert!(!hit, "cloth particle penetrated capsule");
        }
    }

    // 4. Facial Micro-Motion (Natural Blink across timeline, Saccades, Jaw, Visemes) (`IM-23`)
    let f_params = FacialMicroMotionParams::default();
    let blink_sample = evaluate_facial_micro_motion(0.035, VisemeKind::A, 1.0, &f_params);
    let open_sample = evaluate_facial_micro_motion(1.0, VisemeKind::A, 1.0, &f_params);
    assert!(blink_sample.blink_weight > 0.3);
    assert!(open_sample.blink_weight < 0.05);
    assert!(blink_sample.jaw_pitch_deg > 20.0 && blink_sample.jaw_pitch_deg <= 35.0);
    assert!((blink_sample.viseme_weights[VisemeKind::A.index()] - 1.0).abs() < 1e-5);
    let mut prev_bw =
        evaluate_facial_micro_motion(0.0, VisemeKind::Neutral, 0.0, &f_params).blink_weight;
    let mut blink_peaks = 0usize;
    let mut in_blink = prev_bw > 0.5;
    for step in 1..=1000 {
        let t = step as f32 * 0.01;
        let bw = evaluate_facial_micro_motion(t, VisemeKind::Neutral, 0.0, &f_params).blink_weight;
        assert!(
            (bw - prev_bw).abs() < 0.35,
            "discontinuous blink jump at t={t}: {prev_bw} -> {bw}"
        );
        if bw > 0.5 && !in_blink {
            blink_peaks += 1;
            in_blink = true;
        } else if bw < 0.1 {
            in_blink = false;
        }
        prev_bw = bw;
    }
    assert!(
        blink_peaks >= 2,
        "expected >=2 natural blinks over 10s, got {blink_peaks}"
    );

    // 5. Gerstner Waves & Archimedes Buoyancy
    let waves = [GerstnerWaveComponent::default()];
    let ws = sample_gerstner_wave(Vec2::new(1.5, 0.5), 0.8, &waves);
    assert!(ws.normal.y > 0.5);
    let buoy = evaluate_archimedes_buoyancy(
        Vec3::new(0.0, -0.3, 0.0),
        Quat::IDENTITY,
        0.8,
        &waves,
        &BuoyancyBodyParams::default(),
    )
    .unwrap();
    assert!(buoy.is_floating);
    assert!(buoy.buoyancy_force_n > 0.0);

    // 6. 3D Voronoi Shatter (watertight shards summing close to host volume)
    let block = create_primitive(PrimitiveKind::Cube, 2.0, PaletteIndex::DEFAULT_ACTIVE);
    let frac = fracture_mesh_voronoi(
        &block,
        &VoronoiFractureParams {
            seed_count: 8,
            impact_point: Some(Vec3::new(0.2, 0.5, 0.2)),
            impact_concentration: 0.7,
            explode_offset: 0.0,
            seed: 99,
            interior_material: PaletteIndex::new(2).unwrap(),
        },
    )
    .unwrap();
    assert_eq!(frac.shards.len(), 8);
    assert_eq!(frac.watertight_shard_count, 8);
    let sum_vol: f32 = frac.shards.iter().map(|s| s.volume).sum();
    assert!(
        (sum_vol - 8.0).abs() < 0.05,
        "Voronoi shard volume conservation failed: {sum_vol}"
    );

    // 7. Blondel's Law Stairs & Modular Socket Snapping
    let (stair_spec, stair_mesh) =
        generate_blondel_stair_mesh(&BlondelStairParams::default()).unwrap();
    assert!((stair_spec.blondel_value_m - 0.63).abs() <= 0.03);
    assert!(stair_spec.walkable_by_character);
    assert!(stair_spec.step_count >= 10);
    assert_eq!(
        count_boundary_and_non_manifold(&stair_mesh),
        (0, 0),
        "Blondel stair mesh must be watertight with zero non-manifold edges"
    );
    assert!(
        crate::mesh::validate_mesh_topology(&stair_mesh).is_clean,
        "Blondel stair mesh must pass full topology validation (no zero-area degenerate cheeks)"
    );

    let src_sock = ModularSocket {
        name: "PortA".into(),
        position: Vec3::new(0.0, 0.0, -1.0),
        forward: Vec3::NEG_Z,
        up: Vec3::Y,
    };
    let dst_sock = ModularSocket {
        name: "PortB".into(),
        position: Vec3::new(4.0, 0.0, 2.0),
        forward: Vec3::X,
        up: Vec3::Y,
    };
    let snap = compute_socket_snap_transform(&src_sock, &dst_sock, true).unwrap();
    assert!(snap.gap_distance_m < 1e-4);
    assert!(snap.alignment_error_rad < 1e-4);
}

#[test]
fn te3_beveled_cube_thin_elongated_parts_pass_validate_topology() {
    let cases = [
        (Vec3::new(0.032, 0.044, 0.0032), 0.001_f32),
        (Vec3::new(0.032, 0.044, 0.0032), 0.12_f32),
        (Vec3::new(0.0042, 0.0032, 0.058), 0.001_f32),
        (Vec3::new(0.0042, 0.0032, 0.058), 0.12_f32),
    ];
    for (half_extents, bevel_radius) in cases {
        let mesh = generate_beveled_cube_mesh(&BeveledCubeParams {
            center: Vec3::ZERO,
            half_extents,
            bevel_radius,
            profile_k: 2.0,
            edge_segments: 3,
            ..BeveledCubeParams::default()
        })
        .unwrap();
        let topo = crate::mesh::validate_mesh_topology(&mesh);
        assert_eq!(
            count_boundary_and_non_manifold(&mesh),
            (0, 0),
            "beveled_cube must remain watertight for {half_extents:?} r={bevel_radius}"
        );
        assert_eq!(
            topo.degenerate_normals, 0,
            "expected 0 degenerate_normals for {half_extents:?} r={bevel_radius}"
        );
        assert_eq!(
            topo.sliver_triangles, 0,
            "expected 0 sliver_triangles for {half_extents:?} r={bevel_radius}"
        );
        assert!(
            topo.is_clean,
            "expected is_clean=true for {half_extents:?} r={bevel_radius}: {topo:?}"
        );
    }
}

#[test]
fn r1_im01_to_im07_m1_math_regressions() {
    use std::f32::consts::FRAC_PI_2;

    // IM-01: ray_aabb & ray_obb must NOT produce phantom hits when starting inside with short max_t.
    let big_box = Aabb3::new(Vec3::splat(-10.0), Vec3::splat(10.0)).unwrap();
    let inside_ray = Ray3::new(Vec3::ZERO, Vec3::Z).unwrap();
    assert!(
        ray_aabb(inside_ray, &big_box, 1.0).is_none(),
        "interior ray with max_t < exit distance must not report a phantom hit"
    );
    let (t_exit, n_exit) = ray_aabb(inside_ray, &big_box, 15.0).expect("must hit exit face");
    assert!((t_exit - 10.0).abs() < 1e-4);
    assert!((n_exit - Vec3::NEG_Z).length() < 1e-4);

    let big_obb = Obb3::new(Vec3::ZERO, Vec3::splat(10.0), Quat::from_rotation_y(0.4)).unwrap();
    assert!(ray_obb(inside_ray, &big_obb, 1.0).is_none());
    assert!(line_of_sight_clear(
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, 1.0),
        &[RayPrimitive::Aabb {
            aabb: big_box,
            tag: 1,
        }]
    ));

    // IM-02: ray_capsule must ignore interior endcap dome and detect outer cylinder/cap exits.
    let cap_a = Vec3::new(0.0, 0.0, 0.0);
    let cap_b = Vec3::new(0.0, 1.0, 0.0);
    let cap_r = 0.5;
    let from_cap_a = Ray3::new(Vec3::new(0.0, -0.1, 0.0), Vec3::Y).unwrap();
    assert!(
        ray_capsule(from_cap_a, cap_a, cap_b, cap_r, 1.0).is_none(),
        "ray inside cap A toward cylinder must not hit pa's internal dome"
    );
    let (t_cap_exit, n_cap_exit) =
        ray_capsule(from_cap_a, cap_a, cap_b, cap_r, 10.0).expect("must exit outer cap B");
    assert!((t_cap_exit - 1.6).abs() < 1e-4, "got t={t_cap_exit}");
    assert!((n_cap_exit - Vec3::Y).length() < 1e-4);

    let from_cyl_body = Ray3::new(Vec3::new(0.0, 0.5, 0.0), Vec3::X).unwrap();
    assert!(ray_capsule(from_cyl_body, cap_a, cap_b, cap_r, 0.2).is_none());
    let (t_wall, n_wall) =
        ray_capsule(from_cyl_body, cap_a, cap_b, cap_r, 10.0).expect("must exit cylinder wall");
    assert!((t_wall - 0.5).abs() < 1e-4);
    assert!((n_wall - Vec3::X).length() < 1e-4);

    // IM-03: dda_3d_voxel_traverse never probes is_solid outside bounds; nearest matches any at max_t.
    let mut oob_probed = false;
    let bounds = ([0, 0, 0], [4, 4, 4]);
    let _ = dda_3d_voxel_traverse(
        Ray3::new(Vec3::new(5.0, 2.5, 2.5), Vec3::X).unwrap(),
        1.0,
        Some(bounds),
        32,
        |x, y, z| {
            if !(0..=4).contains(&x) || !(0..=4).contains(&y) || !(0..=4).contains(&z) {
                oob_probed = true;
            }
            true
        },
    );
    assert!(!oob_probed, "DDA must never call is_solid outside bounds");

    let exact_plane = [RayPrimitive::Plane {
        point: Vec3::new(0.0, 0.0, 0.0),
        normal: Vec3::Z,
        tag: 7,
    }];
    let r_exact = Ray3::new(Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z).unwrap();
    assert!(cast_ray_primitives_any(r_exact, &exact_plane, 5.0));
    let near_exact =
        cast_ray_primitives_nearest(r_exact, &exact_plane, 5.0).expect("must hit at exact max_t");
    assert_eq!(near_exact.tag, 7);
    assert!((near_exact.distance - 5.0).abs() < 1e-5);

    // IM-04: sub-millimeter perpendicular segments intersect accurately.
    let hit_submm = segments_intersect_2d(
        Vec2::new(0.0, 0.0),
        Vec2::new(8e-4, 0.0),
        Vec2::new(4e-4, -4e-4),
        Vec2::new(4e-4, 4e-4),
    )
    .expect("sub-mm perpendicular segments must intersect");
    assert!(hit_submm.distance(Vec2::new(4e-4, 0.0)) < 1e-6);
    assert!(segments_intersect_2d(
        Vec2::new(0.0, 0.0),
        Vec2::new(8e-4, 0.0),
        Vec2::new(0.0, 2e-4),
        Vec2::new(8e-4, 2e-4),
    )
    .is_none());

    // IM-05: safe_normal_matrix & world_to_local_point support sub-5mm uniform scale (2mm),
    // and euler_deg_to_quat maps [rx, ry, rz] to the requested EulerRot axes properly.
    let tiny_scale = Mat4::from_scale(Vec3::splat(0.002));
    let tiny_nmat = safe_normal_matrix(tiny_scale).expect("2mm uniform scale must succeed");
    let n_up = transform_normal_safe(tiny_nmat, Vec3::Y).unwrap();
    assert!((n_up - Vec3::Y).length() < 1e-5);
    let lp_tiny = world_to_local_point(tiny_scale, Vec3::new(0.002, 0.004, 0.006)).unwrap();
    assert!((lp_tiny - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-3);

    for order in [
        EulerRot::XYZ,
        EulerRot::YXZ,
        EulerRot::ZXY,
        EulerRot::ZYX,
        EulerRot::XZY,
        EulerRot::YZX,
    ] {
        let q_y90 = euler_deg_to_quat(Vec3::new(0.0, 90.0, 0.0), order).unwrap();
        assert!(
            q_y90.angle_between(Quat::from_rotation_y(FRAC_PI_2)) < 1e-4,
            "90 deg Y rotation failed for {order:?}"
        );
        let back = quat_to_euler_deg(q_y90, order).unwrap();
        assert!(
            (back - Vec3::new(0.0, 90.0, 0.0)).length() < 1e-3,
            "quat_to_euler_deg failed for {order:?}: got {back:?}"
        );
    }

    // IM-06: terrain edge normal, cliff drop / mid-segment obstacle walkability, Ramp NaN guard,
    // and anisotropic hydraulic erosion.
    let mut ramp = TerrainGrid::new(Vec2::ZERO, Vec2::new(10.0, 10.0), 11, 11, 0.0).unwrap();
    for r in 0..ramp.rows {
        for c in 0..ramp.cols {
            ramp.heights[r * ramp.cols + c] = r as f32 * 0.5;
        }
    }
    let edge_frame = ramp.sample_surface_frame(5.0, 0.0);
    assert!(
        (edge_frame.slope_deg - 26.565).abs() < 0.2,
        "edge slope was halved: {}",
        edge_frame.slope_deg
    );

    // Mid-segment wall between two flat endpoints must fail walkability.
    let mut walled = TerrainGrid::new(Vec2::ZERO, Vec2::new(10.0, 10.0), 11, 11, 0.0).unwrap();
    for c in 0..walled.cols {
        walled.heights[5 * walled.cols + c] = 4.0;
    }
    let cross_wall = walled
        .check_walkability(Vec2::new(5.0, 2.0), Vec2::new(5.0, 8.0), 35.0, 0.4)
        .unwrap();
    assert!(!cross_wall.walkable && cross_wall.is_cliff);

    // Sheer downward drop must also be flagged as cliff/unwalkable.
    let mut cliff = TerrainGrid::new(Vec2::ZERO, Vec2::new(10.0, 10.0), 11, 11, 0.0).unwrap();
    for r in 0..5 {
        for c in 0..cliff.cols {
            cliff.heights[r * cliff.cols + c] = 5.0;
        }
    }
    let drop_res = cliff
        .check_walkability(Vec2::new(5.0, 4.0), Vec2::new(5.0, 5.0), 35.0, 0.4)
        .unwrap();
    assert!(!drop_res.walkable && drop_res.is_cliff);

    // Ramp brush rejects NaN endpoints.
    assert!(cliff
        .apply_brush(
            Vec2::new(5.0, 5.0),
            2.0,
            1.0,
            EasingKind::Linear,
            TerrainBrushKind::Ramp {
                start_xz: Vec2::new(f32::NAN, 0.0),
                start_h: 0.0,
                end_xz: Vec2::new(1.0, 1.0),
                end_h: 1.0,
            },
        )
        .is_err());

    // Anisotropic grid hydraulic erosion stays finite and moves sediment downhill.
    let mut aniso = TerrainGrid::new(Vec2::ZERO, Vec2::new(20.0, 5.0), 11, 11, 0.0).unwrap();
    let sp = aniso.cell_spacing();
    for r in 0..aniso.rows {
        for c in 0..aniso.cols {
            let x = c as f32 * sp.x;
            let z = r as f32 * sp.y;
            aniso.heights[r * aniso.cols + c] = x * 0.25 + z * 0.5;
        }
    }
    let before_aniso = aniso.heights.clone();
    aniso
        .apply_hydraulic_erosion(120, 7, 0.2, 4.0, 0.3, 0.3)
        .unwrap();
    assert!(aniso.heights.iter().all(|h| h.is_finite()));
    assert!(aniso
        .heights
        .iter()
        .zip(before_aniso.iter())
        .any(|(a, b)| (a - b).abs() > 1e-4));

    // IM-07: inverse_lerp NaN guard, unbounded SpatialHashGrid3D query, exact OBB skew clearance,
    // and deduplicated footprint_coverage_ratio_xz.
    assert_eq!(inverse_lerp(0.0, 10.0, f32::NAN), 0.0);
    assert_eq!(smoothstep(0.0, 10.0, f32::NAN), 0.0);

    let mut hash_grid = SpatialHashGrid3D::new(0.1).unwrap();
    hash_grid
        .insert_point(Vec3::new(1.0, 2.0, 3.0), 42usize)
        .unwrap();
    assert_eq!(hash_grid.query_radius(Vec3::ZERO, 1e6), vec![&42usize]);
    let huge_aabb = Aabb3::new(Vec3::splat(-1e6), Vec3::splat(1e6)).unwrap();
    assert_eq!(hash_grid.query_aabb(&huge_aabb), vec![&42usize]);

    // Skew edge-to-edge OBB pair: exact separation between two bars rotated 45° & -45° in XZ,
    // separated vertically by 1.0 along Y (half-extents [2.0, 0.25, 0.25] => vertical gap = 0.5).
    let bar_a = Obb3::new(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2.0, 0.25, 0.25),
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_4),
    )
    .unwrap();
    let bar_b = Obb3::new(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(2.0, 0.25, 0.25),
        Quat::from_rotation_y(-std::f32::consts::FRAC_PI_4),
    )
    .unwrap();
    let skew_rep = obb_clearance_and_penetration(&bar_a, &bar_b);
    assert!(!skew_rep.overlaps);
    assert!(
        (skew_rep.clearance - 0.5).abs() < 1e-4,
        "skew OBB clearance mismatch: {}",
        skew_rep.clearance
    );

    // Overlapping footprints must be deduplicated in footprint_coverage_ratio_xz.
    let fp_a = Aabb2::new(Vec2::new(0.0, 0.0), Vec2::new(2.0, 2.0)).unwrap();
    let fp_b = Aabb2::new(Vec2::new(1.0, 0.0), Vec2::new(3.0, 2.0)).unwrap();
    let cov_overlap = footprint_coverage_ratio_xz(&[fp_a, fp_b], 10.0);
    assert!((cov_overlap - 0.6).abs() < 1e-5, "got {cov_overlap}");
    let cov_dup = footprint_coverage_ratio_xz(&[fp_a, fp_a], 10.0);
    assert!((cov_dup - 0.4).abs() < 1e-5, "got {cov_dup}");
}

#[test]
fn r2_im08_to_im15_m2_m3_math_regressions() {
    use crate::command::{Command, HistoryStack};
    use crate::mesh::{validate_mesh_topology, MeshBvh, PrimitiveKind};
    use crate::palette::PaletteIndex;
    use crate::scene::{
        GroupPath, GroupTypeFile, SceneLight, SceneLightKind, SceneState, Transform,
    };

    // IM-08: ThinSlit SDF must carve a true narrow slot (width=0.08, depth=0.50) without a
    // concentric outer pipe or floating solid core, and local_cell_size must reflect actual spacing.
    let slit_cutout = SdfCutoutKind::ThinSlit {
        curve_points: vec![Vec3::new(-0.5, 0.0, 5.0), Vec3::new(0.5, 0.0, 5.0)],
        slit_width: 0.08,
        depth: 0.50,
    };
    let host_ext = Vec3::splat(5.0);
    // Inside slit centerline at depth 0.25 below face (+Z=5.0 -> z=4.75): negative (carved).
    assert!(eval_sdf_cutout(Vec3::new(0.0, 0.0, 4.75), host_ext, &slit_cutout) < 0.0);
    // Outside slit laterally by y=0.20 (well outside half_w=0.04, even at old pipe radius ~0.21): positive!
    assert!(
        eval_sdf_cutout(Vec3::new(0.0, 0.20, 4.95), host_ext, &slit_cutout) > 0.10,
        "ThinSlit must not carve a concentric pipe at lateral offset 0.20"
    );
    // Below depth (z=4.35, depth=0.65 > 0.50): positive (not carved).
    assert!(eval_sdf_cutout(Vec3::new(0.0, 0.0, 4.35), host_ext, &slit_cutout) > 0.10);

    // IM-08 / #24: Long thin slit must never silently violate Nyquist `local_cell_size <= slit_width / 2`:
    // under the default 65,536 triangle guard an 8 m × 0.04 m slit returns PolycountGuardExceeded,
    // under a raised triangle cap it succeeds with exact Nyquist spacing & watertight manifold topology,
    // and an ultra-fine slit exceeding MAX_SDF_LOCAL_CELLS fails fast before field allocation.
    let long_slit_default_cap = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::ThinSlit {
            curve_points: vec![Vec3::new(-4.0, 0.0, 5.0), Vec3::new(4.0, 0.0, 5.0)],
            slit_width: 0.04,
            depth: 0.20,
        },
        smooth_k: 0.0,
        local_resolution: 24,
        material: PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    });
    assert!(
        matches!(
            long_slit_default_cap,
            Err(crate::error::CoreError::PolycountGuardExceeded { .. })
        ),
        "8m ThinSlit exceeding default triangle cap must error instead of silently violating Nyquist"
    );

    let long_slit = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::ThinSlit {
            curve_points: vec![Vec3::new(-4.0, 0.0, 5.0), Vec3::new(4.0, 0.0, 5.0)],
            slit_width: 0.04,
            depth: 0.20,
        },
        smooth_k: 0.0,
        local_resolution: 24,
        material: PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: Some(120_000),
    })
    .unwrap();
    assert!(
        long_slit.local_cell_size <= 0.02 + 1e-5,
        "ThinSlit must enforce Nyquist local_cell_size <= slit_width/2 (0.02), got {}",
        long_slit.local_cell_size
    );
    assert_eq!(count_boundary_and_non_manifold(&long_slit.mesh), (0, 0));
    assert!(validate_mesh_topology(&long_slit.mesh).is_clean);

    let over_budget_slit = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(5.0),
        cutout: SdfCutoutKind::ThinSlit {
            curve_points: vec![Vec3::new(-4.0, 0.0, 5.0), Vec3::new(4.0, 0.0, 5.0)],
            slit_width: 0.004,
            depth: 0.50,
        },
        smooth_k: 0.0,
        local_resolution: 24,
        material: PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    });
    assert!(
        matches!(
            over_budget_slit,
            Err(crate::error::CoreError::PolycountGuardExceeded { .. })
        ),
        "ThinSlit exceeding safe grid budget must fail explicitly rather than silently violating Nyquist"
    );

    // IM-09: S-curve knife cut must be 100% watertight, manifold, and free of overlapping top-face wrap triangles.
    let knife_s = generate_knife_cut_mesh(&KnifeCutParams {
        host_half_extents: Vec3::splat(1.0),
        points_2d: vec![
            Vec2::new(-0.55, -0.35),
            Vec2::new(-0.18, 0.30),
            Vec2::new(0.18, -0.30),
            Vec2::new(0.55, 0.35),
        ],
        profile: GrooveProfileKind::VGroove,
        max_depth: 0.08,
        blade_angle_deg: 60.0,
        tip_taper: 0.15,
        lip_ridge_height: 0.004,
        subdivisions_per_segment: 3,
        ..KnifeCutParams::default()
    })
    .unwrap();
    assert_eq!(
        count_boundary_and_non_manifold(&knife_s.mesh),
        (0, 0),
        "S-curve knife cut must be strictly watertight & manifold"
    );
    let topo = validate_mesh_topology(&knife_s.mesh);
    assert_eq!(topo.non_manifold_edges, 0);
    // Projected top-face area (+Z faces) must closely match host top face area (4.0 m^2) — no wrap-around overlap!
    let top_proj_area: f32 = knife_s
        .mesh
        .faces
        .iter()
        .map(|f| {
            let mut area = 0.0_f32;
            let p0 = knife_s.mesh.vertices[f.vertices[0]];
            for k in 1..(f.vertices.len() - 1) {
                let p1 = knife_s.mesh.vertices[f.vertices[k]];
                let p2 = knife_s.mesh.vertices[f.vertices[k + 1]];
                let c = (p1 - p0).cross(p2 - p0);
                if c.z > 0.0 {
                    area += 0.5 * c.z;
                }
            }
            area
        })
        .sum();
    assert!(
        (top_proj_area - 4.0).abs() < 0.08,
        "S-curve top-face projected area {top_proj_area} indicates self-overlapping triangles (expected ~4.0)"
    );

    // IM-12: Surface veins use eval_vein_profile, BVH closest_point matches brute force, and
    // triplanar emboss varies across Z on +/-X faces (no XY streaking).
    let host_box = generate_beveled_cube_mesh(&BeveledCubeParams {
        half_extents: Vec3::splat(0.6),
        bevel_radius: 0.06,
        edge_segments: 2,
        ..BeveledCubeParams::default()
    })
    .unwrap();
    let bvh = MeshBvh::from_mesh(&host_box);
    let q_pt = Vec3::new(1.2, 0.15, -0.2);
    let (cp_bvh, _) = bvh.closest_point(q_pt).unwrap();
    let (cp_pub, _) = closest_point_on_mesh(&host_box, q_pt).unwrap();
    assert!(cp_bvh.distance(cp_pub) < 1e-4);

    let root_params = CreepingRootParams {
        start_point: Vec3::new(0.0, 0.0, 0.6),
        start_direction: Vec3::Y,
        steps: 8,
        branch_depth: 1,
        ..CreepingRootParams::default()
    };
    let roots_mesh = generate_creeping_roots_mesh(Some(&host_box), &root_params).unwrap();
    let veins_mesh =
        generate_surface_veins_mesh(Some(&host_box), &root_params, VeinProfileKind::Cosine)
            .unwrap();
    assert_eq!(count_boundary_and_non_manifold(&veins_mesh.mesh), (0, 0));
    assert!(
        roots_mesh
            .mesh
            .vertices
            .iter()
            .zip(veins_mesh.mesh.vertices.iter())
            .any(|(a, b)| a.distance(*b) > 1e-4),
        "veins mesh must differ from circular roots via eval_vein_profile"
    );

    // Emboss on a mesh without authored UVs: two vertices on +X face with same (x, y) and different z
    // must receive different displacements when mask depends on u (mapped to z via triplanar).
    let side_plane = crate::mesh::PolyMesh::from_geometry(
        vec![
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 0.0),
        ],
        vec![crate::mesh::Face::new(
            vec![0, 1, 2, 3],
            PaletteIndex::DEFAULT_ACTIVE,
        )],
    );
    let embossed = apply_height_emboss_to_mesh(&side_plane, 0.2, |uv| uv.x).unwrap();
    assert!(
        (embossed.vertices[1].x - embossed.vertices[0].x).abs() > 0.15,
        "triplanar emboss on +X face must vary with Z instead of streaking along XY"
    );

    // IM-13: Blade validates guard/handle finiteness, resolves Nyquist serration & fuller depth,
    // and enforces exact final max_triangles.
    assert!(generate_blade_mesh(&BladeParams {
        handle_length: f32::NAN,
        ..BladeParams::default()
    })
    .is_err());
    assert!(generate_blade_mesh(&BladeParams {
        guard_half_extents: Vec3::new(f32::INFINITY, 0.02, 0.01),
        ..BladeParams::default()
    })
    .is_err());
    let blade_plain = generate_blade_mesh(&BladeParams {
        include_guard: false,
        include_handle: false,
        fuller: None,
        serration: None,
        ..BladeParams::default()
    })
    .unwrap();
    let blade_feat = generate_blade_mesh(&BladeParams {
        include_guard: false,
        include_handle: false,
        fuller: Some(BladeFullerParams::default()),
        serration: Some(BladeSerrationParams::default()),
        ..BladeParams::default()
    })
    .unwrap();
    assert!(
        blade_feat.vertices.len() > blade_plain.vertices.len(),
        "Nyquist serration + fuller stops must enrich blade stations at default segments"
    );
    assert!(generate_blade_mesh(&BladeParams {
        max_triangles: Some(50),
        ..BladeParams::default()
    })
    .is_err());

    // IM-14: bevel_cube_normal_with_k varies with profile_k, beveled_cube has UVs, half_cylinder n=2 adapts smooth angle.
    let p_edge = bevel_cube_point(Vec3::new(1.0, 0.96, 0.0), Vec3::ONE, 0.2, 2.0);
    let n_k1 = bevel_cube_normal_with_k(p_edge, Vec3::ONE, 0.2, 1.0, Vec3::X);
    let n_k4 = bevel_cube_normal_with_k(p_edge, Vec3::ONE, 0.2, 4.0, Vec3::X);
    assert!(
        n_k1.angle_between(n_k4) > 0.15,
        "bevel_cube_normal_with_k must depend on profile_k"
    );
    assert!(
        host_box
            .faces
            .iter()
            .all(|f| f.uvs.len() == f.vertices.len()),
        "beveled_cube faces must carry UVs"
    );
    let hc_n2 = generate_half_cylinder_mesh(&HalfCylinderParams {
        radial_subdivisions: 2,
        ..HalfCylinderParams::default()
    })
    .unwrap();
    assert!(hc_n2.auto_smooth_angle_deg.unwrap_or(0.0) >= 70.0);

    // IM-11 & IM-15: CausalGraph downward group propagation, exhaustive Command lineage,
    // overlapping elementary cycles, and Spot light hitting a large wall.
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let main_gp = GroupPath::studio_group("castle").unwrap();
    let child_gp = main_gp.join("walls").unwrap();
    history
        .execute(&mut scene, Command::SetStudioWorkspace(true))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: main_gp.clone(),
                name: "Castle".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: child_gp.clone(),
                name: "Walls".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "BigWall".into(),
                    kind: PrimitiveKind::Cube,
                    size: 20.0,
                    material: PaletteIndex::new(4).unwrap(),
                }),
            },
        )
        .unwrap();
    let wall_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeVisibility {
                node_id: wall_id,
                visible: true,
            },
        )
        .unwrap();
    // Place narrow Spot light pointing directly into BigWall's face near an edge while center & closest corner sit outside cone.
    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp.clone(),
                parent_node: None,
                command: Box::new(Command::AddLightNode {
                    name: "NarrowSpot".into(),
                    light: SceneLight {
                        kind: SceneLightKind::Spot,
                        range: 12.0,
                        inner_cone_deg: 5.0,
                        outer_cone_deg: 8.0,
                        ..SceneLight::default()
                    },
                    transform: Transform {
                        translation: Vec3::new(6.0, 6.0, 14.0),
                        rotation: Quat::IDENTITY, // glTF spot forward = -Z -> hits BigWall at (6, 6, 10)
                        scale: Vec3::ONE,
                    },
                    parent: None,
                }),
            },
        )
        .unwrap();
    let spot_id = scene.selected_node.unwrap();

    let graph = CausalGraph::from_scene(&scene);
    // Downward impact from MainGroup & ChildGroup must include member nodes!
    let main_dirty = graph
        .propagate_dirty(
            &[CausalEntityId::MainGroup(main_gp.as_str().to_string())],
            None,
            Some(&scene),
        )
        .unwrap();
    assert!(
        main_dirty.dirty_nodes.contains(&wall_id),
        "MainGroup mutation must impact member node BigWall"
    );
    assert!(main_dirty
        .dirty_groups
        .contains(&child_gp.as_str().to_string()));

    // Spot light must illuminate BigWall even when center & closest corner lie outside narrow 8° cone.
    let spot_dirty = graph
        .propagate_dirty(&[CausalEntityId::Node(spot_id)], None, Some(&scene))
        .unwrap();
    assert!(
        spot_dirty.dirty_nodes.contains(&wall_id),
        "Narrow Spot light hitting BigWall face must create Illuminates edge"
    );

    // Exhaustive command lineage captures SetNodeVisibility and CreateStudioGroup (not "Command").
    let wall_lineage =
        extract_command_lineage_for_entities(&history, Some(&[CausalEntityId::Node(wall_id)]));
    assert!(wall_lineage
        .iter()
        .any(|e| e.command_kind == "SetNodeVisibility"));
    assert!(wall_lineage.iter().all(|e| e.command_kind != "Command"));

    // Overlapping elementary cycles sharing node A: A->B->A and A->C->A must both be detected.
    let mut multi_cyc = CausalGraph::new();
    let a = CausalEntityId::Prefab("A".into());
    let b = CausalEntityId::Prefab("B".into());
    let c = CausalEntityId::Prefab("C".into());
    multi_cyc.add_edge(a.clone(), CausalRelation::DependsOn, b.clone());
    multi_cyc.add_edge(b.clone(), CausalRelation::DependsOn, a.clone());
    multi_cyc.add_edge(a.clone(), CausalRelation::DependsOn, c.clone());
    multi_cyc.add_edge(c.clone(), CausalRelation::DependsOn, a.clone());
    let cycles = multi_cyc.detect_cycles();
    assert_eq!(
        cycles.len(),
        2,
        "expected 2 overlapping elementary cycles, got {cycles:?}"
    );
}

#[test]
fn r3_im24_to_im29_m4_m5_math_regressions() {
    use crate::character::CharacterRig;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    // IM-24a: Mean Curvature must scale as 1/R (sphere R=2 has 0.5x curvature of sphere R=1, not 4x!).
    let sph_r1 = generate_quad_sphere_mesh(&QuadSphereParams {
        radius: 1.0,
        subdivisions: 4,
        ..QuadSphereParams::default()
    })
    .unwrap();
    let sph_r2 = generate_quad_sphere_mesh(&QuadSphereParams {
        radius: 2.0,
        subdivisions: 4,
        ..QuadSphereParams::default()
    })
    .unwrap();
    let c1 = compute_mesh_mean_curvature(&sph_r1);
    let c2 = compute_mesh_mean_curvature(&sph_r2);
    assert!(
        (c1.mean_abs_curvature - 1.0).abs() < 0.15,
        "unit sphere curvature should be ~1.0 (1/m), got {}",
        c1.mean_abs_curvature
    );
    assert!(
        (c2.mean_abs_curvature - 0.5).abs() < 0.10,
        "R=2 sphere curvature should be ~0.5 (1/m), got {}",
        c2.mean_abs_curvature
    );
    assert!(
        ((c1.mean_abs_curvature / c2.mean_abs_curvature) - 2.0).abs() < 0.05,
        "curvature must scale strictly inversely with radius"
    );
    // Tiny 2cm beveled prop must still produce visible [0,1] edge-wear convexity_mask.
    let tiny_prop = generate_beveled_cube_mesh(&BeveledCubeParams {
        half_extents: Vec3::splat(0.01),
        bevel_radius: 0.002,
        edge_segments: 2,
        ..BeveledCubeParams::default()
    })
    .unwrap();
    let c_tiny = compute_mesh_mean_curvature(&tiny_prop);
    assert!(
        c_tiny.samples.iter().any(|s| s.convexity_mask > 0.2),
        "tiny 2cm prop convexity_mask must remain scale-invariant"
    );

    // IM-24b: Mesh without UVs must report uniformity_ratio == 0.0 and stretch_ratio == 0.0 (not 1.0).
    let no_uv_cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
    let mut stripped = no_uv_cube.clone();
    for f in &mut stripped.faces {
        f.uvs.clear();
    }
    let uv_missing = analyze_mesh_uv_texel_density(&stripped, 512);
    assert!(!uv_missing.has_uvs);
    assert_eq!(uv_missing.missing_uv_face_count, stripped.faces.len());
    assert_eq!(uv_missing.uniformity_ratio, 0.0);
    assert_eq!(uv_missing.max_stretch_ratio, 0.0);
    assert_eq!(uv_missing.out_of_bounds_face_count, 0);

    // IM-25a: Balanced CoM strictly inside support polygon must have signed_margin_m > 0.0.
    let bal = evaluate_center_of_mass_balance(
        &[MassPoint {
            position: Vec3::new(0.0, 1.0, 0.0),
            mass: 60.0,
        }],
        &[Vec2::new(-0.2, 0.0), Vec2::new(0.2, 0.0)],
    )
    .unwrap();
    assert!(bal.is_balanced);
    assert!(
        (bal.signed_margin_m - 0.06).abs() < 1e-4,
        "expected positive margin ~0.06m inside bipedal corridor, got {}",
        bal.signed_margin_m
    );

    // IM-25b: swing_basis_for_axis(Y) aligns +Z with EulerRot::XYZ so asymmetric Z limits match!
    let profiles = anatomical_joint_profiles(AnatomySpecies::Humanoid);
    let shoulder = match_anatomical_profile("LeftUpperArm", &profiles).unwrap();
    let q_pos_z = Quat::from_rotation_z(60.0f32.to_radians());
    let cl_pos_z = apply_soft_joint_limit(q_pos_z, shoulder.twist_axis, &shoulder.limit).unwrap();
    assert!(
        !cl_pos_z.was_clamped,
        "positive +60 deg Z must lie inside +150 deg limit"
    );

    // Forearm profile is reachable and locks sideways Y swing without halving valid -X flexion!
    let forearm = match_anatomical_profile("LeftForearm", &profiles).unwrap();
    assert_eq!(forearm.joint_key, "forearm");
    let q_forearm = Quat::from_euler(
        glam::EulerRot::XYZ,
        -60.0f32.to_radians(),
        0.0,
        20.0f32.to_radians(),
    );
    let cl_fa = apply_soft_joint_limit(q_forearm, forearm.twist_axis, &forearm.limit).unwrap();
    assert!(cl_fa.was_clamped);
    let d_fa = decompose_swing_twist(cl_fa.clamped_quat, forearm.twist_axis).unwrap();
    assert!(
        (d_fa.swing_x_rad.to_degrees() + 60.0).abs() < 4.0,
        "locking swing_y=0 must not halve valid -60 deg flexion: got {} deg",
        d_fa.swing_x_rad.to_degrees()
    );
    assert!(d_fa.swing_y_rad.abs() < 1e-3);

    // IM-26: humanoid_template LeftCalf/RightCalf bend in gait & jump; 7-bone biped_template animates!
    let hum = CharacterRig::humanoid_template();
    let (hum_gait, _) =
        bake_rational_gait_clip(&hum, AnatomySpecies::Humanoid, 3.2, 0.9, 1.0, 12, "HumJog")
            .unwrap();
    let left_calf_id = hum.bones.iter().find(|b| b.name == "LeftCalf").unwrap().id;
    let calf_ch = hum_gait
        .channels
        .iter()
        .find(|c| c.bone_id == left_calf_id)
        .unwrap();
    assert!(
        calf_ch
            .keyframes
            .iter()
            .any(|k| k.rotation.angle_between(Quat::IDENTITY) > 0.25),
        "LeftCalf must flex during humanoid gait clip"
    );

    let biped = CharacterRig::biped_template();
    let (biped_gait, _) = bake_rational_gait_clip(
        &biped,
        AnatomySpecies::Humanoid,
        1.5,
        0.9,
        1.0,
        12,
        "BipWalk",
    )
    .unwrap();
    let left_leg_id = biped.bones.iter().find(|b| b.name == "LeftLeg").unwrap().id;
    let left_arm_id = biped.bones.iter().find(|b| b.name == "LeftArm").unwrap().id;
    assert!(biped_gait
        .channels
        .iter()
        .find(|c| c.bone_id == left_leg_id)
        .unwrap()
        .keyframes
        .iter()
        .any(|k| k.rotation.angle_between(Quat::IDENTITY) > 0.1));
    assert!(biped_gait
        .channels
        .iter()
        .find(|c| c.bone_id == left_arm_id)
        .unwrap()
        .keyframes
        .iter()
        .any(|k| k.rotation.angle_between(Quat::IDENTITY) > 0.1));

    // IM-27: sample_jump_pose uses relative elevation (invariant to start_y=10.0 or start_y=-2.0)
    // and PowerSlide slides forward along +Z.
    let jump_high = solve_jump_ballistics(&JumpBallisticsParams {
        apex_height_m: 0.6,
        horizontal_speed_mps: 3.0,
        start_y: 10.0,
        landing_y: 10.0,
        gravity: 9.81,
    })
    .unwrap();
    let jump_low = solve_jump_ballistics(&JumpBallisticsParams {
        apex_height_m: 0.6,
        horizontal_speed_mps: 3.0,
        start_y: -2.0,
        landing_y: -2.0,
        gravity: 9.81,
    })
    .unwrap();
    let mid_high = sample_jump_pose(0.575, &jump_high);
    let mid_low = sample_jump_pose(0.575, &jump_low);
    assert!(
        (mid_high.pelvis_offset_y_m - 0.6).abs() < 0.03,
        "start_y=10.0 jump must rise +0.6m relative, got {}",
        mid_high.pelvis_offset_y_m
    );
    assert!(
        (mid_low.pelvis_offset_y_m - 0.6).abs() < 0.03,
        "start_y=-2.0 jump must rise +0.6m relative, got {}",
        mid_low.pelvis_offset_y_m
    );
    let pre_liftoff = sample_jump_pose(0.3499, &jump_high);
    let post_liftoff = sample_jump_pose(0.3501, &jump_high);
    assert!((pre_liftoff.pelvis_offset_y_m - post_liftoff.pelvis_offset_y_m).abs() < 0.02);

    let slide_clip = bake_dynamic_action_clip(
        &hum,
        DynamicActionBakeKind::PowerSlide(PowerSlideParams::default()),
        12,
        "SlideFwd",
    )
    .unwrap();
    let root_ch = slide_clip
        .channels
        .iter()
        .find(|c| c.bone_id == hum.bones[0].id)
        .unwrap();
    assert!(
        root_ch.keyframes.last().unwrap().translation.z > root_ch.keyframes[0].translation.z + 0.1,
        "PowerSlide must advance forward along +Z"
    );

    // IM-28: deformers & solidify clear stale proxy_normals, and FfdLattice3D rejects inverted bounds.
    let sph_proxy = sph_r1.clone();
    assert!(!sph_proxy.proxy_normals.is_empty());
    let bent = deform_mesh_bend(&sph_proxy, &BendDeformParams::default()).unwrap();
    assert!(bent.proxy_normals.is_empty());
    let solid = solidify_mesh_shell(&sph_proxy, &ShellSolidifyParams::default()).unwrap();
    assert!(solid.mesh.proxy_normals.is_empty());
    assert!(FfdLattice3D::from_bounds_identity(Vec3::ONE, Vec3::ZERO, [2, 2, 2]).is_err());

    // IM-29: Sloped catenary shifts lowest point toward the lower anchor, and tube caps have UVs.
    let sloped = sample_catenary_curve(&CatenaryParams {
        start: Vec3::new(0.0, 0.0, 0.0),
        end: Vec3::new(4.0, 2.0, 0.0),
        sag: 0.8,
        segments: 40,
    })
    .unwrap();
    let (min_idx, _) = sloped
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y))
        .unwrap();
    assert!(
        min_idx < 20,
        "sloped catenary lowest point must shift toward lower anchor x=0, got idx={min_idx}"
    );
    let tube =
        generate_curve_tube_mesh_from_points(&sloped, 0.03, 6, PaletteIndex::DEFAULT_ACTIVE, true)
            .unwrap();
    assert!(tube.faces.iter().all(|f| f.uvs.len() == f.vertices.len()));
    assert!(tube.smooth_shading);
}

#[test]
fn r4_im16_to_im22_m6_dynamics_and_fracture_regressions() {
    use crate::error::CoreError;
    use crate::palette::PaletteIndex;

    // IM-16: Real 3D Voronoi mesh fracture on a convex QuadSphere preserves spherical volume
    // and outer silhouette (instead of slicing its 2x2x2 AABB cube), and rejects non-convex meshes.
    let sphere = generate_quad_sphere_mesh(&QuadSphereParams {
        radius: 1.0,
        subdivisions: 2,
        morph: 1.0,
        material: PaletteIndex::new(3).unwrap(),
        ..QuadSphereParams::default()
    })
    .unwrap();
    let mut sph_tris = Vec::new();
    for f in &sphere.faces {
        for k in 1..f.vertices.len().saturating_sub(1) {
            sph_tris.push([f.vertices[0], f.vertices[k], f.vertices[k + 1]]);
        }
    }
    let sph_vol = signed_mesh_volume_and_com(&sphere.vertices, &sph_tris)
        .unwrap()
        .signed_volume
        .abs();
    assert!(
        sph_vol > 3.0 && sph_vol < 4.3,
        "expected subdivisions=2 QuadSphere polyhedral vol (~3.21), got {sph_vol}"
    );

    let frac = fracture_mesh_voronoi(
        &sphere,
        &VoronoiFractureParams {
            seed_count: 8,
            impact_point: Some(Vec3::new(0.25, 0.2, 0.1)),
            impact_concentration: 0.6,
            explode_offset: 0.0,
            seed: 404,
            interior_material: PaletteIndex::new(2).unwrap(),
        },
    )
    .unwrap();
    assert_eq!(frac.shards.len(), 8);
    assert_eq!(frac.watertight_shard_count, 8);
    let sum_vol: f32 = frac.shards.iter().map(|s| s.volume).sum();
    assert!(
        (sum_vol - sph_vol).abs() < 0.08,
        "QuadSphere Voronoi shards must conserve actual sphere volume ({sph_vol}), not AABB box 8.0; got {sum_vol}"
    );
    for shard in &frac.shards {
        for &v in &shard.mesh.vertices {
            assert!(
                v.length() <= 1.03,
                "QuadSphere shard vertex escaped sphere envelope: len={}",
                v.length()
            );
        }
    }

    // Non-convex staircase must fail fast with InvalidGeometry rather than falling back to AABB box.
    let (_, stairs_mesh) = generate_blondel_stair_mesh(&BlondelStairParams::default()).unwrap();
    assert!(matches!(
        fracture_mesh_voronoi(&stairs_mesh, &VoronoiFractureParams::default()),
        Err(CoreError::InvalidGeometry { .. })
    ));

    // IM-22: Blondel stair cheeks must have zero degenerate (area == 0) triangles and stay watertight.
    let mut stair_edge_counts = std::collections::BTreeMap::<(usize, usize), u32>::new();
    for face in &stairs_mesh.faces {
        let m = face.vertices.len();
        assert!(m >= 3);
        for i in 0..m {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % m];
            let key = if a < b { (a, b) } else { (b, a) };
            *stair_edge_counts.entry(key).or_insert(0) += 1;
        }
        for k in 1..(m - 1) {
            let p0 = stairs_mesh.vertices[face.vertices[0]];
            let p1 = stairs_mesh.vertices[face.vertices[k]];
            let p2 = stairs_mesh.vertices[face.vertices[k + 1]];
            let area = 0.5 * (p1 - p0).cross(p2 - p0).length();
            assert!(
                area > 1e-5,
                "degenerate Blondel stair triangle detected: area={area}"
            );
        }
    }
    assert!(
        stair_edge_counts.values().all(|&c| c == 2),
        "Blondel staircase mesh must be 100% watertight"
    );

    // IM-17: Continuous blink schedule across t = 4.49..4.51s and 0..20s without jumps/double-blinks.
    let f_params = FacialMicroMotionParams::default();
    let dt = 0.005f32;
    let max_step_delta = (dt / f_params.blink_close_s) + 0.025;
    let mut prev_w =
        evaluate_facial_micro_motion(0.0, VisemeKind::Neutral, 0.0, &f_params).blink_weight;
    let mut blink_peaks = Vec::new();
    let mut was_above = false;
    for step in 1..=4000 {
        let t = step as f32 * dt;
        let w = evaluate_facial_micro_motion(t, VisemeKind::Neutral, 0.0, &f_params).blink_weight;
        assert!(
            (w - prev_w).abs() <= max_step_delta,
            "discontinuous blink jump at t={t:.3}s: prev={prev_w:.4}, cur={w:.4}"
        );
        if w > 0.85 && !was_above {
            blink_peaks.push(t);
            was_above = true;
        } else if w < 0.05 {
            was_above = false;
        }
        prev_w = w;
    }
    assert!(
        blink_peaks.len() >= 3,
        "expected >=3 blinks in 20s, got {}",
        blink_peaks.len()
    );
    for pair in blink_peaks.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(
            (f_params.blink_min_interval_s - 0.15..=f_params.blink_max_interval_s + 0.15)
                .contains(&gap),
            "blink interval {gap:.3}s outside [3.0, 6.0]s"
        );
    }

    // IM-18: Real Archimedes buoyancy (overweight body sinks, local_pt.y honored, Gerstner inversion accurate).
    let waves = [GerstnerWaveComponent::default()];
    let target_xz = Vec2::new(2.3, -1.7);
    let inv_sample = sample_gerstner_wave_at_world_xz(target_xz, 1.2, &waves);
    assert!(
        Vec2::new(inv_sample.position.x, inv_sample.position.z).distance(target_xz) < 1e-3,
        "Gerstner inverse XZ error too large: {:?} vs {:?}",
        inv_sample.position,
        target_xz
    );

    let heavy_body = BuoyancyBodyParams {
        body_mass_kg: 1200.0, // > 4 * 0.12 * 1025 = 492 kg capacity
        ..BuoyancyBodyParams::default()
    };
    let sunk =
        evaluate_archimedes_buoyancy(Vec3::ZERO, Quat::IDENTITY, 0.5, &[], &heavy_body).unwrap();
    assert!(!sunk.is_floating);
    assert!(sunk.net_vertical_force_n < 0.0);
    assert!(
        sunk.equilibrium_position.y < -heavy_body.full_submerge_depth_m - 0.25,
        "negatively buoyant body must sink below full submergence depth, got eq_y={}",
        sunk.equilibrium_position.y
    );

    let base_body = BuoyancyBodyParams::default();
    let mut shifted_body = base_body.clone();
    for pt in &mut shifted_body.sample_points_local {
        pt.y -= 0.5;
    }
    let eq_base =
        evaluate_archimedes_buoyancy(Vec3::ZERO, Quat::IDENTITY, 0.0, &[], &base_body).unwrap();
    let eq_shift =
        evaluate_archimedes_buoyancy(Vec3::ZERO, Quat::IDENTITY, 0.0, &[], &shifted_body).unwrap();
    assert!(
        ((eq_shift.equilibrium_position.y - eq_base.equilibrium_position.y) - 0.5).abs() < 1e-4,
        "lowering pontoon local_pt.y by 0.5m must raise equilibrium hull origin by +0.5m"
    );
    let extreme = evaluate_archimedes_buoyancy(
        Vec3::ZERO,
        Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        0.5,
        &waves,
        &base_body,
    )
    .unwrap();
    assert!(extreme.aligned_rotation.is_finite());
    assert!((extreme.aligned_rotation.length() - 1.0).abs() < 1e-4);

    // IM-19: Continuous foliage wind across integer boundary (0.999 vs 1.001) + dirty flag/proxy_normals clear.
    let wind = FoliageWindParams::default();
    let off_l = eval_foliage_sway_offset(Vec3::new(0.999, 1.0, 0.25), 1.0, 1.3, &wind);
    let off_r = eval_foliage_sway_offset(Vec3::new(1.001, 1.0, 0.25), 1.0, 1.3, &wind);
    assert!(
        off_l.distance(off_r) < 0.005,
        "foliage sway tore across x=1.0 boundary: left={off_l:?}, right={off_r:?}"
    );
    let mut bush_with_proxy = sphere.clone();
    assert!(!bush_with_proxy.proxy_normals.is_empty());
    let ver_before = bush_with_proxy.version();
    let swayed_bush = apply_foliage_sway_to_mesh(&bush_with_proxy, 1.3, &wind).unwrap();
    assert!(swayed_bush.proxy_normals.is_empty());
    assert_ne!(swayed_bush.version(), ver_before);
    bush_with_proxy.mark_dirty();

    // IM-20: XPBD compliance stretches measurably, cross-cylinder wrap_angle does not bleed,
    // and hanging Vec3::NEG_Y rope bakes without 180-deg quaternion singularity.
    let rigid_p = VerletRopeParams {
        compliance: 0.0,
        ..VerletRopeParams::default()
    };
    let soft_p = VerletRopeParams {
        compliance: 0.08,
        ..VerletRopeParams::default()
    };
    let mut rope_rigid =
        VerletRopeState::new_chain(Vec3::new(0.0, 4.0, 0.0), Vec3::NEG_Y, &rigid_p).unwrap();
    let mut rope_soft =
        VerletRopeState::new_chain(Vec3::new(0.0, 4.0, 0.0), Vec3::NEG_Y, &soft_p).unwrap();
    for _ in 0..12 {
        step_verlet_rope(
            &mut rope_rigid,
            1.0 / 30.0,
            Vec3::new(0.0, 4.0, 0.0),
            Vec3::ZERO,
            &[],
            &[],
            &rigid_p,
        )
        .unwrap();
        step_verlet_rope(
            &mut rope_soft,
            1.0 / 30.0,
            Vec3::new(0.0, 4.0, 0.0),
            Vec3::ZERO,
            &[],
            &[],
            &soft_p,
        )
        .unwrap();
    }
    let rigid_len: f32 = rope_rigid
        .positions
        .windows(2)
        .map(|w| w[0].distance(w[1]))
        .sum();
    let soft_len: f32 = rope_soft
        .positions
        .windows(2)
        .map(|w| w[0].distance(w[1]))
        .sum();
    assert!(
        soft_len > rigid_len + 0.02,
        "XPBD compliance must increase physical stretch under gravity: soft={soft_len}, rigid={rigid_len}"
    );

    // Two separate cylinders grazed by adjacent particles must NOT accumulate cross-cylinder wrap_angle.
    let mut split_rope = VerletRopeState::new_chain(
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::X,
        &VerletRopeParams {
            particle_count: 6,
            total_length: 1.0,
            gravity: Vec3::ZERO,
            ..VerletRopeParams::default()
        },
    )
    .unwrap();
    let two_cyls = [
        CylinderCollider {
            a: Vec3::new(0.2, 0.0, -0.05),
            b: Vec3::new(0.2, 4.0, -0.05),
            radius: 0.08,
        },
        CylinderCollider {
            a: Vec3::new(0.4, 0.0, 0.05),
            b: Vec3::new(0.4, 4.0, 0.05),
            radius: 0.08,
        },
    ];
    step_verlet_rope(
        &mut split_rope,
        1.0 / 60.0,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::ZERO,
        &[],
        &two_cyls,
        &VerletRopeParams {
            particle_count: 6,
            total_length: 1.0,
            gravity: Vec3::ZERO,
            ..VerletRopeParams::default()
        },
    )
    .unwrap();
    assert!(
        split_rope.wrap_angle_rad < 1e-4,
        "grazing two different cylinders must not fabricate cross-cylinder wrap_angle, got {}",
        split_rope.wrap_angle_rad
    );

    // Hanging rope pointing straight down along Vec3::NEG_Y must bake with finite unit rotations.
    let hanging_pts: Vec<Vec3> = (0..6)
        .map(|i| Vec3::new(0.0, 3.0 - i as f32 * 0.3, 0.0))
        .collect();
    let (hang_bones, hang_clip) =
        bake_rope_frames_to_bone_chain(&[hanging_pts.clone(), hanging_pts], 30.0, "HangDown")
            .unwrap();
    assert_eq!(hang_bones.len(), 5);
    assert!(hang_bones[0].rest_local.rotation.is_finite());
    assert!((hang_bones[0].rest_local.rotation.length() - 1.0).abs() < 1e-4);
    assert!(
        (hang_bones[0].rest_local.rotation * Vec3::Y).distance(Vec3::NEG_Y) < 1e-4,
        "Rope_0 rest rotation must map +Y onto -Y without 180-deg singularity"
    );
    for ch in &hang_clip.channels {
        for kf in &ch.keyframes {
            assert!(kf.rotation.is_finite());
            assert!((kf.rotation.length() - 1.0).abs() < 1e-4);
        }
    }
}
#[test]
fn d09_m1_to_m3_audit_regressions() {
    use serde::Deserialize;

    // D09-01: Blade serration `u_start >= 0.959` must not panic f32::clamp(min > max),
    // and non-finite / negative fuller, serration, or grind power must return Err.
    let extreme_serr = generate_blade_mesh(&BladeParams {
        serration: Some(BladeSerrationParams {
            u_start: 0.96,
            u_end: 0.99,
            tooth_count: 4,
            tooth_amplitude: 0.002,
        }),
        ..BladeParams::default()
    })
    .expect("serration u_start=0.96, u_end=0.99 must not panic");
    assert!(extreme_serr.triangle_count() > 20);

    assert!(generate_blade_mesh(&BladeParams {
        grind: BladeGrindKind::Hollow { power: f32::NAN },
        ..BladeParams::default()
    })
    .is_err());
    assert!(generate_blade_mesh(&BladeParams {
        fuller: Some(BladeFullerParams {
            v_center: f32::NAN,
            ..BladeFullerParams::default()
        }),
        ..BladeParams::default()
    })
    .is_err());
    assert!(generate_blade_mesh(&BladeParams {
        fuller: Some(BladeFullerParams {
            depth_ratio: -0.1,
            ..BladeFullerParams::default()
        }),
        ..BladeParams::default()
    })
    .is_err());
    assert!(generate_blade_mesh(&BladeParams {
        serration: Some(BladeSerrationParams {
            u_start: f32::INFINITY,
            ..BladeSerrationParams::default()
        }),
        ..BladeParams::default()
    })
    .is_err());
    assert!(generate_blade_mesh(&BladeParams {
        serration: Some(BladeSerrationParams {
            tooth_amplitude: -0.001,
            ..BladeSerrationParams::default()
        }),
        ..BladeParams::default()
    })
    .is_err());

    // D09-02: Strict Level-1 `CausalEntityId::parse_key` (no regex) accepts canonical keys
    // and rejects sign/leading-zero/control/invisible false-confirmation traps.
    assert_eq!(
        CausalEntityId::parse_key("node:4").unwrap(),
        CausalEntityId::Node(crate::scene::NodeId(4))
    );
    assert_eq!(
        CausalEntityId::parse_key(" bone:0 ").unwrap(),
        CausalEntityId::Bone(crate::character::BoneId(0))
    );
    assert_eq!(
        CausalEntityId::parse_key("material:2").unwrap(),
        CausalEntityId::MaterialSlot(crate::palette::PaletteIndex::new(2).unwrap())
    );
    assert_eq!(
        CausalEntityId::parse_key("main_group:group-scenes/city").unwrap(),
        CausalEntityId::MainGroup("group-scenes/city".to_string())
    );
    for bad_key in [
        "node:+4",
        "node:0004",
        "node:0",
        "material:+2",
        "material:002",
        "bone:+1",
        "bone:00",
        "node:4\n",
        "node:4\r\n",
        "\u{00A0}node:4",
        "\u{FEFF}node:4",
        "prefab:\u{200B}Chair",
        "prefab:Chair\n",
    ] {
        assert!(
            CausalEntityId::parse_key(bad_key).is_err(),
            "parse_key must reject false-confirmation trap {bad_key:?}"
        );
    }

    // D09-03: Sub-5mm SDF cutout keeps proportional exterior margin instead of forcing 20mm floor.
    let tiny_res = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::splat(0.002),
        cutout: SdfCutoutKind::Box {
            center: Vec3::new(0.0, 0.0, 0.0018),
            half_extents: Vec3::splat(0.0005),
            corner_radius: 0.0,
        },
        smooth_k: 0.0,
        local_resolution: 10,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .expect("sub-5mm SDF cutout must succeed");
    assert_eq!(count_boundary_and_non_manifold(&tiny_res.mesh), (0, 0));
    let (tmin_b, tmax_b) = tiny_res.mesh.bounds();
    assert!(
        tmin_b.min_element() >= -0.003 && tmax_b.max_element() <= 0.003,
        "sub-5mm SDF cutout bounds must stay near ±0.002m, got {tmin_b:?}..{tmax_b:?}"
    );

    // D09-04: `ray_aabb` & `ray_aabb_distance` must reject NaN/Inf ray or box inputs.
    let unit_box = Aabb3::new(Vec3::splat(-1.0), Vec3::splat(1.0)).unwrap();
    let nan_origin_ray = Ray3 {
        origin: Vec3::new(f32::NAN, 0.0, 0.0),
        dir: Vec3::Z,
    };
    let nan_dir_ray = Ray3 {
        origin: Vec3::ZERO,
        dir: Vec3::new(f32::NAN, 0.0, 1.0),
    };
    assert!(ray_aabb(nan_origin_ray, &unit_box, f32::INFINITY).is_none());
    assert!(ray_aabb(nan_dir_ray, &unit_box, f32::INFINITY).is_none());
    assert!(ray_aabb_distance(
        nan_origin_ray.origin,
        nan_origin_ray.dir,
        unit_box.min,
        unit_box.max,
        f32::INFINITY
    )
    .is_none());
    assert!(ray_aabb_distance(
        nan_dir_ray.origin,
        nan_dir_ray.dir,
        unit_box.min,
        unit_box.max,
        f32::INFINITY
    )
    .is_none());
    assert!(ray_aabb_distance(Vec3::ZERO, Vec3::Z, unit_box.min, unit_box.max, f32::NAN).is_none());

    // D09-05: `CutoutFaceAxis` serde aliases round-trip `as_str()` (`+x`..`-z`),
    // and enum `parse()` helpers reject trailing newlines & invisible chars.
    for axis in [
        CutoutFaceAxis::PosX,
        CutoutFaceAxis::NegX,
        CutoutFaceAxis::PosY,
        CutoutFaceAxis::NegY,
        CutoutFaceAxis::PosZ,
        CutoutFaceAxis::NegZ,
    ] {
        let de = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(axis.as_str());
        let parsed = CutoutFaceAxis::deserialize(de).expect("serde alias must accept as_str()");
        assert_eq!(parsed, axis);
        assert_eq!(CutoutFaceAxis::parse(axis.as_str()), Some(axis));
    }
    assert!(CutoutFaceAxis::parse("+z\n").is_none());
    assert!(CutoutFaceAxis::parse("\u{00A0}+z").is_none());
    assert!(GrooveProfileKind::parse("v_groove\n").is_none());
    assert!(BladeTipKind::parse("tanto\r\n").is_none());
    assert!(CausalRelation::parse("depends_on\n").is_none());
    assert!(TraversalDirection::parse("both\u{200B}").is_none());

    // D09-06: Organic SDF cutout folds high 32 bits of `u64` seed so `(1<<32)|1 != 1`.
    let make_organic = |seed: u64| SdfCutoutKind::Organic {
        base: Box::new(OrganicCutoutBase::Sphere {
            center: Vec3::ZERO,
            radius: 0.4,
        }),
        noise_amplitude: 0.15,
        noise_frequency: 3.0,
        octaves: 3,
        seed,
    };
    let d_lo = eval_sdf_cutout(Vec3::new(0.23, 0.17, 0.11), Vec3::ONE, &make_organic(1));
    let d_hi = eval_sdf_cutout(
        Vec3::new(0.23, 0.17, 0.11),
        Vec3::ONE,
        &make_organic((1u64 << 32) | 1),
    );
    assert!(
        (d_lo - d_hi).abs() > 1e-4,
        "high 32 bits of u64 seed must affect Organic SDF noise: d_lo={d_lo}, d_hi={d_hi}"
    );

    // D09-07: Knife-cut path resampling propagates errors cleanly (no silent fallback) & keeps S-curve valid.
    assert!(generate_knife_cut_mesh(&KnifeCutParams {
        points_2d: vec![
            Vec2::new(-0.3, 0.0),
            Vec2::new(f32::NAN, 0.1),
            Vec2::new(0.3, 0.0)
        ],
        ..KnifeCutParams::default()
    })
    .is_err());

    // D09-08: Centralized `BladeGrindKind::parse` covers all variants, power overrides, and rejects traps.
    assert_eq!(
        BladeGrindKind::parse("flat", None),
        Some(BladeGrindKind::Flat)
    );
    assert_eq!(
        BladeGrindKind::parse("SABER", None),
        Some(BladeGrindKind::Saber)
    );
    assert_eq!(
        BladeGrindKind::parse("hollow", None),
        Some(BladeGrindKind::Hollow { power: 1.75 })
    );
    assert_eq!(
        BladeGrindKind::parse("hollow", Some(2.0)),
        Some(BladeGrindKind::Hollow { power: 2.0 })
    );
    assert_eq!(
        BladeGrindKind::parse("convex", None),
        Some(BladeGrindKind::Convex { power: 0.6 })
    );
    assert_eq!(
        BladeGrindKind::parse("double_edge_dagger", None),
        Some(BladeGrindKind::DoubleEdgeDagger)
    );
    assert!(BladeGrindKind::parse("saber\n", None).is_none());
    assert!(BladeGrindKind::parse("unknown", None).is_none());
}

#[test]
fn d10_m4_to_m6_audit_regressions() {
    use crate::character::{Bone, CharacterRig};
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;
    use crate::scene::Transform;

    // D10-01: NaN blink intervals/durations/saccades must not panic or poison facial output.
    let nan_facial = evaluate_facial_micro_motion(
        0.5,
        VisemeKind::A,
        1.0,
        &FacialMicroMotionParams {
            blink_min_interval_s: f32::NAN,
            blink_max_interval_s: f32::NAN,
            blink_close_s: f32::NAN,
            blink_open_s: f32::NAN,
            saccade_min_deg: f32::NAN,
            saccade_max_deg: f32::INFINITY,
            seed: 7,
        },
    );
    assert!(nan_facial.blink_weight.is_finite());
    assert!(nan_facial.saccade_yaw_deg.is_finite());
    assert!(nan_facial.saccade_pitch_deg.is_finite());
    let huge_t_facial = evaluate_facial_micro_motion(
        3.0e9,
        VisemeKind::Neutral,
        0.0,
        &FacialMicroMotionParams::default(),
    );
    assert!(huge_t_facial.saccade_yaw_deg.is_finite());

    // D10-02: Avian wing_ulna and wing_manus must be reachable instead of shadowed by wing_humerus.
    let avian_profiles = anatomical_joint_profiles(AnatomySpecies::Avian);
    assert_eq!(
        match_anatomical_profile("Wing_Humerus", &avian_profiles)
            .unwrap()
            .joint_key,
        "wing_humerus"
    );
    assert_eq!(
        match_anatomical_profile("Wing_Ulna", &avian_profiles)
            .unwrap()
            .joint_key,
        "wing_ulna"
    );
    assert_eq!(
        match_anatomical_profile("Wing_Manus", &avian_profiles)
            .unwrap()
            .joint_key,
        "wing_manus"
    );

    // D10-03: VaultMantle NaN/negative, KineticStrike NaN duration, and PowerSlide Custom(NaN).
    let hum = CharacterRig::humanoid_template();
    assert!(bake_dynamic_action_clip(
        &hum,
        DynamicActionBakeKind::VaultMantle {
            obstacle_height_m: f32::NAN,
            character_height_m: 1.75,
        },
        12,
        "BadVaultNan",
    )
    .is_err());
    let neg_vault = bake_dynamic_action_clip(
        &hum,
        DynamicActionBakeKind::VaultMantle {
            obstacle_height_m: -5.0,
            character_height_m: 1.75,
        },
        12,
        "NegVault",
    )
    .unwrap();
    let root_ch = neg_vault
        .channels
        .iter()
        .find(|c| c.bone_id == hum.bones[0].id)
        .unwrap();
    assert!(root_ch.keyframes.iter().all(|k| k.translation.y >= -1e-5));
    assert!(bake_dynamic_action_clip(
        &hum,
        DynamicActionBakeKind::KineticStrike(KineticChainParams {
            duration_secs: f32::NAN,
            ..KineticChainParams::default()
        }),
        12,
        "BadStrike",
    )
    .is_err());
    assert!(evaluate_power_slide(
        0.5,
        &PowerSlideParams {
            friction: SurfaceFrictionPreset::Custom(f32::NAN),
            ..PowerSlideParams::default()
        },
    )
    .is_err());
    assert!(SurfaceFrictionPreset::Custom(f32::NAN).mu().is_finite());

    // D10-04: Parallel head_forward & head_up must remain finite (no Vec3::ZERO.normalize() NaN).
    let parallel_eyes = compute_eye_vergence_and_eyelid(
        Vec3::new(-0.03, 1.6, 0.0),
        Vec3::new(0.03, 1.6, 0.0),
        Vec3::Y,
        Vec3::Y,
        Vec3::new(0.0, 2.0, 1.0),
        0.4,
    )
    .unwrap();
    assert!(parallel_eyes.left_yaw_deg.is_finite());
    assert!(parallel_eyes.right_pitch_deg.is_finite());
    assert!(parallel_eyes.upper_eyelid_pitch_deg.is_finite());

    // D10-05: Non-finite guards & inverted bounds across D10 APIs.
    let bad_limit = JointAngularLimit {
        swing_neg_x_deg: f32::NAN,
        ..avian_profiles[0].limit
    };
    assert!(apply_soft_joint_limit(Quat::IDENTITY, Vec3::Y, &bad_limit).is_err());
    assert!(evaluate_center_of_mass_balance(
        &[MassPoint {
            position: Vec3::Y,
            mass: 60.0,
        }],
        &[Vec2::new(f32::NAN, 0.0), Vec2::new(0.2, 0.0)],
    )
    .is_err());
    let sp0 = DampedSpringState1D {
        value: 0.25,
        velocity: 0.0,
    };
    let sp_bad = step_damped_spring_1d(
        sp0,
        1.0,
        0.05,
        &DampedSpringParams {
            angular_freq_omega: f32::NAN,
            damping_ratio_zeta: 1.0,
        },
    );
    assert_eq!(sp_bad, sp0);
    assert!(solve_three_point_studio_lights(
        Vec3::ONE,
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 4.0),
        ThreePointLightPreset::NeutralStudio,
    )
    .is_err());
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
    let (miter_vecs, _) = compute_angle_weighted_miter_offsets(&cube, f32::NAN);
    assert!(miter_vecs.iter().all(|v| v.is_finite()));
    let mut nan_cube = cube.clone();
    nan_cube.vertices[0].x = f32::NAN;
    assert!(solidify_mesh_shell(&nan_cube, &ShellSolidifyParams::default()).is_err());
    assert!(
        rational_stride_length_m(AnatomySpecies::Humanoid, GaitMode::Walk, f32::NAN).is_finite()
    );
    assert_eq!(eval_locomotion_arm_swing_rad(f32::NAN, 1.5, 0.9, 10.0), 0.0);
    let bad_strike = evaluate_kinetic_strike_chain(
        0.4,
        &KineticChainParams {
            duration_secs: f32::NAN,
            segment_delay_secs: f32::NAN,
            peak_omega_rad_s: f32::NAN,
            lever_length_m: f32::NAN,
        },
    );
    assert!(bad_strike.tip_speed_mps.is_finite());
    assert!(bad_strike.elbow_flex_deg.is_finite());
    let bad_jump = sample_jump_pose(
        0.5,
        &JumpTrajectoryReport {
            takeoff_vy_mps: f32::NAN,
            flat_air_time_s: 1.0,
            landing_time_s: 1.0,
            horizontal_distance_m: 1.0,
            impact_vy_mps: -4.0,
            apex_y: 1.0,
            reachable_landing: true,
        },
    );
    assert!(bad_jump.pelvis_offset_y_m.is_finite());
    let bad_hop = evaluate_side_hop(
        0.5,
        &SideHopParams {
            direction_sign: 1.0,
            lateral_distance_m: f32::NAN,
            hop_height_m: f32::INFINITY,
        },
    );
    assert!(bad_hop.position_offset.is_finite());
    assert_eq!(
        eval_foliage_sway_offset(
            Vec3::Y,
            1.0,
            1.0,
            &FoliageWindParams {
                amp_primary: f32::NAN,
                ..FoliageWindParams::default()
            },
        ),
        Vec3::ZERO
    );
    assert!(apply_foliage_sway_to_mesh(&nan_cube, 1.0, &FoliageWindParams::default()).is_err());
    let (_, cap_hit) = resolve_point_capsule_collision(
        Vec3::ZERO,
        0.1,
        &CapsuleCollider {
            a: Vec3::ZERO,
            b: Vec3::Y,
            radius: f32::NAN,
        },
    );
    assert!(!cap_hit);
    let (_, _, cyl_hit) = resolve_point_cylinder_collision(
        Vec3::ZERO,
        0.1,
        &CylinderCollider {
            a: Vec3::ZERO,
            b: Vec3::Y,
            radius: f32::NAN,
        },
    );
    assert!(!cyl_hit);
    let rp = VerletRopeParams::default();
    let mut rope = VerletRopeState::new_chain(Vec3::Y, Vec3::X, &rp).unwrap();
    assert!(step_verlet_rope(
        &mut rope,
        0.016,
        Vec3::Y,
        Vec3::ZERO,
        &[],
        &[],
        &VerletRopeParams {
            capstan_mu: f32::NAN,
            ..rp
        },
    )
    .is_err());
    let cp = VerletClothGridParams::default();
    let mut cloth = VerletClothGridState::new_hanging(Vec3::Y, &cp).unwrap();
    assert!(step_verlet_cloth_grid(
        &mut cloth,
        0.016,
        Vec3::ZERO,
        &[],
        &VerletClothGridParams {
            damping: f32::NAN,
            ..cp
        },
    )
    .is_err());
    let ws_nan = sample_gerstner_wave(
        Vec2::new(1.0, 2.0),
        0.5,
        &[GerstnerWaveComponent {
            amplitude: f32::NAN,
            ..GerstnerWaveComponent::default()
        }],
    );
    assert!(ws_nan.position.is_finite() && ws_nan.normal.is_finite());
    assert!(evaluate_archimedes_buoyancy(
        Vec3::ZERO,
        Quat::IDENTITY,
        0.5,
        &[],
        &BuoyancyBodyParams {
            body_mass_kg: f32::NAN,
            ..BuoyancyBodyParams::default()
        },
    )
    .is_err());

    // D10-06: Coincident/high-concentration Voronoi seeds must not emit duplicate overlapping shards.
    let thin_box = generate_beveled_cube_mesh(&BeveledCubeParams {
        half_extents: Vec3::new(0.5, 0.5, 0.5),
        bevel_radius: 0.01,
        edge_segments: 1,
        ..BeveledCubeParams::default()
    })
    .unwrap();
    let mut tris = Vec::new();
    for f in &thin_box.faces {
        for k in 1..f.vertices.len().saturating_sub(1) {
            tris.push([f.vertices[0], f.vertices[k], f.vertices[k + 1]]);
        }
    }
    let host_vol = signed_mesh_volume_and_com(&thin_box.vertices, &tris)
        .unwrap()
        .signed_volume
        .abs();
    let frac = fracture_mesh_voronoi(
        &thin_box,
        &VoronoiFractureParams {
            seed_count: 10,
            impact_point: Some(Vec3::new(10.0, 10.0, 10.0)),
            impact_concentration: 1.0,
            explode_offset: 0.0,
            seed: 42,
            interior_material: PaletteIndex::new(2).unwrap(),
        },
    )
    .unwrap();
    let sum_vol: f32 = frac.shards.iter().map(|s| s.volume).sum();
    assert!(
        (sum_vol - host_vol).abs() < 0.08,
        "high-concentration Voronoi shards must conserve volume without overlap: sum={sum_vol}, host={host_vol}"
    );

    // D10-07: Strict Level-1 parser checks + reject empty VisemeKind + PhyllotaxisSurface::as_str.
    assert_eq!(PhyllotaxisSurface::Dome.as_str(), "dome");
    assert_eq!(DeformAxis::parse(" x "), Some(DeformAxis::X));
    assert!(DeformAxis::parse("x\n").is_none());
    assert!(PhyllotaxisSurface::parse("dome\r\n").is_none());
    assert!(ThreePointLightPreset::parse("\u{00A0}studio").is_none());
    assert!(AnatomySpecies::parse("avian\u{200B}").is_none());
    assert!(SurfaceFrictionPreset::parse("ice\n").is_none());
    assert!(VisemeKind::parse("").is_none());
    assert!(VisemeKind::parse("   ").is_none());
    assert!(VisemeKind::parse("a\n").is_none());

    // D10-08: bake_rope_frames_to_bone_chain rejects short/mismatched and NaN frames.
    assert!(bake_rope_frames_to_bone_chain(
        &[
            vec![Vec3::ZERO, Vec3::Y, Vec3::new(0.0, 2.0, 0.0)],
            vec![Vec3::ZERO, Vec3::Y],
        ],
        30.0,
        "ShortFrame",
    )
    .is_err());
    assert!(bake_rope_frames_to_bone_chain(
        &[vec![Vec3::new(f32::NAN, 0.0, 0.0), Vec3::Y]],
        30.0,
        "NanFrame",
    )
    .is_err());

    // D10-09: Substring side detection must not treat "upper_leg"/"calf_root" as left/right bones.
    let ambig_rig = CharacterRig {
        bones: vec![
            Bone::new(
                crate::character::BoneId(0),
                "upper_leg",
                None,
                Transform::default(),
            ),
            Bone::new(
                crate::character::BoneId(1),
                "calf_root",
                Some(crate::character::BoneId(0)),
                Transform::default(),
            ),
            Bone::new(
                crate::character::BoneId(2),
                "upper_arm_rig",
                None,
                Transform::default(),
            ),
        ],
        ..CharacterRig::default()
    };
    let strike_clip = bake_dynamic_action_clip(
        &ambig_rig,
        DynamicActionBakeKind::KineticStrike(KineticChainParams::default()),
        12,
        "StrikeAmbig",
    )
    .unwrap();
    let arm_rig_ch = strike_clip
        .channels
        .iter()
        .find(|c| c.bone_id == crate::character::BoneId(2))
        .unwrap();
    assert!(
        arm_rig_ch
            .keyframes
            .iter()
            .all(|k| k.rotation.angle_between(Quat::IDENTITY) < 1e-4),
        "upper_arm_rig must not falsely match right side via '_r'"
    );
}

#[test]
fn d09_09_rejects_unsupported_proper_euler_orders() {
    let deg = Vec3::new(10.0, 20.0, 30.0);
    assert!(euler_deg_to_quat(deg, EulerRot::XYX).is_err());
    assert!(quat_to_euler_deg(Quat::IDENTITY, EulerRot::XYX).is_err());

    for order in [
        EulerRot::XYZ,
        EulerRot::XZY,
        EulerRot::YXZ,
        EulerRot::YZX,
        EulerRot::ZXY,
        EulerRot::ZYX,
        EulerRot::XYZEx,
        EulerRot::XZYEx,
        EulerRot::YXZEx,
        EulerRot::YZXEx,
        EulerRot::ZXYEx,
        EulerRot::ZYXEx,
    ] {
        let q = euler_deg_to_quat(deg, order).unwrap();
        let round = quat_to_euler_deg(q, order).unwrap();
        assert!(
            (round - deg).length() < 1e-3,
            "round-trip failed for {order:?}"
        );
    }
}

#[test]
fn issue24_curve_emboss_localizes_displacement_on_single_face_watertight() {
    let host = generate_beveled_cube_mesh(&BeveledCubeParams {
        center: Vec3::new(0.0, 0.6, 0.0),
        half_extents: Vec3::splat(0.6),
        bevel_radius: 0.15,
        profile_k: 4.0,
        edge_segments: 6,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    let (pre_min, pre_max) = host.bounds();
    assert!((pre_min - Vec3::new(-0.6, 0.0, -0.6)).length() < 1e-4);
    assert!((pre_max - Vec3::new(0.6, 1.2, 0.6)).length() < 1e-4);

    let curve = [
        Vec3::new(-0.4, 0.6, 0.6),
        Vec3::new(0.0, 0.6, 0.6),
        Vec3::new(0.4, 0.6, 0.6),
    ];
    let embossed = apply_curve_emboss_to_mesh(&host, &curve, 0.08, 0.144, None).unwrap();
    let (post_min, post_max) = embossed.bounds();

    // Untouched 5 sides (-X, +X, -Y, +Y, -Z) must experience zero global inflation.
    assert!(
        (post_min.x - pre_min.x).abs() < 1e-5,
        "min.x shifted: {post_min:?}"
    );
    assert!(
        (post_max.x - pre_max.x).abs() < 1e-5,
        "max.x shifted: {post_max:?}"
    );
    assert!(
        (post_min.y - pre_min.y).abs() < 1e-5,
        "min.y shifted: {post_min:?}"
    );
    assert!(
        (post_max.y - pre_max.y).abs() < 1e-5,
        "max.y shifted: {post_max:?}"
    );
    assert!(
        (post_min.z - pre_min.z).abs() < 1e-5,
        "min.z shifted: {post_min:?}"
    );
    // +Z ridge peak must rise by ~0.08 m localized along the curve.
    assert!(
        (post_max.z - (pre_max.z + 0.08)).abs() < 5e-3,
        "expected +Z ridge peak ~0.68, got {}",
        post_max.z
    );
    assert_eq!(
        count_boundary_and_non_manifold(&embossed),
        (0, 0),
        "localized curve emboss must remain watertight and manifold"
    );
    let topo = crate::mesh::validate_mesh_topology(&embossed);
    assert!(
        topo.is_clean,
        "localized curve emboss must pass topology validation: {topo:?}"
    );
}

#[test]
fn issue24_sdf_cutout_thin_slit_nyquist_and_organic_noise_and_spline_manifold() {
    // 1. Exact #24 thin_slit reproduction: slit_width=0.03 => local_cell_size <= 0.015.
    let slit = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::new(1.0, 1.0, 0.5),
        cutout: SdfCutoutKind::ThinSlit {
            curve_points: vec![Vec3::new(-0.4, 0.0, 0.5), Vec3::new(0.4, 0.0, 0.5)],
            slit_width: 0.03,
            depth: 0.3,
        },
        smooth_k: 0.0,
        local_resolution: 24,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert!(
        slit.local_cell_size <= 0.015 + 1e-6,
        "thin_slit violated Nyquist invariant: local_cell_size={} > 0.015",
        slit.local_cell_size
    );
    assert_eq!(count_boundary_and_non_manifold(&slit.mesh), (0, 0));
    let slit_topo = crate::mesh::validate_mesh_topology(&slit.mesh);
    assert!(
        slit_topo.is_clean,
        "thin_slit must be clean and manifold: {slit_topo:?}"
    );

    // 2. Exact #24 organic noise reproduction: watertight, 0 non-manifold edges, 0 slivers.
    let organic_noise = generate_sdf_cutout_mesh(&SdfCutoutParams {
        host_center: Vec3::ZERO,
        host_half_extents: Vec3::new(1.0, 1.0, 0.5),
        cutout: SdfCutoutKind::Organic {
            base: Box::new(OrganicCutoutBase::Sphere {
                center: Vec3::new(0.0, 0.0, 0.5),
                radius: 0.45,
            }),
            noise_amplitude: 0.12,
            noise_frequency: 3.0,
            octaves: 3,
            seed: 42,
        },
        smooth_k: 0.06,
        local_resolution: 20,
        material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
        max_triangles: None,
    })
    .unwrap();
    assert_eq!(
        count_boundary_and_non_manifold(&organic_noise.mesh),
        (0, 0),
        "organic noise cutout must be watertight and manifold"
    );
    let org_topo = crate::mesh::validate_mesh_topology(&organic_noise.mesh);
    assert_eq!(org_topo.non_manifold_edges, 0, "{org_topo:?}");
    assert_eq!(org_topo.sliver_triangles, 0, "{org_topo:?}");
    assert!(
        org_topo.is_clean,
        "organic noise cutout not clean: {org_topo:?}"
    );

    // 3. Cross-ref #25 organic swept-spline reproduction (curve_points + radii, with and without noise).
    for (amp, seed) in [(0.0_f32, 42_u64), (0.08, 7), (0.10, 99)] {
        let organic_spline = generate_sdf_cutout_mesh(&SdfCutoutParams {
            host_center: Vec3::ZERO,
            host_half_extents: Vec3::new(1.0, 1.0, 0.5),
            cutout: SdfCutoutKind::Organic {
                base: Box::new(OrganicCutoutBase::SplineSwept {
                    points: vec![
                        Vec3::new(-0.55, -0.15, 0.48),
                        Vec3::new(0.0, 0.20, 0.45),
                        Vec3::new(0.55, -0.10, 0.48),
                    ],
                    radii: vec![0.22, 0.30, 0.18],
                }),
                noise_amplitude: amp,
                noise_frequency: 3.0,
                octaves: 3,
                seed,
            },
            smooth_k: 0.05,
            local_resolution: 20,
            material: crate::palette::PaletteIndex::DEFAULT_ACTIVE,
            max_triangles: None,
        })
        .unwrap();
        assert_eq!(
            count_boundary_and_non_manifold(&organic_spline.mesh),
            (0, 0),
            "organic spline cutout (amp={amp}, seed={seed}) must be watertight and manifold"
        );
        let sp_topo = crate::mesh::validate_mesh_topology(&organic_spline.mesh);
        assert_eq!(sp_topo.non_manifold_edges, 0, "amp={amp}: {sp_topo:?}");
        assert_eq!(sp_topo.sliver_triangles, 0, "amp={amp}: {sp_topo:?}");
        assert!(
            sp_topo.is_clean,
            "organic spline cutout (amp={amp}) must be clean: {sp_topo:?}"
        );
    }
}

#[test]
fn issue24_blade_hollow_tanto_zero_slivers_and_idle_gait_zero_stride() {
    // 1. Exact #24 blade reproduction: hollow + tanto + fuller + distal_taper_beta=1.5 + length=0.75.
    let blade = generate_blade_mesh(&BladeParams {
        length: 0.75,
        distal_taper_beta: 1.5,
        grind: BladeGrindKind::Hollow { power: 1.75 },
        tip: BladeTipKind::Tanto,
        fuller: Some(BladeFullerParams::default()),
        include_guard: true,
        include_handle: true,
        handle_superellipse_k: 3.5,
        ..BladeParams::default()
    })
    .unwrap();

    assert_eq!(count_boundary_and_non_manifold(&blade), (0, 0));
    let topo = crate::mesh::validate_mesh_topology(&blade);
    assert_eq!(topo.non_manifold_edges, 0, "{topo:?}");
    assert_eq!(topo.sliver_triangles, 0, "{topo:?}");
    assert_eq!(topo.degenerate_normals, 0, "{topo:?}");
    assert!(topo.is_clean, "hollow tanto blade must be clean: {topo:?}");
    assert!(
        topo.texel_density_ratio < 5.0,
        "hollow tanto blade texel_density_ratio must be bounded (was 128.74x), got {}",
        topo.texel_density_ratio
    );
    let uv = analyze_mesh_uv_texel_density(&blade, 512);
    assert_eq!(uv.flipped_face_count, 0, "{uv:?}");
    assert_eq!(uv.out_of_bounds_face_count, 0, "{uv:?}");

    // Sweep all blade grind × tip combinations at long sword proportions (length=0.75, beta=1.5).
    for grind in [
        BladeGrindKind::Flat,
        BladeGrindKind::Saber,
        BladeGrindKind::Hollow { power: 1.75 },
        BladeGrindKind::Convex { power: 0.6 },
        BladeGrindKind::DoubleEdgeDagger,
    ] {
        for tip in [
            BladeTipKind::DropPoint,
            BladeTipKind::ClipPoint,
            BladeTipKind::Tanto,
            BladeTipKind::SpearDagger,
        ] {
            let m = generate_blade_mesh(&BladeParams {
                length: 0.75,
                distal_taper_beta: 1.5,
                grind,
                tip,
                fuller: Some(BladeFullerParams::default()),
                include_guard: true,
                include_handle: true,
                handle_superellipse_k: 3.5,
                ..BladeParams::default()
            })
            .unwrap();
            let rep = crate::mesh::validate_mesh_topology(&m);
            assert!(
                rep.is_clean,
                "blade grind={grind:?} tip={tip:?} must be clean: {rep:?}"
            );
            assert_eq!(
                count_boundary_and_non_manifold(&m),
                (0, 0),
                "blade grind={grind:?} tip={tip:?} must be watertight"
            );
        }
    }

    // 2. Exact #24 idle gait telemetry: speed_mps=0.0 => stride_length_m == 0.0 across all species.
    for species in [
        AnatomySpecies::Humanoid,
        AnatomySpecies::Quadruped,
        AnatomySpecies::Avian,
    ] {
        assert_eq!(rational_stride_length_m(species, GaitMode::Idle, 0.9), 0.0);
        let frame = evaluate_gait_frame(
            species,
            0.0,
            0.9,
            0.0,
            None,
            crate::scene::DEFAULT_GRAVITY_MPS2,
        );
        assert_eq!(frame.mode, GaitMode::Idle);
        assert_eq!(frame.froude_number, 0.0);
        assert_eq!(frame.duty_factor, 1.0);
        assert_eq!(frame.stride_length_m, 0.0);
    }

    let rig = crate::character::CharacterRig::humanoid_template();
    let (clip, summary) = bake_rational_gait_clip(
        &rig,
        AnatomySpecies::Humanoid,
        0.0,
        0.9,
        1.0,
        12,
        "IdleTest",
    )
    .unwrap();
    assert_eq!(summary.mode, GaitMode::Idle);
    assert_eq!(summary.froude_number, 0.0);
    assert_eq!(summary.duty_factor, 1.0);
    assert_eq!(summary.stride_length_m, 0.0);
    assert!(!clip.channels.is_empty());
}

#[test]
fn issue_19_gait_and_action_clips_emit_delta_translations_and_clamp_clip_cleanly() {
    use crate::character::{
        AnimationClip, BoneChannel, CharacterRig, ClipGroundingRequest, GroundingOptions, Keyframe,
        KeyframeInterpolation, SkinnedBoundsCache,
    };
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;
    use crate::scene::{NodeKind, SceneNode, SceneState, Transform};

    let base_rig = CharacterRig::humanoid_template();
    let rest_mats = base_rig.world_pose_matrices();
    let rest_edge_lengths: Vec<(crate::character::BoneId, f32)> = base_rig
        .bones
        .iter()
        .filter_map(|b| {
            let pid = b.parent?;
            let p_child = rest_mats.get(&b.id)?.transform_point3(Vec3::ZERO);
            let p_parent = rest_mats.get(&pid)?.transform_point3(Vec3::ZERO);
            Some((b.id, p_child.distance(p_parent)))
        })
        .collect();

    // 1. Gait clip (Walk & Idle) and Dynamic Action clips must emit delta translations (not rest_local)
    //    and unit delta scale so sample_pose preserves exact 1.0x skeleton proportions (never 2.0x).
    let (walk_clip, _) = bake_rational_gait_clip(
        &base_rig,
        AnatomySpecies::Humanoid,
        1.4,
        0.9,
        1.0,
        24,
        "Walk",
    )
    .unwrap();
    let (idle_clip, _) = bake_rational_gait_clip(
        &base_rig,
        AnatomySpecies::Humanoid,
        0.0,
        0.9,
        1.0,
        12,
        "Idle",
    )
    .unwrap();
    let jump_clip = bake_dynamic_action_clip(
        &base_rig,
        DynamicActionBakeKind::Jump(JumpBallisticsParams::default()),
        12,
        "Jump",
    )
    .unwrap();
    let slide_clip = bake_dynamic_action_clip(
        &base_rig,
        DynamicActionBakeKind::PowerSlide(PowerSlideParams::default()),
        12,
        "Slide",
    )
    .unwrap();

    for clip in [&walk_clip, &idle_clip, &jump_clip, &slide_clip] {
        for ch in &clip.channels {
            let bone = base_rig.bones.iter().find(|b| b.id == ch.bone_id).unwrap();
            let is_root = bone.parent.is_none();
            for kf in &ch.keyframes {
                assert!(
                    (kf.scale - Vec3::ONE).length() < 1e-5,
                    "clip '{}' bone '{}' keyframe must have unit delta scale, got {:?}",
                    clip.name,
                    bone.name,
                    kf.scale
                );
                if !is_root {
                    assert!(
                        kf.translation.length() < 1e-5,
                        "clip '{}' non-root bone '{}' must emit zero translation delta, got {:?}",
                        clip.name,
                        bone.name,
                        kf.translation
                    );
                }
            }
        }

        let mut test_rig = base_rig.clone();
        test_rig.animations = vec![clip.clone()];
        test_rig.active_animation = 0;
        for t in [0.0, 0.25, 0.5] {
            test_rig.playback_time = t;
            test_rig.apply_active_animation();
            let posed_mats = test_rig.world_pose_matrices();
            for &(bid, expected_len) in &rest_edge_lengths {
                let bone = test_rig.bones.iter().find(|b| b.id == bid).unwrap();
                let pid = bone.parent.unwrap();
                let p_child = posed_mats.get(&bid).unwrap().transform_point3(Vec3::ZERO);
                let p_parent = posed_mats.get(&pid).unwrap().transform_point3(Vec3::ZERO);
                let actual_len = p_child.distance(p_parent);
                assert!(
                    (actual_len - expected_len).abs() < 1e-3,
                    "clip '{}' at t={t} bone '{}' stretched from {expected_len:.4} to {actual_len:.4} (2.0x bug)",
                    clip.name,
                    bone.name
                );
            }
        }
    }

    // Idle gait at t=0.0 must preserve exact rest root/spine/head/leg joint positions (1.0x scale, 0.0 drift)
    // while elbows keep their natural 5-degree idle flexion.
    let mut idle_rig = base_rig.clone();
    idle_rig.animations = vec![idle_clip];
    idle_rig.active_animation = 0;
    idle_rig.playback_time = 0.0;
    idle_rig.apply_active_animation();
    let idle_mats = idle_rig.world_pose_matrices();
    for bone in &idle_rig.bones {
        let lower = bone.name.to_ascii_lowercase();
        if lower.contains("hand") {
            continue;
        }
        let rest_p = rest_mats[&bone.id].transform_point3(Vec3::ZERO);
        let idle_p = idle_mats[&bone.id].transform_point3(Vec3::ZERO);
        assert!(
            (idle_p - rest_p).length() < 1e-3,
            "idle bone '{}' drifted from {rest_p:?} to {idle_p:?}",
            bone.name
        );
    }

    // 2. character_clamp_clip_to_floor(floor_y=0.0): static & 24fps gait clips must stay flush at floor_y
    //    even when clamped at 12fps (zero stale unclamped odd keyframes, zero vertical explosion).
    let mut scene = SceneState::new();
    let mat = PaletteIndex::new(1).unwrap();
    // Character body mesh spanning y = [0.0, 1.8] (Cube is bottom-anchored [0.0, 1.0])
    let mut hero_mesh = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    for v in &mut hero_mesh.vertices {
        v.x *= 0.4;
        v.y *= 1.8;
        v.z *= 0.3;
    }
    let hero_id = scene.allocate_node_id();
    scene.nodes.insert(
        hero_id,
        SceneNode {
            id: hero_id,
            name: "HeroBody".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    scene.lowpoly_meshes.insert(hero_id, hero_mesh.share());

    // Distant static prop sitting at x = 66m, y = -1.0m (excluded by skin scope)
    let prop_id = scene.allocate_node_id();
    scene.nodes.insert(
        prop_id,
        SceneNode {
            id: prop_id,
            name: "DistantFloorProp".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform {
                translation: Vec3::new(66.0, -0.5, 0.0),
                ..Transform::default()
            },
        },
    );
    scene.lowpoly_meshes.insert(
        prop_id,
        create_primitive(PrimitiveKind::Cube, 1.0, mat).share(),
    );

    let mut rig = base_rig;
    rig.configure_scene_auto_skin_scope(&scene, None, Some(&[hero_id]), true, false);

    // Static clip with explicit zero deltas (QA_ManualKF_Zero)
    let mut static_clip = AnimationClip::new_empty("QA_ManualKF_Zero", 1.0);
    static_clip.stepped_fps = Some(6.0);
    static_clip.channels.push(BoneChannel {
        bone_id: rig.bones[0].id,
        keyframes: vec![
            Keyframe {
                time_secs: 0.0,
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            },
            Keyframe {
                time_secs: 1.0,
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
                interpolation: KeyframeInterpolation::Linear,
            },
        ],
    });
    rig.animations = vec![static_clip, walk_clip];
    let bounds = SkinnedBoundsCache::from_scene(&scene, &rig).unwrap();

    // Clamp static clip -> feet stay at y=0.0 and stepped_fps is preserved
    let opts = GroundingOptions::default();
    let clamped_static = rig
        .clamp_clip_to_surface_with(ClipGroundingRequest {
            clip_index: 0,
            bone_prefix: "",
            fallback_floor_y: 0.0,
            fps: 12.0,
            bounds: Some(&bounds),
            surface: None,
            options: &opts,
        })
        .unwrap();
    assert_eq!(clamped_static.stepped_fps, Some(6.0));
    let mut check_rig = rig.clone();
    check_rig.animations[0] = clamped_static;
    check_rig.active_animation = 0;
    for step in 0..=12 {
        check_rig.playback_time = step as f32 / 12.0;
        check_rig.apply_active_animation();
        let min_y = bounds.sub_skeleton_min_y(&check_rig, "").unwrap();
        assert!(
            min_y.abs() < 1e-2,
            "clamped static clip step {step} min_y must be flush at 0.0, got {min_y}"
        );
        let static_delta = check_rig.bones[0].pose_local.translation.y
            - check_rig.bones[0].rest_local.translation.y;
        assert!(
            static_delta.abs() < 1e-2,
            "clamped static clip step {step} root Y delta must stay near 0.0 (not +1.0m drift), got {static_delta}"
        );
    }

    // Clamp 24fps walk clip at 12fps -> every 24fps timestamp (including odd keys) stays flush at 0.0
    let clamped_walk = rig
        .clamp_clip_to_surface_with(ClipGroundingRequest {
            clip_index: 1,
            bone_prefix: "",
            fallback_floor_y: 0.0,
            fps: 12.0,
            bounds: Some(&bounds),
            surface: None,
            options: &opts,
        })
        .unwrap();
    check_rig.animations[1] = clamped_walk;
    check_rig.active_animation = 1;
    for step in 0..=24 {
        check_rig.playback_time = step as f32 / 24.0;
        check_rig.apply_active_animation();
        let min_y = bounds.sub_skeleton_min_y(&check_rig, "").unwrap();
        assert!(
            min_y.abs() < 0.02,
            "clamped 24fps gait clip at frame {step}/24 min_y drifted to {min_y}"
        );
        let root_y_delta = check_rig.bones[0].pose_local.translation.y
            - check_rig.bones[0].rest_local.translation.y;
        assert!(
            root_y_delta.abs() < 0.25,
            "clamped gait root Y delta must stay small (<0.25m, not +15m explosion), got {root_y_delta}"
        );
    }
}
