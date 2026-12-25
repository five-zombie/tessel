use super::primitives::point_in_ccw_triangle_2d;
use super::*;
use crate::mesh::{FaceId, PrimitiveKind};
use crate::palette::PaletteIndex;
use crate::voxel::VoxelVolume;
use glam::Vec3;

use crate::voxel::VoxelCoord;

#[test]
fn cube_extrude_adds_four_side_faces() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    assert_eq!(cube.faces.len(), 6);
    let extruded = extrude_face(&cube, FaceId(4), 0.5).unwrap();
    assert_eq!(extruded.faces.len(), 10);
    assert_eq!(extruded.to_triangulated_flat().indices.len(), 60);
}

#[test]
fn voxel_to_lowpoly_welds_shared_vertices() {
    let mut vol = VoxelVolume::new();
    let c = PaletteIndex::new(4).unwrap();
    vol.set(VoxelCoord::new(0, 0, 0), Some(c));
    let mesh = voxel_to_lowpoly(&vol, 0.1);
    assert_eq!(mesh.vertices.len(), 8);
    assert_eq!(mesh.triangle_count(), 12);
}

#[test]
fn raycast_picks_front_face_of_cube() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let hit = raycast_mesh_face(&cube, Vec3::new(0.0, 0.5, 3.0), Vec3::new(0.0, 0.0, -1.0));
    assert_eq!(hit, Some(FaceId(0))); // +Z front face
}

#[test]
fn lathe_dome_has_outward_normals_and_pole_collapse() {
    let mat = PaletteIndex::new(3).unwrap();
    let profile = [[0.5, 0.0], [0.5, 0.3], [0.35, 0.55], [0.0, 0.65]];
    let dome = create_lathe_mesh(&profile, 12, 360.0, true, mat).unwrap();
    // 3 rings of 12 + 1 collapsed top pole = 37 vertices
    assert_eq!(dome.vertices.len(), 37);
    // 2 quad bands (24) + 1 top cap band of tris (12) + 1 bottom cap (1) = 37 faces
    assert_eq!(dome.faces.len(), 37);
    let tri = dome.to_triangulated_flat();
    assert!(tri.vertices[0].normal[2] > 0.5);
}

#[test]
fn lathe_partial_arc_visor_centers_on_front_z() {
    let mat = PaletteIndex::new(5).unwrap();
    let profile = [[0.4, 0.0], [0.4, 0.25]];
    let visor = create_lathe_mesh(&profile, 8, 180.0, true, mat).unwrap();
    assert_eq!(visor.faces.len(), 8);
    let (lo, hi) = visor.bounds();
    assert!(hi.z > 0.35 && lo.z >= -1e-4, "180° visor faces +Z front");
}

#[test]
fn extruded_polygon_normalizes_cw_input_and_caps_both_sides() {
    let mat = PaletteIndex::new(2).unwrap();
    // Deliberately clockwise square
    let cw = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    let mesh = create_extruded_polygon(&cw, 0.2, mat).unwrap();
    assert_eq!(mesh.vertices.len(), 8);
    assert_eq!(mesh.faces.len(), 8); // 2 front tris + 2 back tris + 4 side quads
    let tri = mesh.to_triangulated_flat();
    // Front cap normal must point +Z
    assert!(tri.vertices[0].normal[2] > 0.99);
    // Reject degenerate collinear polygon
    assert!(create_extruded_polygon(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], 0.2, mat).is_err());
}

#[test]
fn extruded_concave_polygon_ear_clips_without_bridging_concavity() {
    let mat = PaletteIndex::new(3).unwrap();
    // Concave C-shape polygon (CCW) with a deep notch at x in [0.4, 1.0], y in [0.3, 0.7]
    let c_shape = [
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, 0.3],
        [0.4, 0.3],
        [0.4, 0.7],
        [1.0, 0.7],
        [1.0, 1.0],
        [0.0, 1.0],
    ];
    let mesh = create_extruded_polygon(&c_shape, 0.2, mat).unwrap();
    let n = c_shape.len();
    assert_eq!(mesh.vertices.len(), n * 2);
    // Expected area of C-shape = 1.0 - (0.6 * 0.4) = 0.76
    let front_cap_area: f32 = mesh
        .faces
        .iter()
        .take(n - 2)
        .map(|f| {
            let a = mesh.vertices[f.vertices[0]];
            let b = mesh.vertices[f.vertices[1]];
            let c = mesh.vertices[f.vertices[2]];
            let area_z = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
            assert!(area_z > 0.0, "every front cap triangle must be CCW (+Z)");
            0.5 * area_z
        })
        .sum();
    assert!(
        (front_cap_area - 0.76).abs() < 1e-4,
        "front cap area {front_cap_area} must equal concave C-shape area 0.76"
    );
    // Verify no front cap triangle covers the concave notch center (0.75, 0.5)
    let notch = [0.75, 0.5];
    for f in mesh.faces.iter().take(n - 2) {
        let a = [
            mesh.vertices[f.vertices[0]].x,
            mesh.vertices[f.vertices[0]].y,
        ];
        let b = [
            mesh.vertices[f.vertices[1]].x,
            mesh.vertices[f.vertices[1]].y,
        ];
        let c = [
            mesh.vertices[f.vertices[2]].x,
            mesh.vertices[f.vertices[2]].y,
        ];
        assert!(
            !point_in_ccw_triangle_2d(notch, a, b, c, 1e-6),
            "ear-clipped cap triangle must not bridge concave notch"
        );
    }

    // Reject self-intersecting bowtie polygon with nonzero net area
    let self_intersecting = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.8]];
    assert!(create_extruded_polygon(&self_intersecting, 0.2, mat).is_err());

    // Sub-millimeter concave polygon (scale 0.0005) still triangulates with exact area
    let tiny_scale = 0.0005f32;
    let tiny_c: Vec<[f32; 2]> = c_shape
        .iter()
        .map(|&[x, y]| [x * tiny_scale, y * tiny_scale])
        .collect();
    let tiny_mesh = create_extruded_polygon(&tiny_c, 0.01, mat).unwrap();
    let tiny_area: f32 = tiny_mesh
        .faces
        .iter()
        .take(n - 2)
        .map(|f| {
            let a = tiny_mesh.vertices[f.vertices[0]];
            let b = tiny_mesh.vertices[f.vertices[1]];
            let c = tiny_mesh.vertices[f.vertices[2]];
            0.5 * ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x))
        })
        .sum();
    let expected_tiny = 0.76 * tiny_scale * tiny_scale;
    assert!(
        (tiny_area - expected_tiny).abs() < expected_tiny * 1e-3,
        "tiny concave area {tiny_area} must match {expected_tiny}"
    );
}

