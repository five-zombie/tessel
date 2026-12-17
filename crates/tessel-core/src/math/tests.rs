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

fn count_boundary_and_non_manifold(mesh: &crate::mesh::LowPolyMesh) -> (usize, usize) {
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
    assert!(ridged_vein_noise_3d(Vec3::new(0.3, 0.5, 0.7), 2.0, 6.0, 1) >= 0.0);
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

    // 4. Mean Curvature & UV Texel Density
    let curv = compute_mesh_mean_curvature(&cube);
    assert_eq!(curv.samples.len(), cube.vertices.len());
    assert_eq!(curv.convex_vertex_count, cube.vertices.len());

    let mut cube_uv = cube.clone();
    for face in &mut cube_uv.faces {
        face.uvs = vec![[0.0, 0.0], [0.5, 0.0], [0.5, 0.5], [0.0, 0.5]];
    }
    let uv_rep = analyze_mesh_uv_texel_density(&cube_uv, 512);
    assert_eq!(uv_rep.face_count, cube_uv.faces.len());
    assert!(uv_rep.mean_texels_per_meter > 10.0);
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
    // Hyperextension (-45°) must be blocked cleanly at >= 0°.
    let bad_elbow = Quat::from_rotation_x(-45.0f32.to_radians());
    let clamped = apply_soft_joint_limit(bad_elbow, elbow.twist_axis, &elbow.limit).unwrap();
    assert!(clamped.was_clamped);
    let decomp_after = decompose_swing_twist(clamped.clamped_quat, elbow.twist_axis).unwrap();
    assert!(decomp_after.swing_x_rad >= -1e-3);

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
    assert!(bal.signed_margin_m >= 0.0);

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

    // 1. Foliage wind sway preserves base (w_pin=0) and displaces top
    let bush = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
    let wind = FoliageWindParams::default();
    let swayed = apply_foliage_sway_to_mesh(&bush, 1.1, &wind).unwrap();
    let (bmin, _) = bush.bounds();
    for (a, b) in bush.vertices.iter().zip(swayed.vertices.iter()) {
        if (a.y - bmin.y).abs() < 1e-4 {
            assert!(a.distance(*b) < 1e-5);
        }
    }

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
    assert!(tube.triangle_count() > 50);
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

    // 4. Facial Micro-Motion (Natural Blink, Saccades, Jaw, Visemes)
    let f_params = FacialMicroMotionParams::default();
    let blink_sample = evaluate_facial_micro_motion(0.035, VisemeKind::A, 1.0, &f_params);
    assert!(blink_sample.blink_weight > 0.3);
    assert!(blink_sample.jaw_pitch_deg > 20.0 && blink_sample.jaw_pitch_deg <= 35.0);
    assert!((blink_sample.viseme_weights[VisemeKind::A.index()] - 1.0).abs() < 1e-5);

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
    assert!(stair_mesh.triangle_count() > 20);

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
