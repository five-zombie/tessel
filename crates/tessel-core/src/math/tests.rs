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

    // Euler <-> Quat round-trip
    let deg = Vec3::new(15.0, 45.0, -10.0);
    let q_eul = euler_deg_to_quat(deg, EulerRot::YXZ).unwrap();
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

    grid.apply_thermal_erosion(4, 30.0, 0.25).unwrap();
    grid.apply_hydraulic_erosion(50, 99, 0.3, 4.0, 0.3, 0.3)
        .unwrap();
    assert!(grid.heights.iter().all(|h| h.is_finite()));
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