#[test]
fn loft_mesh_connects_tapered_rings_with_outward_normals() {
    let mat = PaletteIndex::new(4).unwrap();
    let ring = |y: f32, r: f32| {
        vec![
            Vec3::new(0.0, y, r),
            Vec3::new(r, y, 0.0),
            Vec3::new(0.0, y, -r),
            Vec3::new(-r, y, 0.0),
        ]
    };
    let mesh = create_loft_mesh(
        &[ring(0.0, 0.5), ring(0.5, 0.35), ring(1.0, 0.2)],
        true,
        mat,
    )
    .unwrap();
    assert_eq!(mesh.vertices.len(), 12);
    assert_eq!(mesh.faces.len(), 10); // 8 side quads + 2 caps
    let tri = mesh.to_triangulated_flat();
    assert!(tri.vertices[0].normal[2] > 0.4 && tri.vertices[0].normal[0] > 0.4);
}

#[test]
fn smooth_subdivide_turns_cube_into_rounded_mesh_and_sphere() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let round1 = smooth_subdivide_mesh(&cube).unwrap();
    assert_eq!(round1.faces.len(), 24);
    assert_eq!(round1.vertices.len(), 26);

    let round2 = smooth_subdivide_mesh(&round1).unwrap();
    assert_eq!(round2.faces.len(), 96);
    assert_eq!(round2.to_triangulated_flat().indices.len(), 96 * 6);
}

#[test]
fn smooth_shading_averages_vertex_normals_across_shared_corners() {
    let mat = PaletteIndex::new(4).unwrap();
    let mut cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let flat_n = cube.to_triangulated_flat().vertices[0].normal;
    cube.smooth_shading = true;
    let smooth_n = cube.to_triangulated_flat().vertices[0].normal;
    // Flat normal is axis-aligned [0, 0, 1]; smooth corner normal averages all 3 adjacent faces.
    assert!((flat_n[0]).abs() < 1e-4 && (flat_n[1]).abs() < 1e-4);
    assert!(smooth_n[0].abs() > 0.3 && smooth_n[1].abs() > 0.3 && smooth_n[2].abs() > 0.3);
}

#[test]
fn translate_face_moves_selected_face_vertices() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let before_z = cube.vertices[cube.faces[0].vertices[0]].z;
    let moved = translate_face(&cube, FaceId(0), Vec3::new(0.0, 0.0, 0.5)).unwrap();
    let after_z = moved.vertices[moved.faces[0].vertices[0]].z;
    assert!((after_z - before_z - 0.5).abs() < 1e-5);
}

#[test]
fn primitives_sphere_torus_capsule_have_valid_geometry() {
    let mat = PaletteIndex::new(4).unwrap();
    for kind in [
        PrimitiveKind::Sphere,
        PrimitiveKind::Torus,
        PrimitiveKind::Capsule,
    ] {
        let mesh = create_primitive(kind, 1.0, mat);
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.faces.is_empty());
        assert!(mesh.smooth_shading);
        assert!(mesh.triangle_count() > 20);
    }
}

#[test]
fn bevel_mesh_chamfers_cube_edges_and_corners() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let beveled = bevel_mesh(&cube, 0.2).unwrap();
    // 6 main faces + 12 edge chamfer quads + 8 corner triangles = 26 faces
    assert_eq!(beveled.faces.len(), 26);
    assert_eq!(beveled.vertices.len(), 24);
}

#[test]
fn curve_tube_and_decimate_produce_valid_lowpoly_meshes() {
    let mat = PaletteIndex::new(4).unwrap();
    let strap = create_curve_tube(
        &[
            Vec3::new(0.0, 0.2, 0.0),
            Vec3::new(0.2, 0.6, 0.1),
            Vec3::new(0.0, 1.0, 0.0),
        ],
        0.08,
        0.3,
        mat,
    )
    .unwrap();
    assert!(strap.faces.len() > 20);
    let decimated = decimate_mesh(&strap, 0.5).unwrap();
    assert!(!decimated.faces.is_empty());
    assert!(decimated.vertices.len() < strap.vertices.len());
}

#[test]
fn move_vertices_shifts_only_listed_corners() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let untouched = cube.vertices[1];
    let moved = move_mesh_vertices(&cube, &[0], Vec3::new(0.25, 0.0, 0.0)).unwrap();
    assert!((moved.vertices[0].x - (cube.vertices[0].x + 0.25)).abs() < 1e-6);
    assert_eq!(moved.vertices[1], untouched);
}

#[test]
fn move_vertices_rejects_bad_input() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    assert!(move_mesh_vertices(&cube, &[], Vec3::ONE).is_err());
    assert!(move_mesh_vertices(&cube, &[999], Vec3::ONE).is_err());
    assert!(move_mesh_vertices(&cube, &[0], Vec3::new(f32::NAN, 0.0, 0.0)).is_err());
}

#[test]
fn set_mesh_vertex_places_corner_absolutely() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let target = Vec3::new(0.1, 0.2, 0.3);
    let moved = set_mesh_vertex(&cube, 2, target).unwrap();
    assert_eq!(moved.vertices[2], target);
    assert!(set_mesh_vertex(&cube, 999, target).is_err());
    assert!(set_mesh_vertex(&cube, 0, Vec3::new(f32::INFINITY, 0.0, 0.0)).is_err());
}

#[test]
fn set_face_uvs_stores_manual_unwrap() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let unwrapped = set_face_uvs(&cube, FaceId(0), &uvs).unwrap();
    assert_eq!(unwrapped.faces[0].uvs, uvs);
    // Tiled UVs outside [0, 1] are preserved unclamped within [-64, 64] for repeat wrap (#29).
    let tiled = set_face_uvs(
        &cube,
        FaceId(0),
        &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, -1.0]],
    )
    .unwrap();
    assert_eq!(tiled.faces[0].uvs[1], [4.0, 0.0]);
    assert_eq!(tiled.faces[0].uvs[2], [4.0, 4.0]);
    assert_eq!(tiled.faces[0].uvs[3], [0.0, -1.0]);
    assert!(set_face_uvs(
        &cube,
        FaceId(0),
        &[[0.0, 0.0], [65.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    )
    .is_err());
    assert!(set_face_uvs(
        &cube,
        FaceId(0),
        &[[0.0, 0.0], [f32::NAN, 0.0], [1.0, 1.0], [0.0, 1.0]],
    )
    .is_err());
}

#[test]
fn set_face_uvs_rejects_bad_input() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    assert!(set_face_uvs(&cube, FaceId(99), &[[0.0, 0.0]; 4]).is_err());
    assert!(set_face_uvs(&cube, FaceId(0), &[[0.0, 0.0]; 3]).is_err());
    assert!(set_face_uvs(&cube, FaceId(0), &[[f32::NAN, 0.0]; 4]).is_err());
}

