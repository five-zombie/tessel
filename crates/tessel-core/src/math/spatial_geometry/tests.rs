use std::f32::consts::FRAC_PI_4;

use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};

use crate::mesh::ops::create_primitive;
use crate::mesh::{FaceId, PrimitiveKind};
use crate::palette::PaletteIndex;

use super::super::spatial3d::Obb3;
use super::*;

fn box_mesh(center: Vec3, half_extents: Vec3, orientation: Quat) -> SpatialMesh {
    let obb = Obb3::new(center, half_extents, orientation).unwrap();
    SpatialMesh::from_obb(&obb).unwrap()
}

/// Builds a closed watertight non-convex L-shaped prism in XY extruded along Z `[0, 1]`:
/// - Base arm: `x in [0, 3], y in [0, 1]`
/// - Vertical arm: `x in [0, 1], y in [1, 3]`
///
/// Empty notch occupies `x in (1, 3], y in (1, 3]`.
fn l_shape_mesh(offset: Vec3) -> SpatialMesh {
    // 6-vertex CCW outer contour in XY (viewed from +Z):
    // 0:(0,0), 1:(3,0), 2:(3,1), 3:(1,1), 4:(1,3), 5:(0,3)
    let profile = [
        Vec2::new(0.0, 0.0),
        Vec2::new(3.0, 0.0),
        Vec2::new(3.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(1.0, 3.0),
        Vec2::new(0.0, 3.0),
    ];
    let mut verts = Vec::with_capacity(12);
    // Front z=1 (indices 0..6), Back z=0 (indices 6..12)
    for &p in &profile {
        verts.push(Vec3::new(p.x, p.y, 1.0) + offset);
    }
    for &p in &profile {
        verts.push(Vec3::new(p.x, p.y, 0.0) + offset);
    }

    let mut tris = Vec::new();
    // Front face (+Z, CCW): decompose L into 2 quads -> 4 triangles
    // Bottom rect (0,1,2,3) and top-left rect (0,3,4,5)
    tris.extend_from_slice(&[[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 5]]);
    // Back face (-Z, CW from +Z = outward -Z CCW)
    tris.extend_from_slice(&[[6, 8, 7], [6, 9, 8], [6, 10, 9], [6, 11, 10]]);
    // Side walls around perimeter
    for i in 0..6 {
        let next = (i + 1) % 6;
        let f0 = i;
        let f1 = next;
        let b0 = i + 6;
        let b1 = next + 6;
        // Outward normal for CCW contour edge f0 -> f1 is (f1 - f0) x (+Z):
        // Triangle (f0, b0, b1) and (f0, b1, f1) have outward normal.
        tris.push([f0, b0, b1]);
        tris.push([f0, b1, f1]);
    }
    SpatialMesh::from_indexed(&verts, &tris).unwrap()
}

/// Builds a closed cantilevered inverted-L shape resting on a narrow foot `x in [0, 0.5], y in [0, 1]`
/// with a heavy top overhang `x in [0, 4.0], y in [1, 2]` so COM overhangs outside the foot support hull.
fn cantilevered_unstable_mesh() -> SpatialMesh {
    // 6-vertex CCW contour in XY:
    // 0:(0,0), 1:(0.5,0), 2:(0.5,1), 3:(4.0,1), 4:(4.0,2), 5:(0,2)
    let profile = [
        Vec2::new(0.0, 0.0),
        Vec2::new(0.5, 0.0),
        Vec2::new(0.5, 1.0),
        Vec2::new(4.0, 1.0),
        Vec2::new(4.0, 2.0),
        Vec2::new(0.0, 2.0),
    ];
    let mut verts = Vec::with_capacity(12);
    for &p in &profile {
        verts.push(Vec3::new(p.x, p.y, 1.0));
    }
    for &p in &profile {
        verts.push(Vec3::new(p.x, p.y, 0.0));
    }
    let mut tris = Vec::new();
    // Front (+Z): foot (0,1,2,5) split cleanly via (0,1,2), (0,2,5), overhang (2,3,4,5) -> (2,3,4), (2,4,5)
    tris.extend_from_slice(&[[0, 1, 2], [0, 2, 5], [2, 3, 4], [2, 4, 5]]);
    // Back (-Z)
    tris.extend_from_slice(&[[6, 8, 7], [6, 11, 8], [8, 10, 9], [8, 11, 10]]);
    for i in 0..6 {
        let next = (i + 1) % 6;
        tris.push([i, i + 6, next + 6]);
        tris.push([i, next + 6, next]);
    }
    SpatialMesh::from_indexed(&verts, &tris).unwrap()
}

#[test]
fn sg1_tilted_boxes_zero_aabb_false_positive_and_exact_gap() {
    // Two long 4m x 1m x 0.4m beams rotated 45 deg around Y, offset diagonally perpendicular to their length.
    // Their world AABBs overlap substantially, yet actual geometry has an exact 0.25m gap.
    let rot = Quat::from_rotation_y(FRAC_PI_4);
    let sep_dir = rot * Vec3::Z; // perpendicular to beam length (+X)
    let half_z = 0.2;
    let gap = 0.25;
    let center_offset = sep_dir * (2.0 * half_z + gap);

    let beam_a = box_mesh(Vec3::ZERO, Vec3::new(2.0, 0.5, half_z), rot);
    let beam_b = box_mesh(center_offset, Vec3::new(2.0, 0.5, half_z), rot);

    // Confirm world AABBs DO overlap (the exact false-positive case AABB suffers from).
    assert!(
        beam_a.aabb().intersects(&beam_b.aabb()),
        "world AABBs must overlap to test tilted false-positive elimination"
    );

    // Tight PCA OBBs must recover exact volume and exact 0.25m separation.
    let obb_a = fit_tight_obb_mesh(&beam_a).unwrap();
    let obb_b = fit_tight_obb_mesh(&beam_b).unwrap();
    let expected_vol = 4.0 * 1.0 * 0.4;
    assert!((obb_a.volume - expected_vol).abs() < 1e-3);
    assert!(obb_a.volume < beam_a.aabb().volume() * 0.5);

    let pair_obb = measure_obb_pair_corners_and_edges(&obb_a.obb, &obb_b.obb);
    assert!(!pair_obb.obb_clearance.overlaps);
    assert!((pair_obb.obb_clearance.clearance - gap).abs() < 1e-3);

    // Exact mesh-to-mesh distance kernel must also report Separated with signed_distance == +0.25m.
    let dist = measure_mesh_distance(&beam_a, &beam_b).unwrap();
    assert_eq!(dist.relation, SpatialRelation::Separated);
    assert!((dist.distance - gap).abs() < 1e-3);
    assert!((dist.signed_distance - gap).abs() < 1e-3);
    assert!((dist.delta.length() - gap).abs() < 1e-3);
    assert!((dist.closest_point_b - dist.closest_point_a - dist.delta).length() < 1e-5);
}

#[test]
fn sg1_signed_distance_covers_gap_touch_penetration_nested_and_concave_notch() {
    let cube_a = box_mesh(Vec3::new(0.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);

    // 1. Separated gap = 0.5m
    let cube_gap = box_mesh(Vec3::new(2.0, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let r_gap = measure_mesh_distance(&cube_a, &cube_gap).unwrap();
    assert_eq!(r_gap.relation, SpatialRelation::Separated);
    assert!((r_gap.distance - 0.5).abs() < 1e-4);
    assert!((r_gap.signed_distance - 0.5).abs() < 1e-4);
    assert!((r_gap.delta - Vec3::new(0.5, 0.0, 0.0)).length() < 1e-4);

    // 2. Flush face-to-face touch -> signed_distance == 0.0 (NOT penetrating!)
    let cube_touch = box_mesh(Vec3::new(1.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let r_touch = measure_mesh_distance(&cube_a, &cube_touch).unwrap();
    assert_eq!(r_touch.relation, SpatialRelation::Touching);
    assert!(r_touch.distance.abs() < 1e-4);
    assert!(r_touch.signed_distance.abs() < 1e-4);

    // 3. Partial overlap: 0.3m and 0.6m penetration along X
    let cube_pen_03 = box_mesh(Vec3::new(1.2, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let r_pen_03 = measure_mesh_distance(&cube_a, &cube_pen_03).unwrap();
    assert_eq!(r_pen_03.relation, SpatialRelation::Penetrating);
    assert_eq!(r_pen_03.distance, 0.0);
    assert!(
        (r_pen_03.signed_distance - (-0.3)).abs() < 2e-3,
        "expected -0.3, got {}",
        r_pen_03.signed_distance
    );

    let cube_pen_06 = box_mesh(Vec3::new(0.9, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let r_pen_06 = measure_mesh_distance(&cube_a, &cube_pen_06).unwrap();
    assert_eq!(r_pen_06.relation, SpatialRelation::Penetrating);
    assert!(
        (r_pen_06.signed_distance - (-0.6)).abs() < 2e-3,
        "expected -0.6, got {}",
        r_pen_06.signed_distance
    );

    // 4. Rotated 45 deg cubes overlapping by exact 0.25m along rotated X
    let rot = Quat::from_rotation_y(FRAC_PI_4);
    let axis = rot * Vec3::X;
    let rot_a = box_mesh(Vec3::ZERO, Vec3::splat(0.5), rot);
    let rot_b = box_mesh(axis * 0.75, Vec3::splat(0.5), rot);
    let r_rot_pen = measure_mesh_distance(&rot_a, &rot_b).unwrap();
    assert_eq!(r_rot_pen.relation, SpatialRelation::Penetrating);
    assert!(
        (r_rot_pen.signed_distance - (-0.25)).abs() < 2e-3,
        "expected -0.25, got {}",
        r_rot_pen.signed_distance
    );

    // 5. Nested cube strictly inside outer cube (zero surface intersections, yet Penetrating)
    let inner = box_mesh(Vec3::new(0.5, 0.5, 0.5), Vec3::splat(0.3), Quat::IDENTITY);
    let r_nested = measure_mesh_distance(&cube_a, &inner).unwrap();
    assert_eq!(r_nested.relation, SpatialRelation::Penetrating);
    assert!(r_nested.signed_distance < -0.5);

    // 6. Non-convex L-shape: cube sitting cleanly in the empty notch (gap = 0.2m) vs penetrating arm
    let l_mesh = l_shape_mesh(Vec3::ZERO);
    assert!(l_mesh.is_closed_manifold());
    let in_notch = box_mesh(Vec3::new(1.7, 1.7, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    assert!(l_mesh.aabb().intersects(&in_notch.aabb()));
    let r_notch = measure_mesh_distance(&l_mesh, &in_notch).unwrap();
    assert_eq!(r_notch.relation, SpatialRelation::Separated);
    assert!(
        (r_notch.signed_distance - 0.2).abs() < 2e-3,
        "expected +0.2 gap in concave L-notch, got {}",
        r_notch.signed_distance
    );

    let hit_arm = box_mesh(Vec3::new(1.0, 0.5, 0.5), Vec3::splat(0.3), Quat::IDENTITY);
    let r_hit_arm = measure_mesh_distance(&l_mesh, &hit_arm).unwrap();
    assert_eq!(r_hit_arm.relation, SpatialRelation::Penetrating);
    assert!(r_hit_arm.signed_distance < -0.1);
}

#[test]
fn sg1_point_to_mesh_signed_distance_and_winding_number() {
    let cube = box_mesh(Vec3::ZERO, Vec3::splat(1.0), Quat::IDENTITY);

    // Outside point at (2.5, 0, 0) -> signed_distance == +1.5
    let out = measure_point_to_mesh_distance(Vec3::new(2.5, 0.0, 0.0), &cube).unwrap();
    assert!(!out.is_inside);
    assert!((out.distance - 1.5).abs() < 1e-4);
    assert!((out.signed_distance - 1.5).abs() < 1e-4);
    assert!((out.closest_point - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-4);
    assert!((out.normal - Vec3::X).length() < 1e-4);
    assert!(
        winding_number_mesh(&cube, Vec3::new(2.5, 0.0, 0.0))
            .unwrap()
            .abs()
            < 1e-4
    );

    // Surface point at (1.0, 0.25, -0.3) -> signed_distance == 0.0
    let on = measure_point_to_mesh_distance(Vec3::new(1.0, 0.25, -0.3), &cube).unwrap();
    assert!(!on.is_inside);
    assert!(on.signed_distance.abs() < 1e-4);

    // Interior point at (0.6, 0.0, 0.0) -> signed_distance == -0.4
    let inside = measure_point_to_mesh_distance(Vec3::new(0.6, 0.0, 0.0), &cube).unwrap();
    assert!(inside.is_inside);
    assert!((inside.distance - 0.4).abs() < 1e-4);
    assert!((inside.signed_distance - (-0.4)).abs() < 1e-4);
    assert!((winding_number_mesh(&cube, Vec3::new(0.6, 0.0, 0.0)).unwrap() - 1.0).abs() < 1e-4);
}

#[test]
fn sg1_pca_tight_obb_8_corners_12_edges_and_arbitrary_3d_rotation() {
    // 1. Arbitrarily rotated cuboid (4 x 2 x 1)
    let rot = Quat::from_euler(
        EulerRot::YXZ,
        40.0_f32.to_radians(),
        25.0_f32.to_radians(),
        (-15.0_f32).to_radians(),
    );
    let cuboid = box_mesh(Vec3::new(3.0, -2.0, 1.5), Vec3::new(2.0, 1.0, 0.5), rot);
    let report = fit_tight_obb_mesh(&cuboid).unwrap();

    assert!((report.volume - 8.0).abs() < 1e-3, "vol={}", report.volume);
    assert!((report.surface_area - 28.0).abs() < 1e-3);
    assert!((report.obb.center - Vec3::new(3.0, -2.0, 1.5)).length() < 1e-3);

    // Orthonormal right-handed basis (det == +1)
    let det = report.axes[0].cross(report.axes[1]).dot(report.axes[2]);
    assert!((det - 1.0).abs() < 1e-4);

    // Every source vertex must lie inside the fitted OBB
    for &v in cuboid.vertices() {
        assert!(report.obb.contains_point(v), "vertex {v:?} outside OBB");
    }

    // Verify 12 edges have exact lengths (4 edges of length 4, 4 of length 2, 4 of length 1)
    let mut lens: Vec<f32> = report.edges.iter().map(|e| e.length).collect();
    lens.sort_by(f32::total_cmp);
    for &l in &lens[0..4] {
        assert!((l - 1.0).abs() < 1e-3);
    }
    for &l in &lens[4..8] {
        assert!((l - 2.0).abs() < 1e-3);
    }
    for &l in &lens[8..12] {
        assert!((l - 4.0).abs() < 1e-3);
    }

    // 2. Triple-equal-eigenvalue rotated 2x2x2 cube at arbitrary 3D angles
    let cube_rot = Quat::from_euler(
        EulerRot::XYZ,
        30.0_f32.to_radians(),
        45.0_f32.to_radians(),
        20.0_f32.to_radians(),
    );
    let rotated_cube = box_mesh(Vec3::ZERO, Vec3::splat(1.0), cube_rot);
    let cube_report = fit_tight_obb_mesh(&rotated_cube).unwrap();
    assert!(
        (cube_report.volume - 8.0).abs() < 1e-2,
        "rotated cube OBB volume should be 8.0, got {}",
        cube_report.volume
    );
    assert!(cube_report.volume < rotated_cube.aabb().volume() * 0.7);

    // 3. Corner-to-corner & edge-to-edge pair measurement
    let obb1 = Obb3::new(Vec3::ZERO, Vec3::splat(0.5), Quat::IDENTITY).unwrap();
    let obb2 = Obb3::new(Vec3::new(2.0, 0.0, 0.0), Vec3::splat(0.5), Quat::IDENTITY).unwrap();
    let pair = measure_obb_pair_corners_and_edges(&obb1, &obb2);
    assert!((pair.closest_corner_pair.distance - 1.0).abs() < 1e-4);
    assert!((pair.closest_edge_pair.distance - 1.0).abs() < 1e-4);
    // Farthest corners: (-0.5, -0.5, -0.5) to (2.5, 0.5, 0.5) -> sqrt(9 + 1 + 1) = sqrt(11)
    assert!((pair.farthest_corner_pair.distance - 11.0_f32.sqrt()).abs() < 1e-4);
}

#[test]
fn sg1_measure_angle_and_alignment_rotation_kernels() {
    // 1. Three-point angle A -> B -> C (90 deg and signed -90 deg)
    let ang_90 = measure_angle_three_points(
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, 1.0),
        Some(Vec3::Y),
    )
    .unwrap();
    assert!((ang_90.angle_deg - 90.0).abs() < 1e-4);
    assert!((ang_90.signed_angle_deg.unwrap() - (-90.0)).abs() < 1e-4);

    // 2. Edge-to-edge obtuse 120 deg -> acute 60 deg
    let seg_ang = measure_angle_segments(
        Vec3::ZERO,
        Vec3::X,
        Vec3::ZERO,
        Vec3::new(-0.5, 0.866_025_4, 0.0),
        None,
    )
    .unwrap();
    assert!((seg_ang.angle_deg - 120.0).abs() < 1e-3);
    assert!((seg_ang.acute_angle_deg() - 60.0).abs() < 1e-3);

    // 3. Dihedral face-to-face angles on a cube (adjacent = 90 deg, opposite = 180 deg normal / 0 deg interior)
    let cube = box_mesh(Vec3::ZERO, Vec3::splat(1.0), Quat::IDENTITY);
    // Face 0 is +Z, Face 4 is +X, Face 2 is -Z (see SpatialMesh::from_obb)
    let adj = measure_mesh_faces_dihedral(&cube, FaceId(0), &cube, FaceId(4)).unwrap();
    assert!((adj.normal_angle_deg - 90.0).abs() < 1e-4);
    assert!((adj.interior_dihedral_deg - 90.0).abs() < 1e-4);

    let opp = measure_mesh_faces_dihedral(&cube, FaceId(0), &cube, FaceId(2)).unwrap();
    assert!((opp.normal_angle_deg - 180.0).abs() < 1e-4);
    assert!(opp.interior_dihedral_deg.abs() < 1e-4);

    let flat = measure_dihedral_angle(Vec3::Y, Vec3::Y, Some(Vec3::X)).unwrap();
    assert!(flat.normal_angle_deg.abs() < 1e-4);
    assert!((flat.interior_dihedral_deg - 180.0).abs() < 1e-4);

    // 4. Relative orientation angle
    let qa = Quat::from_rotation_y(20.0_f32.to_radians());
    let qb = Quat::from_rotation_y(85.0_f32.to_radians());
    let rel = measure_relative_orientation(qa, qb).unwrap();
    assert!((rel.angle_deg - 65.0).abs() < 1e-3);
    assert!((rel.axis.unwrap() - Vec3::Y).length() < 1e-4);
    assert!(((rel.relative_rotation * qa) * Vec3::Z - (qb * Vec3::Z)).length() < 1e-4);
    assert!((rel.axis_angles_deg[0] - 65.0).abs() < 1e-3);
    assert!(rel.axis_angles_deg[1].abs() < 1e-3);
    assert!((rel.axis_angles_deg[2] - 65.0).abs() < 1e-3);

    // 5. Match-plane & align-angle pure rotation helpers
    let matched = compute_match_plane_rotation(Quat::IDENTITY, Vec3::Y, Vec3::X, false).unwrap();
    assert!(((matched * Vec3::Y) - Vec3::X).length() < 1e-5);

    let anti = compute_match_plane_rotation(Quat::IDENTITY, Vec3::Y, Vec3::Y, true).unwrap();
    assert!(((anti * Vec3::Y) - Vec3::NEG_Y).length() < 1e-5);

    let aligned =
        compute_align_angle_rotation(Quat::IDENTITY, Vec3::X, Vec3::Z, 30.0, Some(Vec3::Y))
            .unwrap();
    let new_angle = measure_angle_vectors(aligned * Vec3::X, Vec3::Z, None).unwrap();
    assert!((new_angle.angle_deg - 30.0).abs() < 1e-3);
}

#[test]
fn sg1_measure_geometry_analytic_primitives_far_origin_and_support_stability() {
    let mat = PaletteIndex::new(1).unwrap();

    // 1. Analytic 2x2x2 cube placed far from origin (tests translation-invariant volume/COM)
    let cube_poly = create_primitive(PrimitiveKind::Cube, 2.0, mat);
    let far_pos = Vec3::new(10_000.0, 5_000.0, -8_000.0);
    let cube_metrics =
        measure_poly_mesh_geometry(&cube_poly, Mat4::from_translation(far_pos), None).unwrap();
    assert!(cube_metrics.is_watertight);
    assert!(!cube_metrics.has_inverted_winding);
    assert!((cube_metrics.surface_area - 24.0).abs() < 1e-3);
    assert!((cube_metrics.volume - 8.0).abs() < 1e-3);
    assert!((cube_metrics.signed_volume - 8.0).abs() < 1e-3);
    // Bottom-anchored cube has center at far_pos + (0, 1, 0)
    assert!((cube_metrics.center_of_mass - (far_pos + Vec3::Y)).length() < 1e-3);
    assert!(cube_metrics.support_polygon.is_stable);
    assert!((cube_metrics.support_polygon.support_area - 4.0).abs() < 1e-3);
    assert!((cube_metrics.support_polygon.stability_margin - 1.0).abs() < 1e-3);

    // 2. Reflection scale (-1, 1, 1) preserves outward positive signed volume
    let mirrored = measure_poly_mesh_geometry(
        &cube_poly,
        Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)),
        None,
    )
    .unwrap();
    assert!(mirrored.is_watertight);
    assert!(!mirrored.has_inverted_winding);
    assert!((mirrored.signed_volume - 8.0).abs() < 1e-3);

    // 3. Analytic sphere (radius = 1.0 from diameter = 2.0) and cylinder (r = 1.0, h = 2.0)
    let sphere_poly = create_primitive(PrimitiveKind::Sphere, 2.0, mat);
    let sphere_metrics = measure_poly_mesh_geometry(&sphere_poly, Mat4::IDENTITY, None).unwrap();
    let expected_sphere_vol = (4.0 / 3.0) * std::f32::consts::PI;
    let expected_sphere_area = 4.0 * std::f32::consts::PI;
    assert!(sphere_metrics.is_watertight);
    assert!(
        sphere_metrics.volume < expected_sphere_vol
            && (expected_sphere_vol - sphere_metrics.volume) / expected_sphere_vol < 0.10,
        "low-poly inscribed sphere vol={}",
        sphere_metrics.volume
    );
    assert!(
        (expected_sphere_area - sphere_metrics.surface_area).abs() / expected_sphere_area < 0.06,
        "low-poly sphere area={}",
        sphere_metrics.surface_area
    );

    // High-resolution quad-sphere (r = 1.0) matches analytical 4/3*pi*r^3 and 4*pi*r^2 within 1%.
    let fine_sphere = crate::math::generate_quad_sphere_mesh(&crate::math::QuadSphereParams {
        radius: 1.0,
        subdivisions: 16,
        material: mat,
        ..Default::default()
    })
    .unwrap();
    let fine_metrics = measure_poly_mesh_geometry(&fine_sphere, Mat4::IDENTITY, None).unwrap();
    assert!(fine_metrics.is_watertight);
    assert!(
        (fine_metrics.volume - expected_sphere_vol).abs() / expected_sphere_vol < 0.01,
        "fine sphere vol={}",
        fine_metrics.volume
    );
    assert!(
        (fine_metrics.surface_area - expected_sphere_area).abs() / expected_sphere_area < 0.01,
        "fine sphere area={}",
        fine_metrics.surface_area
    );

    let cyl_poly = crate::mesh::ops::create_primitive_with_options(
        PrimitiveKind::Cylinder,
        2.0,
        mat,
        crate::scene::GroupTypeFile::LowPoly,
        crate::mesh::ops::PrimitiveOptions {
            segments: Some(64),
            ..Default::default()
        },
    );
    let cyl_metrics = measure_poly_mesh_geometry(&cyl_poly, Mat4::IDENTITY, None).unwrap();
    let expected_cyl_vol = std::f32::consts::PI * 1.0 * 1.0 * 2.0;
    let expected_cyl_area = 2.0 * std::f32::consts::PI * 1.0 * (1.0 + 2.0);
    assert!(cyl_metrics.is_watertight);
    assert!(
        (cyl_metrics.volume - expected_cyl_vol).abs() / expected_cyl_vol < 0.005,
        "cyl vol={}",
        cyl_metrics.volume
    );
    assert!(
        (cyl_metrics.surface_area - expected_cyl_area).abs() / expected_cyl_area < 0.005,
        "cyl area={}",
        cyl_metrics.surface_area
    );

    // 4. Cantilevered overhanging mesh -> unstable support polygon with negative margin
    let unstable = cantilevered_unstable_mesh();
    let u_metrics = measure_mesh_geometry(&unstable, Some(1e-3)).unwrap();
    assert!(u_metrics.is_watertight);
    assert!(u_metrics.center_of_mass.x > 1.0);
    assert!(!u_metrics.support_polygon.is_stable);
    assert!(u_metrics.support_polygon.stability_margin < -0.5);

    // 5. Open flat quad -> is_watertight == false, area-weighted centroid exact
    let quad = SpatialMesh::from_indexed(
        &[
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(4.0, 0.0, 0.0),
            Vec3::new(4.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, 2.0),
        ],
        &[[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    let q_metrics = measure_mesh_geometry(&quad, None).unwrap();
    assert!(!q_metrics.is_watertight);
    assert!((q_metrics.surface_area - 8.0).abs() < 1e-4);
    assert!((q_metrics.center_of_mass - Vec3::new(2.0, 0.0, 1.0)).length() < 1e-4);
}

#[test]
fn sg1_rejects_invalid_non_finite_and_degenerate_inputs() {
    assert!(SpatialMesh::from_indexed(&[], &[]).is_err());
    assert!(SpatialMesh::from_indexed(&[Vec3::NAN, Vec3::X, Vec3::Y], &[[0, 1, 2]]).is_err());
    assert!(SpatialMesh::from_indexed(
        &[Vec3::ZERO, Vec3::X, Vec3::new(2.0, 0.0, 0.0)],
        &[[0, 1, 2]]
    )
    .is_err());
    assert!(compute_pca_points(&[]).is_err());
    assert!(compute_pca_points(&[Vec3::INFINITY]).is_err());
    assert!(measure_angle_vectors(Vec3::ZERO, Vec3::X, None).is_err());
    assert!(measure_angle_three_points(Vec3::ZERO, Vec3::ZERO, Vec3::X, None).is_err());
    assert!(measure_dihedral_angle(Vec3::NAN, Vec3::Y, None).is_err());
    assert!(
        measure_relative_orientation(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0), Quat::IDENTITY).is_err()
    );
    assert!(compute_align_angle_rotation(Quat::IDENTITY, Vec3::X, Vec3::Z, 181.0, None).is_err());

    let cube = box_mesh(Vec3::ZERO, Vec3::splat(1.0), Quat::IDENTITY);
    assert!(measure_point_to_mesh_distance(Vec3::NAN, &cube).is_err());
    assert!(measure_mesh_geometry(&cube, Some(-0.1)).is_err());
    assert!(measure_mesh_faces_dihedral(&cube, FaceId(999), &cube, FaceId(0)).is_err());
}

#[test]
fn sg2_tilted_beams_zero_aabb_false_positive_in_obb_and_bvh_modes() {
    let rot = Quat::from_rotation_y(FRAC_PI_4);
    let sep_dir = rot * Vec3::Z;
    let half_z = 0.2;
    let gap = 0.25;

    let beam_a = box_mesh(Vec3::ZERO, Vec3::new(2.0, 0.5, half_z), rot);
    let beam_sep = box_mesh(
        sep_dir * (2.0 * half_z + gap),
        Vec3::new(2.0, 0.5, half_z),
        rot,
    );
    assert!(beam_a.aabb().intersects(&beam_sep.aabb()));

    for mode in [CollisionMode::Obb, CollisionMode::TriangleBvh] {
        let rep = check_mesh_collision(&beam_a, &beam_sep, mode).unwrap();
        assert!(!rep.colliding, "mode={mode:?} must not false-positive");
        assert!(!rep.touching);
        assert_eq!(rep.relation, SpatialRelation::Separated);
        assert_eq!(rep.penetration_depth, 0.0);
        assert_eq!(rep.overlap_volume, 0.0);
        assert_eq!(rep.mtv, Vec3::ZERO);
    }

    // Shift beam_b into exact 0.15m overlap along sep_dir (cross-section 4.0 x 1.0 -> vol = 0.60).
    let overlap = 0.15;
    let beam_hit = box_mesh(
        sep_dir * (2.0 * half_z - overlap),
        Vec3::new(2.0, 0.5, half_z),
        rot,
    );
    for mode in [CollisionMode::Obb, CollisionMode::TriangleBvh] {
        let rep = check_mesh_collision(&beam_a, &beam_hit, mode).unwrap();
        assert!(rep.colliding, "mode={mode:?} must detect overlap");
        assert_eq!(rep.relation, SpatialRelation::Penetrating);
        assert!(
            (rep.penetration_depth - overlap).abs() < 2e-3,
            "mode={mode:?} depth={}",
            rep.penetration_depth
        );
        assert!(
            (rep.mtv.length() - overlap).abs() < 2e-3,
            "mode={mode:?} mtv={:?}",
            rep.mtv
        );
        assert!(
            (rep.overlap_volume - 0.60).abs() < 5e-3,
            "mode={mode:?} vol={}",
            rep.overlap_volume
        );
        assert!(!rep.contact_points.is_empty());

        // Applying MTV to beam_a must cleanly separate the beams without residual penetration.
        let resolved_a = beam_a
            .transformed_rigid(Quat::IDENTITY, Vec3::ZERO, rep.mtv)
            .unwrap();
        let after = check_mesh_collision(&resolved_a, &beam_hit, mode).unwrap();
        assert!(!after.colliding, "mode={mode:?} still colliding after MTV");
    }
}

#[test]
fn sg2_convex_collision_mtv_overlap_volume_and_resolution_with_clearance() {
    let cube_a = box_mesh(Vec3::new(0.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);

    // 1. Flush touch -> touching == true, colliding == false.
    let cube_touch = box_mesh(Vec3::new(1.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let r_touch = check_mesh_collision(&cube_a, &cube_touch, CollisionMode::TriangleBvh).unwrap();
    assert!(!r_touch.colliding);
    assert!(r_touch.touching);
    assert_eq!(r_touch.relation, SpatialRelation::Touching);
    assert_eq!(r_touch.penetration_depth, 0.0);
    assert_eq!(r_touch.overlap_volume, 0.0);

    // 2. Partial overlap of 0.3m along X -> exact mtv = (-0.3, 0, 0), overlap_volume = 0.3.
    let cube_pen = box_mesh(Vec3::new(1.2, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let r_pen = check_mesh_collision(&cube_a, &cube_pen, CollisionMode::TriangleBvh).unwrap();
    assert!(r_pen.colliding);
    assert!((r_pen.penetration_depth - 0.3).abs() < 2e-3);
    assert!((r_pen.mtv - Vec3::new(-0.3, 0.0, 0.0)).length() < 2e-3);
    assert!((r_pen.overlap_volume - 0.3).abs() < 2e-3);

    // 3. 3D corner overlap [0.5, 1.0]^3 -> exact overlap_volume = 0.125.
    let cube_corner = box_mesh(Vec3::new(1.0, 1.0, 1.0), Vec3::splat(0.5), Quat::IDENTITY);
    let r_corner = check_mesh_collision(&cube_a, &cube_corner, CollisionMode::TriangleBvh).unwrap();
    assert!(r_corner.colliding);
    assert!((r_corner.overlap_volume - 0.125).abs() < 2e-3);

    // 4. Identical coinciding cubes -> colliding == true, penetration = 1.0, overlap_volume = 1.0.
    let r_same = check_mesh_collision(&cube_a, &cube_a, CollisionMode::TriangleBvh).unwrap();
    assert!(r_same.colliding);
    assert!((r_same.penetration_depth - 1.0).abs() < 2e-3);
    assert!((r_same.overlap_volume - 1.0).abs() < 2e-3);
    let moved_same = cube_a
        .transformed_rigid(Quat::IDENTITY, Vec3::ZERO, r_same.mtv)
        .unwrap();
    assert!(
        !check_mesh_collision(&moved_same, &cube_a, CollisionMode::TriangleBvh)
            .unwrap()
            .colliding
    );

    // 5. Two concentric unit cubes rotated 45 deg around Y:
    //    exact analytical intersection is a regular octagonal prism of volume 2 * (sqrt(2) - 1).
    let expected_oct_vol = 2.0 * (std::f32::consts::SQRT_2 - 1.0);
    let obb_0 = Obb3::new(Vec3::ZERO, Vec3::splat(0.5), Quat::IDENTITY).unwrap();
    let obb_45 = Obb3::new(
        Vec3::ZERO,
        Vec3::splat(0.5),
        Quat::from_rotation_y(FRAC_PI_4),
    )
    .unwrap();
    let vol_obb = obb_overlap_volume(&obb_0, &obb_45).unwrap();
    assert!(
        (vol_obb - expected_oct_vol).abs() < 2e-3,
        "expected {expected_oct_vol}, got {vol_obb}"
    );
    let mesh_0 = SpatialMesh::from_obb(&obb_0).unwrap();
    let mesh_45 = SpatialMesh::from_obb(&obb_45).unwrap();
    let r_rot = check_mesh_collision(&mesh_0, &mesh_45, CollisionMode::TriangleBvh).unwrap();
    assert!(r_rot.colliding);
    assert!(
        (r_rot.overlap_volume - expected_oct_vol).abs() < 2e-3,
        "expected {expected_oct_vol}, got {}",
        r_rot.overlap_volume
    );

    // 6. Nested cube strictly inside outer cube (0 surface triangle intersections, still colliding).
    let inner = box_mesh(Vec3::new(0.5, 0.5, 0.5), Vec3::splat(0.3), Quat::IDENTITY);
    let r_nested = check_mesh_collision(&cube_a, &inner, CollisionMode::TriangleBvh).unwrap();
    assert!(r_nested.colliding);
    assert_eq!(r_nested.intersecting_triangle_pairs, 0);
    assert!((r_nested.overlap_volume - 0.216).abs() < 2e-3);
    let resolved_nested = cube_a
        .transformed_rigid(Quat::IDENTITY, Vec3::ZERO, r_nested.mtv)
        .unwrap();
    assert!(
        !check_mesh_collision(&resolved_nested, &inner, CollisionMode::TriangleBvh)
            .unwrap()
            .colliding
    );

    // 7. Clearance-aware collision resolution.
    let res =
        compute_collision_resolution(&cube_a, &cube_pen, 0.15, CollisionMode::TriangleBvh).unwrap();
    assert!(res.needs_move);
    assert!((res.resolved_translation_a - Vec3::new(-0.45, 0.0, 0.0)).length() < 2e-3);
    assert!((res.resolved_translation_b + res.resolved_translation_a).length() < 1e-6);
    let moved_a = cube_a
        .transformed_rigid(Quat::IDENTITY, Vec3::ZERO, res.resolved_translation_a)
        .unwrap();
    let dist_after = measure_mesh_distance(&moved_a, &cube_pen).unwrap();
    assert_eq!(dist_after.relation, SpatialRelation::Separated);
    assert!((dist_after.signed_distance - 0.15).abs() < 3e-3);

    // Touching pair with requested 0.15m clearance pushes apart by exact 0.15m.
    let res_touch =
        compute_collision_resolution(&cube_a, &cube_touch, 0.15, CollisionMode::TriangleBvh)
            .unwrap();
    assert!(res_touch.needs_move);
    assert!((res_touch.resolved_translation_a.length() - 0.15).abs() < 2e-3);

    // Already-separated pair with 0.5m gap and 0.15m requested clearance requires no move.
    let cube_far = box_mesh(Vec3::new(2.0, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let res_far =
        compute_collision_resolution(&cube_a, &cube_far, 0.15, CollisionMode::TriangleBvh).unwrap();
    assert!(!res_far.needs_move);
    assert_eq!(res_far.resolved_translation_a, Vec3::ZERO);
}

#[test]
fn sg2_concave_l_shape_notch_no_false_positive_and_arm_mtv_resolution() {
    let l_mesh = l_shape_mesh(Vec3::ZERO);
    assert!(l_mesh.is_closed_manifold());

    // Cube sitting strictly inside the empty concave notch (x in [1.2, 2.2], y in [1.2, 2.2]).
    let in_notch = box_mesh(Vec3::new(1.7, 1.7, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    // OBB mode encloses the notch, so OBB collides, while TriangleBvh eliminates the false positive.
    assert!(
        check_mesh_collision(&in_notch, &l_mesh, CollisionMode::Obb)
            .unwrap()
            .colliding
    );
    let notch_bvh = check_mesh_collision(&in_notch, &l_mesh, CollisionMode::TriangleBvh).unwrap();
    assert!(!notch_bvh.colliding);
    assert_eq!(notch_bvh.relation, SpatialRelation::Separated);
    assert_eq!(notch_bvh.overlap_volume, 0.0);

    // Cube penetrating the vertical arm of L by 0.3m on X: x in [0.7, 1.3], y in [1.5, 2.1], z in [0.2, 0.8].
    let hit_arm = box_mesh(Vec3::new(1.0, 1.8, 0.5), Vec3::splat(0.3), Quat::IDENTITY);
    let rep = check_mesh_collision(&hit_arm, &l_mesh, CollisionMode::TriangleBvh).unwrap();
    assert!(rep.colliding);
    assert!(rep.intersecting_triangle_pairs > 0);
    assert!(
        (rep.penetration_depth - 0.3).abs() < 5e-3,
        "expected shortest exit into notch ~0.3m, got {} (mtv={:?})",
        rep.penetration_depth,
        rep.mtv
    );
    assert!((rep.mtv - Vec3::new(0.3, 0.0, 0.0)).length() < 5e-3);
    // Exact overlap box is [0.7, 1.0] x [1.5, 2.1] x [0.2, 0.8] = 0.3 * 0.6 * 0.6 = 0.108.
    assert!(
        (rep.overlap_volume - 0.108).abs() < 0.015,
        "expected ~0.108, got {}",
        rep.overlap_volume
    );

    // Resolving with clearance = 0.1m shifts cube cleanly into the notch with 0.1m gap.
    let res =
        compute_collision_resolution(&hit_arm, &l_mesh, 0.1, CollisionMode::TriangleBvh).unwrap();
    assert!(res.needs_move);
    let moved = hit_arm
        .transformed_rigid(Quat::IDENTITY, Vec3::ZERO, res.resolved_translation_a)
        .unwrap();
    let after = check_mesh_collision(&moved, &l_mesh, CollisionMode::TriangleBvh).unwrap();
    assert!(!after.colliding);
    let dist_after = measure_mesh_distance(&moved, &l_mesh).unwrap();
    assert!((dist_after.signed_distance - 0.1).abs() < 0.01);
}

#[test]
fn sg2_sweep_linear_translation_exact_toi_edge_hit_thin_sheet_and_sliding() {
    let cube = box_mesh(Vec3::new(0.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let wall = box_mesh(Vec3::new(2.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);

    // 1. Head-on sweep of +2.0m into wall at x = 2.0 -> exact toi = 0.5, safe_distance = 1.0.
    let hit = sweep_mesh_collision(
        &cube,
        &wall,
        SweepMotion::translation(Vec3::new(2.0, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(hit.hit);
    assert!(!hit.initially_colliding);
    assert!((hit.toi.unwrap() - 0.5).abs() < 1e-4);
    assert!((hit.safe_distance - 1.0).abs() < 1e-4);
    assert!((hit.safe_translation - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-4);
    assert!((hit.contact_point.unwrap().x - 2.0).abs() < 1e-3);
    assert!((hit.contact_normal.unwrap() - Vec3::NEG_X).length() < 1e-3);

    // 2. Sweep stopping flush at contact (gap = 1.0, delta = 1.0) -> toi == 1.0.
    let end_touch = sweep_mesh_collision(
        &cube,
        &wall,
        SweepMotion::translation(Vec3::new(1.0, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(end_touch.hit);
    assert!((end_touch.toi.unwrap() - 1.0).abs() < 1e-4);

    // 3. Collision-free sweep (delta = 0.8 < gap 1.0) -> hit == false, minimum_clearance == 0.2.
    let clear = sweep_mesh_collision(
        &cube,
        &wall,
        SweepMotion::translation(Vec3::new(0.8, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(!clear.hit);
    assert!(clear.toi.is_none());
    assert_eq!(clear.safe_t, 1.0);
    assert!((clear.safe_distance - 0.8).abs() < 1e-5);
    assert!((clear.minimum_clearance - 0.2).abs() < 1e-3);

    // 4. Initially colliding at t = 0 -> toi == Some(0.0), initially_colliding == true.
    let overlapping_wall = box_mesh(Vec3::new(1.2, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let init = sweep_mesh_collision(
        &cube,
        &overlapping_wall,
        SweepMotion::translation(Vec3::new(2.0, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(init.hit);
    assert!(init.initially_colliding);
    assert_eq!(init.toi, Some(0.0));
    assert_eq!(init.safe_distance, 0.0);

    // 5. Anti-tunneling test: fast +10.0m sweep through a zero-thickness open 2-triangle sheet at x = 3.0.
    //    Cube right face starts at x = 1.0, hits x = 3.0 at exact toi = 2.0 / 10.0 = 0.2.
    let thin_sheet = SpatialMesh::from_indexed(
        &[
            Vec3::new(3.0, -1.0, -1.0),
            Vec3::new(3.0, 2.0, -1.0),
            Vec3::new(3.0, 2.0, 2.0),
            Vec3::new(3.0, -1.0, 2.0),
        ],
        &[[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    assert!(!thin_sheet.is_closed_manifold());
    let sheet_hit = sweep_mesh_collision(
        &cube,
        &thin_sheet,
        SweepMotion::translation(Vec3::new(10.0, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(sheet_hit.hit);
    assert!(
        (sheet_hit.toi.unwrap() - 0.2).abs() < 1e-4,
        "thin sheet toi={:?}",
        sheet_hit.toi
    );
    assert!((sheet_hit.safe_distance - 2.0).abs() < 1e-3);
    assert!((sheet_hit.contact_normal.unwrap() - Vec3::NEG_X).length() < 1e-3);

    // 6. Edge-on-edge oblique sweep: two perpendicular bars crossing in XZ.
    //    Bar A: centered at (0, 0, 0), half_extents (0.1, 0.1, 2.0) (long along Z),
    //    Bar B: centered at (0, 1.2, 0), half_extents (2.0, 0.1, 0.1) (long along X).
    //    Sweeping A upward by +2.0m along Y hits bottom of B (y = 1.1) from top of A (y = 0.1) -> toi = 0.5!
    let bar_a = box_mesh(Vec3::ZERO, Vec3::new(0.1, 0.1, 2.0), Quat::IDENTITY);
    let bar_b = box_mesh(
        Vec3::new(0.0, 1.2, 0.0),
        Vec3::new(2.0, 0.1, 0.1),
        Quat::IDENTITY,
    );
    let edge_hit = sweep_mesh_collision(
        &bar_a,
        &bar_b,
        SweepMotion::translation(Vec3::new(0.0, 2.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(edge_hit.hit);
    assert!((edge_hit.toi.unwrap() - 0.5).abs() < 1e-4);
    assert!((edge_hit.contact_normal.unwrap() - Vec3::NEG_Y).length() < 1e-3);

    // 7. Tangential sliding on a flat floor (zero false positive).
    let floor = box_mesh(
        Vec3::new(5.0, -0.5, 0.5),
        Vec3::new(6.0, 0.5, 2.0),
        Quat::IDENTITY,
    );
    let slide = sweep_mesh_collision(
        &cube,
        &floor,
        SweepMotion::translation(Vec3::new(4.0, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(!slide.hit, "tangential floor sliding must not false-hit");
    assert!(slide.toi.is_none());
    assert!((slide.safe_distance - 4.0).abs() < 1e-4);

    // 8. Positive clearance sweep (clearance = 0.25m): stops at safe_distance = 0.75m (toi = 0.375).
    let clear_opts = SweepOptions {
        clearance: 0.25,
        ..Default::default()
    };
    let buf_hit = sweep_mesh_collision_with_options(
        &cube,
        &wall,
        SweepMotion::translation(Vec3::new(2.0, 0.0, 0.0)).unwrap(),
        clear_opts,
    )
    .unwrap();
    assert!(buf_hit.hit);
    assert!(
        (buf_hit.toi.unwrap() - 0.375).abs() < 2e-3,
        "clearance toi={:?}",
        buf_hit.toi
    );
    assert!((buf_hit.safe_distance - 0.75).abs() < 3e-3);
}

#[test]
fn sg2_sweep_rotation_and_combined_rigid_exact_analytical_toi() {
    // 1. Exact analytical rotational sweep:
    //    Arm occupies x in [1.0, 2.0], y in [0.0, 1.0], z in [0.0, 0.2].
    //    Rotate by -90 deg around (pivot = 0, axis = +Y) so +X swings toward +Z.
    //    Wall plane lies at z = 1.0 (box z in [1.0, 2.0]).
    //    Outer leading corner (2.0, y, 0.2) hits z = 1.0 at exact theta = asin(1/R) - atan2(0.2, 2.0).
    let arm = box_mesh(
        Vec3::new(1.5, 0.5, 0.1),
        Vec3::new(0.5, 0.5, 0.1),
        Quat::IDENTITY,
    );
    let wall = box_mesh(
        Vec3::new(0.0, 0.5, 1.5),
        Vec3::new(5.0, 0.5, 0.5),
        Quat::IDENTITY,
    );

    let r = (2.0_f32 * 2.0 + 0.2 * 0.2).sqrt();
    let phi0 = 0.2_f32.atan2(2.0);
    let theta_hit = (1.0 / r).asin() - phi0;
    let total_angle = std::f32::consts::FRAC_PI_2;
    let expected_toi = theta_hit / total_angle;

    let rot_hit = sweep_mesh_collision(
        &arm,
        &wall,
        SweepMotion::rotation_deg(Vec3::ZERO, Vec3::Y, -90.0).unwrap(),
    )
    .unwrap();
    assert!(rot_hit.hit);
    assert!(!rot_hit.initially_colliding);
    assert!(
        (rot_hit.toi.unwrap() - expected_toi).abs() < 2e-3,
        "expected toi={expected_toi}, got {:?}",
        rot_hit.toi
    );
    assert!(
        (rot_hit.safe_angle_deg - theta_hit.to_degrees()).abs() < 0.2,
        "expected angle={} deg, got {} deg",
        theta_hit.to_degrees(),
        rot_hit.safe_angle_deg
    );
    assert!((rot_hit.contact_point.unwrap().z - 1.0).abs() < 5e-3);
    assert!((rot_hit.contact_normal.unwrap() - Vec3::NEG_Z).length() < 5e-2);

    // 2. Rotating +90 deg away from the wall -> collision-free!
    let rot_away = sweep_mesh_collision(
        &arm,
        &wall,
        SweepMotion::rotation_deg(Vec3::ZERO, Vec3::Y, 90.0).unwrap(),
    )
    .unwrap();
    assert!(!rot_away.hit);
    assert!(rot_away.toi.is_none());
    assert!((rot_away.safe_angle_deg - 90.0).abs() < 1e-3);

    // 3. Spinning flat on top of a floor around +Y -> zero tangential false positive!
    let cube = box_mesh(Vec3::new(0.5, 0.5, 0.5), Vec3::splat(0.5), Quat::IDENTITY);
    let floor = box_mesh(
        Vec3::new(0.5, -0.5, 0.5),
        Vec3::new(5.0, 0.5, 5.0),
        Quat::IDENTITY,
    );
    let spin = sweep_mesh_collision(
        &cube,
        &floor,
        SweepMotion::rotation_deg(Vec3::new(0.5, 0.0, 0.5), Vec3::Y, 90.0).unwrap(),
    )
    .unwrap();
    assert!(!spin.hit, "spinning flat on floor must not false-hit");
    assert!((spin.safe_angle_deg - 90.0).abs() < 1e-3);

    // 4. Combined translation + rotation screw sweep into wall:
    //    verify posed mesh at `toi` is collision-free and posed mesh at `toi + 0.02` collides.
    let screw = SweepMotion::rigid(
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::ZERO,
        Vec3::Y,
        -std::f32::consts::FRAC_PI_2,
    )
    .unwrap();
    let screw_hit = sweep_mesh_collision(&arm, &wall, screw).unwrap();
    assert!(screw_hit.hit);
    let toi = screw_hit.toi.unwrap();
    assert!(toi > 0.05 && toi < expected_toi);
    let pose_at_toi = arm
        .transformed_rigid(
            screw.rotation_at(toi),
            screw.pivot,
            screw.translation_at(toi),
        )
        .unwrap();
    assert!(
        !check_mesh_collision(&pose_at_toi, &wall, CollisionMode::TriangleBvh)
            .unwrap()
            .colliding
    );
    let t_after = (toi + 0.02).min(1.0);
    let pose_after = arm
        .transformed_rigid(
            screw.rotation_at(t_after),
            screw.pivot,
            screw.translation_at(t_after),
        )
        .unwrap();
    assert!(
        check_mesh_collision(&pose_after, &wall, CollisionMode::TriangleBvh)
            .unwrap()
            .colliding
    );

    // 5. Concave L-shape rotational sweep: arm rotating cleanly inside empty notch vs hitting arm.
    let l_mesh = l_shape_mesh(Vec3::ZERO);
    let small_box = box_mesh(Vec3::new(2.0, 2.0, 0.5), Vec3::splat(0.3), Quat::IDENTITY);
    let notch_spin = sweep_mesh_collision(
        &small_box,
        &l_mesh,
        SweepMotion::rotation_deg(Vec3::new(2.0, 2.0, 0.5), Vec3::Z, 45.0).unwrap(),
    )
    .unwrap();
    assert!(!notch_spin.hit);

    let into_arm = sweep_mesh_collision(
        &small_box,
        &l_mesh,
        SweepMotion::translation(Vec3::new(-1.5, 0.0, 0.0)).unwrap(),
    )
    .unwrap();
    assert!(into_arm.hit);
    // Box left edge at x = 1.7 hits vertical arm right face at x = 1.0 -> distance 0.7 / 1.5.
    assert!((into_arm.toi.unwrap() - (0.7 / 1.5)).abs() < 1e-3);
}

#[test]
fn sg2_rejects_invalid_collision_and_sweep_inputs() {
    let cube = box_mesh(Vec3::ZERO, Vec3::splat(1.0), Quat::IDENTITY);
    let other = box_mesh(Vec3::new(3.0, 0.0, 0.0), Vec3::splat(1.0), Quat::IDENTITY);

    assert!(compute_collision_resolution(&cube, &other, -0.1, CollisionMode::TriangleBvh).is_err());
    assert!(
        compute_collision_resolution(&cube, &other, f32::NAN, CollisionMode::TriangleBvh).is_err()
    );
    assert!(SweepMotion::translation(Vec3::NAN).is_err());
    assert!(SweepMotion::rotation(Vec3::ZERO, Vec3::ZERO, 1.0).is_err());
    assert!(SweepMotion::rotation(Vec3::ZERO, Vec3::Y, f32::INFINITY).is_err());
    assert!(sweep_mesh_collision_with_options(
        &cube,
        &other,
        SweepMotion::translation(Vec3::X).unwrap(),
        SweepOptions {
            clearance: -0.05,
            ..Default::default()
        },
    )
    .is_err());
    assert!(sweep_mesh_collision_with_options(
        &cube,
        &other,
        SweepMotion::translation(Vec3::X).unwrap(),
        SweepOptions {
            tolerance: 0.0,
            ..Default::default()
        },
    )
    .is_err());
    assert!(sweep_mesh_collision_with_options(
        &cube,
        &other,
        SweepMotion::translation(Vec3::X).unwrap(),
        SweepOptions {
            max_iterations: 0,
            ..Default::default()
        },
    )
    .is_err());
}
