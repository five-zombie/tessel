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