#[test]
fn set_vertex_weights_normalizes_and_rejects_bad_input() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let painted = set_vertex_weights(&cube, &[0, 1], [2, 3, 0, 0], [3.0, 1.0, 0.0, 0.0]).unwrap();
    let w = painted.skin_weights[&0];
    assert_eq!(w.joints, [2, 3, 0, 0]);
    assert!((w.weights[0] - 0.75).abs() < 1e-6);
    assert!((w.weights[1] - 0.25).abs() < 1e-6);
    assert!((w.weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    assert_eq!(painted.skin_weights[&1], w);
    assert!(!painted.skin_weights.contains_key(&2));

    assert!(set_vertex_weights(&cube, &[], [0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]).is_err());
    assert!(set_vertex_weights(&cube, &[99], [0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]).is_err());
    assert!(set_vertex_weights(&cube, &[0], [0, 0, 0, 0], [0.0, 0.0, 0.0, 0.0]).is_err());
    assert!(set_vertex_weights(&cube, &[0], [0, 0, 0, 0], [-1.0, 1.0, 0.0, 0.0]).is_err());
    assert!(set_vertex_weights(&cube, &[0], [0, 0, 0, 0], [f32::NAN, 0.0, 0.0, 0.0]).is_err());
}

#[test]
fn clear_vertex_weights_clears_all_or_listed() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let painted =
        set_vertex_weights(&cube, &[0, 1, 2], [0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]).unwrap();
    let partial = clear_vertex_weights(&painted, Some(&[0])).unwrap();
    assert!(!partial.skin_weights.contains_key(&0));
    assert!(partial.skin_weights.contains_key(&1));
    let cleared = clear_vertex_weights(&painted, None).unwrap();
    assert!(cleared.skin_weights.is_empty());
    assert!(clear_vertex_weights(&painted, Some(&[99])).is_err());
}

#[test]
fn morph_deltas_accumulate_and_clear() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let m1 = add_morph_delta(&cube, "Smile", &[0, 1], Vec3::new(0.0, 0.1, 0.0)).unwrap();
    assert_eq!(m1.morphs.len(), 1);
    assert_eq!(m1.morphs[0].name, "Smile");
    let m2 = add_morph_delta(&m1, "Smile", &[0], Vec3::new(0.0, 0.1, 0.0)).unwrap();
    assert_eq!(m2.morphs[0].deltas[&0], Vec3::new(0.0, 0.2, 0.0));
    assert_eq!(m2.morphs[0].deltas[&1], Vec3::new(0.0, 0.1, 0.0));
    // Cancelling deltas prune the vertex; empty targets are dropped.
    let m3 = add_morph_delta(&m2, "Smile", &[0, 1], Vec3::new(0.0, -0.1, 0.0)).unwrap();
    assert_eq!(m3.morphs.len(), 1);
    assert!(!m3.morphs[0].deltas.contains_key(&1));
    let cleared = clear_morphs(&m3, Some("Smile")).unwrap();
    assert!(cleared.morphs.is_empty());
    // Missing names are a no-op; None clears all.
    let kept = clear_morphs(&m3, Some("Frown")).unwrap();
    assert_eq!(kept.morphs.len(), 1);
    let all = clear_morphs(&m3, None).unwrap();
    assert!(all.morphs.is_empty());

    assert!(add_morph_delta(&cube, "", &[0], Vec3::ONE).is_err());
    assert!(add_morph_delta(&cube, "X", &[], Vec3::ONE).is_err());
    assert!(add_morph_delta(&cube, "X", &[99], Vec3::ONE).is_err());
    assert!(add_morph_delta(&cube, "X", &[0], Vec3::new(f32::NAN, 0.0, 0.0)).is_err());
}

#[test]
fn morphs_survive_move_but_not_rebuild() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let morphed = add_morph_delta(&cube, "Smile", &[0], Vec3::new(0.0, 0.1, 0.0)).unwrap();
    let moved = move_mesh_vertices(&morphed, &[0], Vec3::new(0.1, 0.0, 0.0)).unwrap();
    assert_eq!(moved.morphs.len(), 1);
    let beveled = bevel_mesh(&morphed, 0.2).unwrap();
    assert!(beveled.morphs.is_empty());
}

#[test]
fn skin_weights_survive_move_but_not_rebuild() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let painted = set_vertex_weights(&cube, &[0], [5, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]).unwrap();
    let moved = move_mesh_vertices(&painted, &[0], Vec3::new(0.1, 0.0, 0.0)).unwrap();
    assert_eq!(moved.skin_weights[&0].joints, [5, 0, 0, 0]);
    let beveled = bevel_mesh(&painted, 0.2).unwrap();
    assert!(beveled.skin_weights.is_empty());
}

#[test]
fn weight_paint_brush_blends_smoothly_and_normalizes() {
    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    // Seed vertex 0 with joint 1 weight 1.0
    let seeded = set_vertex_weights(&cube, &[0], [1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]).unwrap();
    let v0 = seeded.vertices[0];

    // Paint joint 3 directly on vertex 0 with strength 0.5 -> expect 50/50 blend between joint 1 and joint 3
    let painted = paint_vertex_weights_brush(&seeded, v0, 0.25, 3, 0.5, None)
        .unwrap()
        .expect("vertex 0 must be within radius");
    let w = painted.skin_weights[&0];
    let sum: f32 = w.weights.iter().sum();
    assert!((sum - 1.0).abs() < 1e-5, "weights must normalize to 1.0");
    assert!(w.joints.contains(&1) && w.joints.contains(&3));

    // Hit point far outside mesh returns Ok(None)
    let missed =
        paint_vertex_weights_brush(&seeded, Vec3::new(10.0, 10.0, 10.0), 0.25, 3, 0.5, None)
            .unwrap();
    assert!(missed.is_none());

    // Invalid radius/strength errors cleanly
    assert!(paint_vertex_weights_brush(&seeded, v0, 0.0, 3, 0.5, None).is_err());
    assert!(paint_vertex_weights_brush(&seeded, v0, 0.25, 3, 1.5, None).is_err());

    // Duplicate base joints are merged and NaN vertices are skipped safely
    let mut dup_mesh = set_vertex_weights(&cube, &[0], [1, 1, 2, 0], [0.4, 0.4, 0.2, 0.0]).unwrap();
    dup_mesh.vertices[1] = Vec3::new(f32::NAN, 0.0, 0.0);
    let dup_painted = paint_vertex_weights_brush(&dup_mesh, v0, 0.25, 3, 0.5, None)
        .unwrap()
        .unwrap();
    let dw = dup_painted.skin_weights[&0];
    assert_eq!(dw.joints[0], 3);
    assert_eq!(dw.joints[1], 1);
    assert_eq!(dw.joints[2], 2);
    assert!((dw.weights[0] - 0.5).abs() < 1e-4);
    assert!((dw.weights[1] - 0.4).abs() < 1e-4);
    assert!((dw.weights[2] - 0.1).abs() < 1e-4);
    assert!(!dup_painted.skin_weights.contains_key(&1));
}

#[test]
fn d1c_auto_smooth_splits_sharp_edges_and_smooths_curved_sides() {
    let mat = PaletteIndex::new(1).unwrap();
    // PrimitiveKind::Cylinder is an 8-segment prism: side dihedral angle = 45°, cap rim = 90°.
    let mut cyl = create_primitive(PrimitiveKind::Cylinder, 2.0, mat);
    cyl.smooth_shading = true;

    // At 40° (< 45°), even the 45° side edges stay hard-faceted.
    cyl.auto_smooth_angle_deg = Some(40.0);
    let tri_40 = cyl.to_triangulated_flat();
    let flat_40_radial = tri_40
        .vertices
        .iter()
        .filter(|v| {
            let n = Vec3::from_array(v.normal);
            let p_xz = Vec3::new(v.position[0], 0.0, v.position[2]).normalize_or_zero();
            n.y.abs() < 0.01 && p_xz.length_squared() > 0.5 && n.dot(p_xz).abs() > 0.98
        })
        .count();
    assert_eq!(
        flat_40_radial, 0,
        "40° threshold must keep 45° side edges split (|dot| = cos(22.5°) ≈ 0.924)"
    );

    // At 50° (45° <= 50° < 90°), side quads smooth radially while 90° caps stay razor-sharp!
    cyl.auto_smooth_angle_deg = Some(50.0);
    let tri = cyl.to_triangulated_flat();
    let mut cap_normals_exact_y = 0usize;
    let mut side_normals_smooth_radial = 0usize;
    for v in &tri.vertices {
        let n = Vec3::from_array(v.normal);
        if n.y.abs() > 0.999 {
            cap_normals_exact_y += 1;
        } else if n.y.abs() < 0.01 {
            // Side normal must be purely horizontal (zero bleeding from 90° top/bottom caps!)
            let p_xz = Vec3::new(v.position[0], 0.0, v.position[2]).normalize_or_zero();
            if p_xz.length_squared() > 0.5 && n.dot(p_xz).abs() > 0.98 {
                side_normals_smooth_radial += 1;
            }
        }
    }
    assert!(
        cap_normals_exact_y >= 12,
        "caps must preserve sharp ±Y normals"
    );
    assert!(
        side_normals_smooth_radial >= 24,
        "cylinder barrel vertices must smooth radially without cap normal bleed"
    );

    // By contrast, full smooth shading (auto_smooth_angle_deg = None) tilts cap/side normals!
    cyl.auto_smooth_angle_deg = None;
    let full_smooth = cyl.to_triangulated_flat();
    let tilted_count = full_smooth
        .vertices
        .iter()
        .filter(|v| v.normal[1].abs() > 0.15 && v.normal[1].abs() < 0.95)
        .count();
    assert!(
        tilted_count > 0,
        "full smooth without auto_smooth_angle_deg should blend across 90° rim"
    );
}

#[test]
fn d1d_proportional_editing_falloff_curves_respect_radius_and_ordering() {
    let mat = PaletteIndex::new(1).unwrap();
    // 1D chain of vertices at x = 0, 0.5, 1.0, 2.0
    let mut mesh = create_primitive(PrimitiveKind::Plane, 2.0, mat);
    mesh.vertices = vec![
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.5, 0.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
    ];

    let delta = Vec3::new(0.0, 1.0, 0.0);
    let (lin, cnt_l) =
        move_mesh_vertices_proportional(&mesh, &[0], delta, Some(1.0), ProportionalFalloff::Linear)
            .unwrap();
    let (smo, cnt_s) =
        move_mesh_vertices_proportional(&mesh, &[0], delta, Some(1.0), ProportionalFalloff::Smooth)
            .unwrap();
    let (shp, cnt_p) =
        move_mesh_vertices_proportional(&mesh, &[0], delta, Some(1.0), ProportionalFalloff::Sharp)
            .unwrap();

    assert_eq!(cnt_l, 2);
    assert_eq!(cnt_s, 2);
    assert_eq!(cnt_p, 2);
    // Vertex 0 moves full delta; vertices at dist >= radius stay untouched
    for m in [&lin, &smo, &shp] {
        assert!((m.vertices[0].y - 1.0).abs() < 1e-5);
        assert!((m.vertices[2].y - 0.0).abs() < 1e-5);
        assert!((m.vertices[3].y - 0.0).abs() < 1e-5);
    }
    // At u = 0.5: Linear = 0.5, Smooth = 0.5, Sharp = 0.25
    assert!((lin.vertices[1].y - 0.5).abs() < 1e-5);
    assert!((smo.vertices[1].y - 0.5).abs() < 1e-5);
    assert!((shp.vertices[1].y - 0.25).abs() < 1e-5);

    // At u = 0.25: Smooth (0.84375) > Linear (0.75) > Sharp (0.5625)
    mesh.vertices[1] = Vec3::new(0.25, 0.0, 0.0);
    let (lin2, _) =
        move_mesh_vertices_proportional(&mesh, &[0], delta, Some(1.0), ProportionalFalloff::Linear)
            .unwrap();
    let (smo2, _) =
        move_mesh_vertices_proportional(&mesh, &[0], delta, Some(1.0), ProportionalFalloff::Smooth)
            .unwrap();
    let (shp2, _) =
        move_mesh_vertices_proportional(&mesh, &[0], delta, Some(1.0), ProportionalFalloff::Sharp)
            .unwrap();
    assert!(smo2.vertices[1].y > lin2.vertices[1].y);
    assert!(lin2.vertices[1].y > shp2.vertices[1].y);
}

#[test]
fn te3_tier_aware_primitives_sub_5mm_precision_and_preflight_coarse_warning() {
    use crate::mesh::pipeline::preflight_check_scene_with_options;
    use crate::scene::{GroupPath, GroupTypeFile, RenderRefEntry, SceneState};

    const { assert!(MIN_PRIMITIVE_SIZE <= 0.0005) };
    let mat = PaletteIndex::new(4).unwrap();

    // 1. Sub-5mm cylinder preserves real millimeter dimensions and validates cleanly
    let tiny = create_primitive_with_options(
        PrimitiveKind::Cylinder,
        0.0022,
        mat,
        GroupTypeFile::MidHighPoly,
        PrimitiveOptions {
            segments: Some(24),
            ..PrimitiveOptions::default()
        },
    );
    let (lo, hi) = tiny.bounds();
    assert!(((hi.y - lo.y) - 0.0022).abs() < 1e-6);
    assert_eq!(tiny.vertices.len(), 48);
    assert_eq!(tiny.faces.len(), 26);
    assert_eq!(tiny.primitive_segments, Some(24));
    assert!(tiny.smooth_shading);
    assert_eq!(tiny.auto_smooth_angle_deg, Some(45.0));
    let topo = crate::mesh::validate_mesh_topology(&tiny);
    assert!(topo.is_clean, "sub-5mm cylinder must be clean: {topo:?}");
    assert_eq!(topo.degenerate_normals, 0);

    // 2. Tier defaults differ across LowPoly vs MidHighPoly on curved primitives
    let low_cyl = create_primitive_with_options(
        PrimitiveKind::Cylinder,
        1.0,
        mat,
        GroupTypeFile::LowPoly,
        PrimitiveOptions::default(),
    );
    assert_eq!(low_cyl.primitive_segments, Some(8));
    assert!(!low_cyl.smooth_shading);
    assert_eq!(low_cyl.auto_smooth_angle_deg, None);

    let hi_cyl = create_primitive_with_options(
        PrimitiveKind::Cylinder,
        1.0,
        mat,
        GroupTypeFile::MidHighPoly,
        PrimitiveOptions::default(),
    );
    assert_eq!(hi_cyl.primitive_segments, Some(32));
    assert!(hi_cyl.smooth_shading);
    assert_eq!(hi_cyl.auto_smooth_angle_deg, Some(45.0));

    for kind in [
        PrimitiveKind::Cone,
        PrimitiveKind::Sphere,
        PrimitiveKind::Torus,
        PrimitiveKind::Capsule,
    ] {
        let custom = create_primitive_with_options(
            kind,
            1.0,
            mat,
            GroupTypeFile::MidPoly,
            PrimitiveOptions {
                segments: Some(20),
                smooth_shading: Some(true),
                auto_smooth_angle_deg: Some(Some(38.0)),
                ..PrimitiveOptions::default()
            },
        );
        assert_eq!(custom.primitive_segments, Some(20));
        assert!(custom.smooth_shading);
        assert_eq!(custom.auto_smooth_angle_deg, Some(38.0));
    }

    // 3. Preflight warns when coarse primitive (segments <= 8) is used in mid-poly / mid-high-poly
    let mut scene = SceneState::default();
    let root = GroupPath::single_asset_root();
    scene.render_refs.insert(
        root.clone(),
        RenderRefEntry::new(root, GroupTypeFile::MidHighPoly),
    );
    let coarse = create_primitive_with_options(
        PrimitiveKind::Cylinder,
        1.0,
        mat,
        GroupTypeFile::MidHighPoly,
        PrimitiveOptions {
            segments: Some(8),
            ..PrimitiveOptions::default()
        },
    );
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            crate::Command::ImportLowPolyMesh {
                name: "CoarseCyl".into(),
                mesh: Box::new(coarse),
            },
        )
        .unwrap();
    let report = preflight_check_scene_with_options(&scene, 250_000, 10, None);
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "COARSE_PRIMITIVE_FOR_TIER"),
        "expected COARSE_PRIMITIVE_FOR_TIER warning: {:?}",
        report.issues
    );
}

#[test]
fn d05_d06_modifier_polyguard_nan_raycast_and_strict_enum_parsers() {
    use crate::mesh::{
        BillboardMode, BillboardStyle, BillboardTexturePreset, CsgOperation, DisplaceDirection,
        DisplaceNoiseKind, MeshBridgeMode, MeshModifier, PreflightVramPreset, ProportionalFalloff,
        VoxelRemeshMode,
    };

    // D05-01: evaluate_modifier_stack stops expanding when triangle count would exceed ABSOLUTE_POLYGUARD_MAX_TRIANGLES.
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
    let mods = vec![
        MeshModifier::Solidify {
            thickness: 0.05,
            enabled: true,
        };
        24
    ];
    let evaluated = crate::mesh::evaluate_modifier_stack(&cube, &mods);
    assert!(
        evaluated.triangle_count() <= crate::mesh::polyguard::ABSOLUTE_POLYGUARD_MAX_TRIANGLES,
        "modifier stack must respect ABSOLUTE_POLYGUARD_MAX_TRIANGLES, got {}",
        evaluated.triangle_count()
    );
    assert!(evaluated.triangle_count() > cube.triangle_count());

    // D05-02: raycast_mesh_hit rejects non-finite ray origin/direction.
    assert!(raycast_mesh_hit(&cube, Vec3::new(f32::NAN, 0.0, 0.0), Vec3::Z).is_none());
    assert!(raycast_mesh_hit(&cube, Vec3::ZERO, Vec3::new(0.0, f32::INFINITY, 0.0)).is_none());

    // D05-03 & D06-01: All 11 mesh enum parsers allow ASCII spaces/tabs and reject \n, \r\n, NBSP, BOM, ZWSP.
    assert_eq!(
        BillboardMode::parse(" cylindrical\t"),
        Some(BillboardMode::Cylindrical)
    );
    assert_eq!(BillboardMode::parse("cylindrical\n"), None);
    assert_eq!(BillboardStyle::parse("\u{00A0}crossed"), None);
    assert_eq!(BillboardTexturePreset::parse("flame\u{200B}"), None);
    assert_eq!(
        DisplaceNoiseKind::parse(" perlin "),
        Some(DisplaceNoiseKind::Perlin)
    );
    assert_eq!(DisplaceNoiseKind::parse("perlin\r\n"), None);
    assert_eq!(DisplaceDirection::parse("\u{FEFF}normal"), None);
    assert_eq!(ProportionalFalloff::parse("smooth\n"), None);
    assert_eq!(parse_facing_direction(" left\t"), Some(Vec3::X));
    assert_eq!(parse_facing_direction("left\n"), None);
    assert_eq!(PreflightVramPreset::parse("godot4\u{00A0}"), None);
    assert_eq!(
        MeshBridgeMode::parse(" edge_loop "),
        Some(MeshBridgeMode::EdgeLoop)
    );
    assert_eq!(MeshBridgeMode::parse("edge_loop\n"), None);
    assert_eq!(CsgOperation::parse("union\u{200B}"), None);
    assert_eq!(VoxelRemeshMode::parse("\u{FEFF}greedy"), None);
}

#[test]
fn issue_36_all_closed_primitives_have_consistent_outward_winding_and_positive_volume() {
    use crate::math::{generate_beveled_cube_mesh, BeveledCubeParams};
    use crate::mesh::{validate_mesh_topology, PolyMesh};

    let mat = PaletteIndex::new(3).unwrap();
    let signed_volume = |mesh: &PolyMesh| -> f64 {
        let mut vol6 = 0.0_f64;
        for face in &mesh.faces {
            if face.vertices.len() < 3 {
                continue;
            }
            let p0 = mesh.vertices[face.vertices[0]].as_dvec3();
            for fan in 1..(face.vertices.len() - 1) {
                let p1 = mesh.vertices[face.vertices[fan]].as_dvec3();
                let p2 = mesh.vertices[face.vertices[fan + 1]].as_dvec3();
                vol6 += p0.dot(p1.cross(p2));
            }
        }
        vol6 / 6.0
    };

    let beveled_cube = generate_beveled_cube_mesh(&BeveledCubeParams {
        half_extents: Vec3::splat(0.5),
        bevel_radius: 0.1,
        edge_segments: 2,
        material: mat,
        ..BeveledCubeParams::default()
    })
    .unwrap();

    let closed_cases: [(&str, PolyMesh, bool); 7] = [
        (
            "cube",
            create_primitive(PrimitiveKind::Cube, 1.0, mat),
            true,
        ),
        (
            "cylinder",
            create_primitive(PrimitiveKind::Cylinder, 1.0, mat),
            true,
        ),
        (
            "cone",
            create_primitive(PrimitiveKind::Cone, 1.0, mat),
            true,
        ),
        (
            "sphere",
            create_primitive(PrimitiveKind::Sphere, 1.0, mat),
            true,
        ),
        (
            "torus",
            create_primitive(PrimitiveKind::Torus, 1.0, mat),
            false,
        ),
        (
            "capsule",
            create_primitive(PrimitiveKind::Capsule, 1.0, mat),
            true,
        ),
        ("beveled_cube", beveled_cube, true),
    ];

    for (label, mesh, is_convex) in closed_cases {
        let report = validate_mesh_topology(&mesh);
        assert!(
            report.is_clean,
            "{label} must pass validate_mesh_topology cleanly: {report:?}"
        );
        assert_eq!(
            report.inconsistent_winding_edges, 0,
            "{label} has inconsistent winding edges"
        );
        assert_eq!(
            report.inverted_shell_count, 0,
            "{label} has inverted shells"
        );
        assert_eq!(
            report.non_manifold_edges, 0,
            "{label} has non-manifold edges"
        );

        let vol = signed_volume(&mesh);
        assert!(
            vol > 0.0,
            "{label} closed primitive must have strictly positive signed volume, got {vol}"
        );

        if is_convex {
            let (lo, hi) = mesh.bounds();
            let center = (lo + hi) * 0.5;
            for (fi, face) in mesh.faces.iter().enumerate() {
                let fc = face
                    .vertices
                    .iter()
                    .map(|&vi| mesh.vertices[vi])
                    .sum::<Vec3>()
                    / (face.vertices.len() as f32);
                let p0 = mesh.vertices[face.vertices[0]];
                let p1 = mesh.vertices[face.vertices[1]];
                let p2 = mesh.vertices[face.vertices[2]];
                let normal = (p1 - p0).cross(p2 - p0).normalize();
                let dot = (fc - center).dot(normal);
                assert!(
                    dot > 0.0,
                    "{label} face {fi} normal {normal:?} points inward relative to center {center:?} (fc={fc:?}, dot={dot})"
                );
            }
        }
    }
}

#[test]
fn issue_36_validate_topology_preflight_and_recalculate_normals_repair_broken_shells() {
    use crate::mesh::{preflight_check_scene, validate_mesh_topology};
    use crate::scene::SceneState;
    use std::sync::Arc;

    let mat = PaletteIndex::new(2).unwrap();

    // 1. Simulate legacy broken cylinder: 8 side quads inverted, top/bottom caps outward.
    let clean_cyl = create_primitive(PrimitiveKind::Cylinder, 1.0, mat);
    let side_ids: Vec<FaceId> = (0..8).map(FaceId).collect();
    let broken_cyl = flip_normals(&clean_cyl, Some(&side_ids)).unwrap();

    let broken_report = validate_mesh_topology(&broken_cyl);
    assert!(!broken_report.is_clean);
    assert_eq!(broken_report.inconsistent_winding_edges, 16);

    let mut scene = SceneState::new();
    crate::Command::CreatePrimitiveMesh {
        name: "BrokenCyl".into(),
        kind: PrimitiveKind::Cylinder,
        size: 1.0,
        material: mat,
    }
    .apply(&mut scene)
    .unwrap();
    let nid = scene.selected_node.unwrap();
    scene
        .lowpoly_meshes
        .insert(nid, Arc::new(broken_cyl.clone()));
    let pf = preflight_check_scene(&scene, 100_000);
    assert!(
        pf.issues.iter().any(|i| i.code == "INCONSISTENT_WINDING"),
        "preflight must flag INCONSISTENT_WINDING, got {:?}",
        pf.issues
    );

    let (repaired_cyl, stats) = recalculate_normals(&broken_cyl, false).unwrap();
    assert_eq!(stats.flipped_faces, 8);
    assert_eq!(stats.shell_count, 1);
    assert_eq!(stats.closed_shells, 1);
    assert_eq!(stats.open_shells, 0);
    let repaired_report = validate_mesh_topology(&repaired_cyl);
    assert!(repaired_report.is_clean, "{repaired_report:?}");
    assert_eq!(repaired_report.inconsistent_winding_edges, 0);
    assert_eq!(repaired_report.inverted_shell_count, 0);

    // 2. All-inverted cube: consistent edges, negative signed volume.
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let inv_cube = flip_normals(&cube, None).unwrap();
    let inv_report = validate_mesh_topology(&inv_cube);
    assert!(!inv_report.is_clean);
    assert_eq!(inv_report.inconsistent_winding_edges, 0);
    assert_eq!(inv_report.inverted_shell_count, 1);

    scene.lowpoly_meshes.insert(nid, Arc::new(inv_cube.clone()));
    let pf_inv = preflight_check_scene(&scene, 100_000);
    assert!(
        pf_inv.issues.iter().any(|i| i.code == "INVERTED_NORMALS"),
        "preflight must flag INVERTED_NORMALS, got {:?}",
        pf_inv.issues
    );

    let (fixed_cube, cube_stats) = recalculate_normals(&inv_cube, false).unwrap();
    assert_eq!(cube_stats.flipped_faces, 6);
    assert!(validate_mesh_topology(&fixed_cube).is_clean);

    // inside=true intentionally orients closed shell inward.
    let (inward_cube, inward_stats) = recalculate_normals(&cube, true).unwrap();
    assert_eq!(inward_stats.flipped_faces, 6);
    assert_eq!(validate_mesh_topology(&inward_cube).inverted_shell_count, 1);

    // 3. Open shell (capless cylinder with inward side faces) repairs radially outward.
    let mut open_cyl = broken_cyl;
    open_cyl.faces.truncate(8); // drop top & bottom caps
    let (repaired_open, open_stats) = recalculate_normals(&open_cyl, false).unwrap();
    assert_eq!(open_stats.open_shells, 1);
    assert_eq!(open_stats.closed_shells, 0);
    assert_eq!(open_stats.flipped_faces, 8);
    let (lo, hi) = repaired_open.bounds();
    let center = (lo + hi) * 0.5;
    for face in &repaired_open.faces {
        let fc = face
            .vertices
            .iter()
            .map(|&vi| repaired_open.vertices[vi])
            .sum::<Vec3>()
            / (face.vertices.len() as f32);
        let p0 = repaired_open.vertices[face.vertices[0]];
        let p1 = repaired_open.vertices[face.vertices[1]];
        let p2 = repaired_open.vertices[face.vertices[2]];
        assert!((fc - center).dot((p1 - p0).cross(p2 - p0)) > 0.0);
    }
}

#[test]
fn project_uvs_maintains_positive_uv_winding_on_box_spherical_cylindrical() {
    use crate::math::analyze_mesh_uv_texel_density;
    use crate::mesh::texture::UvProjection;

    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let r1 = smooth_subdivide_mesh(&cube).unwrap();
    let quad_sphere = smooth_subdivide_mesh(&r1).unwrap();
    assert_eq!(quad_sphere.faces.len(), 96);

    for (mode, label) in [
        (UvProjection::Box, "box"),
        (UvProjection::CylindricalY, "cylindrical"),
        (UvProjection::Spherical, "spherical"),
    ] {
        let projected = project_uvs(&quad_sphere, mode).unwrap();
        let report = analyze_mesh_uv_texel_density(&projected, 512);
        assert_eq!(
            report.flipped_face_count, 0,
            "{label} projection must not flip UV winding on outward faces (report: {report:?})"
        );
    }

    // Verify PlanarX/PlanarY/PlanarZ produce positive UV winding on their matching front faces.
    for (mode, axis, label) in [
        (UvProjection::PlanarX, Vec3::X, "planar_x"),
        (UvProjection::PlanarY, Vec3::Y, "planar_y"),
        (UvProjection::PlanarZ, Vec3::Z, "planar_z"),
    ] {
        let projected = project_uvs(&cube, mode).unwrap();
        let report = analyze_mesh_uv_texel_density(&projected, 512);
        for (fi, face) in projected.faces.iter().enumerate() {
            let p0 = projected.vertices[face.vertices[0]];
            let p1 = projected.vertices[face.vertices[1]];
            let p2 = projected.vertices[face.vertices[2]];
            let n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
            if n.dot(axis) > 0.9 {
                assert!(
                    !report.faces[fi].flipped,
                    "{label} front face {fi} must not have flipped UV winding"
                );
            }
        }
    }
}

#[test]
fn smooth_subdivide_preserves_and_interpolates_face_uvs() {
    use crate::math::analyze_mesh_uv_texel_density;
    use crate::mesh::texture::UvProjection;

    let mat = PaletteIndex::new(4).unwrap();
    let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let unwrapped = project_uvs(&cube, UvProjection::Box).unwrap();
    let before = analyze_mesh_uv_texel_density(&unwrapped, 512);
    assert_eq!(before.out_of_bounds_face_count, 0);
    assert_eq!(before.flipped_face_count, 0);

    let r1 = smooth_subdivide_mesh(&unwrapped).unwrap();
    let r2 = smooth_subdivide_mesh(&r1).unwrap();
    assert_eq!(r2.faces.len(), 96);
    assert!(r2.faces.iter().all(|f| f.uvs.len() == f.vertices.len()));

    let after = analyze_mesh_uv_texel_density(&r2, 512);
    assert_eq!(after.out_of_bounds_face_count, 0);
    assert_eq!(after.flipped_face_count, 0);
    assert!(
        after.mean_texels_per_meter > 0.0,
        "subdivided mesh must retain positive texel density"
    );
}

#[test]
fn issue_19_bevel_extrude_and_inset_preserve_and_generate_valid_uvs() {
    use crate::math::analyze_mesh_uv_texel_density;
    use crate::mesh::ops::{
        auto_unwrap_mesh, bevel_mesh, extrude_face, extrude_faces_with_mirror_x, inset_face,
        inset_faces_with_mirror_x, AutoUnwrapParams,
    };
    use crate::mesh::PolyMesh;

    let mat = PaletteIndex::new(4).unwrap();
    let mut unwrapped = create_primitive(PrimitiveKind::Cube, 1.0, mat);
    let _ = auto_unwrap_mesh(&mut unwrapped, &AutoUnwrapParams::default()).unwrap();
    let orig_face0_uvs = unwrapped.faces[0].uvs.clone();
    assert_eq!(orig_face0_uvs.len(), unwrapped.faces[0].vertices.len());

    let assert_clean_uvs = |label: &str, m: &PolyMesh| {
        assert!(
            m.faces
                .iter()
                .all(|f| f.uvs.len() == f.vertices.len() && f.uvs.len() >= 3),
            "{label}: every face must carry per-corner UVs"
        );
        let rep = analyze_mesh_uv_texel_density(m, 512);
        assert_eq!(rep.missing_uv_face_count, 0, "{label}: missing UVs");
        assert_eq!(rep.out_of_bounds_face_count, 0, "{label}: OOB UVs");
        assert_eq!(rep.flipped_face_count, 0, "{label}: flipped UVs");
        assert!(
            rep.min_texels_per_meter > 0.0,
            "{label}: expected positive min_texels_per_meter, got {}",
            rep.min_texels_per_meter
        );
    };

    // 1. mesh_bevel
    let beveled = bevel_mesh(&unwrapped, 0.2).unwrap();
    assert!(beveled.faces.len() > unwrapped.faces.len());
    assert_clean_uvs("bevel_mesh", &beveled);

    // 2. mesh_extrude_face (single & mirror_x)
    let extruded = extrude_face(&unwrapped, FaceId(0), 0.4).unwrap();
    assert_eq!(
        extruded.faces[0].uvs, orig_face0_uvs,
        "extruded cap face must preserve original face UVs"
    );
    assert_clean_uvs("extrude_face", &extruded);

    let (extruded_sym, _) =
        extrude_faces_with_mirror_x(&unwrapped, &[FaceId(0)], 0.4, true).unwrap();
    assert_clean_uvs("extrude_faces_with_mirror_x", &extruded_sym);

    // 3. mesh_inset_face (single & mirror_x, per #19 follow-up comment)
    let inset = inset_face(&unwrapped, FaceId(0), 0.3).unwrap();
    assert_clean_uvs("inset_face", &inset);

    let (inset_sym, _) = inset_faces_with_mirror_x(&unwrapped, &[FaceId(0)], 0.3, true).unwrap();
    assert_clean_uvs("inset_faces_with_mirror_x", &inset_sym);
}

#[test]
fn issue_19_decimate_sphere_manifold_and_create_raw_rejects_degenerate_faces() {
    use crate::mesh::npr::validate_mesh_topology;
    use crate::mesh::ops::{
        create_primitive_with_options, create_raw_mesh, decimate_mesh, decimate_mesh_for_lod,
        PrimitiveOptions,
    };
    use crate::mesh::Face;
    use crate::scene::GroupTypeFile;

    let mat = PaletteIndex::new(4).unwrap();
    let sphere = create_primitive_with_options(
        PrimitiveKind::Sphere,
        1.0,
        mat,
        GroupTypeFile::MidPoly,
        PrimitiveOptions {
            segments: Some(24),
            rings: Some(16),
            ..Default::default()
        },
    );
    let before_topo = validate_mesh_topology(&sphere);
    assert_eq!(before_topo.non_manifold_edges, 0);

    let dec = decimate_mesh(&sphere, 0.3).unwrap();
    let dec_topo = validate_mesh_topology(&dec);
    assert_eq!(
        dec_topo.non_manifold_edges, 0,
        "decimate_mesh on clean sphere(24x16) at ratio 0.3 must produce 0 non-manifold edges (got {dec_topo:?})"
    );
    assert!(dec.triangle_count() < sphere.triangle_count());
    assert!(dec.triangle_count() >= 4);

    let lod = decimate_mesh_for_lod(&sphere, 0.3).unwrap();
    let lod_topo = validate_mesh_topology(&lod);
    assert_eq!(
        lod_topo.non_manifold_edges, 0,
        "decimate_mesh_for_lod on clean sphere(24x16) must produce 0 non-manifold edges"
    );

    // create_raw_mesh rejects faces with duplicate vertex indices or < 3 vertices.
    let verts = vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
    assert!(create_raw_mesh(verts.clone(), vec![Face::new(vec![0, 0, 1], mat)], false).is_err());
    assert!(create_raw_mesh(verts.clone(), vec![Face::new(vec![0, 1, 2, 1], mat)], false).is_err());
    assert!(create_raw_mesh(verts.clone(), vec![Face::new(vec![0, 1], mat)], false).is_err());
    assert!(create_raw_mesh(verts, vec![Face::new(vec![0, 1, 2], mat)], false).is_ok());
}

#[test]
fn issue_19_preflight_scopes_child_group_duplicate_names_per_parent() {
    use crate::command::Command;
    use crate::mesh::preflight_check_scene;
    use crate::scene::{GroupPath, GroupTypeFile, SceneState, Transform};

    let mut scene = SceneState::new();
    scene.studio_workspace = true;
    for (idx, main_name) in [
        "converted_voxel",
        "converted_lowpoly",
        "converted_lowpoly_2",
    ]
    .iter()
    .enumerate()
    {
        let main_gp = GroupPath::new(format!("group-scenes/{main_name}")).unwrap();
        let child_gp = main_gp.join("items").unwrap();
        Command::CreateStudioGroup {
            group_path: main_gp,
            name: (*main_name).to_string(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateStudioGroup {
            group_path: child_gp.clone(),
            name: "items".to_string(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateInStudioChildGroup {
            child_group_path: child_gp,
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                name: format!("Mesh_{idx}"),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            }),
        }
        .apply(&mut scene)
        .unwrap();
    }

    let report = preflight_check_scene(&scene, 100_000);
    assert!(
        !report
            .issues
            .iter()
            .any(|i| i.code == "DUPLICATE_NODE_NAME"),
        "distinct MainGroup/items ChildGroups must not trigger DUPLICATE_NODE_NAME: {:?}",
        report.issues
    );

    // Adding a duplicate sibling group under the SAME parent MainGroup MUST still warn.
    let parent_main = scene
        .render_refs
        .get(&GroupPath::new("group-scenes/converted_voxel").unwrap())
        .unwrap()
        .root_node_id
        .unwrap();
    let dup_gid = scene.allocate_node_id();
    scene.nodes.insert(
        dup_gid,
        crate::scene::SceneNode {
            id: dup_gid,
            name: "items".into(),
            kind: crate::scene::NodeKind::Group,
            visible: true,
            parent: Some(parent_main),
            transform: Transform::default(),
        },
    );
    let report_dup = preflight_check_scene(&scene, 100_000);
    assert!(
        report_dup
            .issues
            .iter()
            .any(|i| i.code == "DUPLICATE_NODE_NAME"),
        "duplicate sibling groups under the same parent must still warn DUPLICATE_NODE_NAME"
    );
}
