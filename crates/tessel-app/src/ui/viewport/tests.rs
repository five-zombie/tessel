use super::edit_mode::active_edit_marquee_mode;
use super::edit_mode::{
    apply_edit_mode_marquee_selection, compute_mesh_edge_loop, compute_mesh_face_loop,
    point_in_polygon_2d, EditMarqueeMode, EditMarqueeRegion,
};
use super::gizmo_drag::compute_scale_gizmo_transform;
use super::hud_camera::{apply_camera_helper_mode, CameraHelperMode};
use super::poly_tools::step_loop_cut_scroll_accum;
use super::poly_tools::{
    compute_bevel_drag_amount, compute_extrude_drag_distance, compute_inset_drag_factor,
    compute_inset_handle_drag_factor, compute_loop_cut_slide_factor, proportional_ring_geometry,
    PolyToolDragState, POLY_TOOL_DRAG_ID,
};
use super::scene_gadgets::cancel_hidden_scene_gadget_drag;
use super::scene_gadgets::{
    apply_camera_gizmo_distance_drag, apply_camera_gizmo_drag_delta, apply_sun_drag_delta,
};
use super::voxel_input::{expand_voxel_box_with_symmetry, voxel_box_stamp_bounds};
use super::*;
use tessel_core::{PaletteIndex, PrimitiveKind};
use tessel_core::{SubElementMode, VoxelEdit};

#[test]
fn selection_brackets_compute_and_project_mesh_bounds() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "HeroCube".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    let (wmin, wmax) = selected_node_world_bounds(&scene, node_id).unwrap();
    assert!(wmax.y > wmin.y);

    let cam = OrbitCamera::new();
    let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let screen = project_bounds_to_screen_rect(wmin, wmax, &cam, vp).unwrap();
    assert!(screen.width() > 10.0 && screen.height() > 10.0);
    assert!(vp.contains_rect(screen));
}

#[test]
fn light_world_position_matches_spherical_light_direction() {
    let target = glam::Vec3::new(0.0, 1.0, 0.0);
    let pos = light_world_position(target, 0.0, std::f32::consts::FRAC_PI_2, 4.0);
    assert!((pos - glam::Vec3::new(0.0, 5.0, 0.0)).length() < 1e-4);

    let side = light_world_position(glam::Vec3::ZERO, std::f32::consts::FRAC_PI_2, 0.0, 3.0);
    assert!((side - glam::Vec3::new(3.0, 0.0, 0.0)).length() < 1e-4);
}

#[test]
fn apply_sun_drag_delta_updates_azimuth_and_clamps_elevation() {
    let cam = OrbitCamera::new();
    let (az, el) = apply_sun_drag_delta(0.5, 0.8, egui::vec2(10.0, -500.0), &cam, None);
    assert!((0.0..std::f32::consts::TAU).contains(&az));
    assert!((el - MAX_SUN_ELEVATION).abs() < 1e-5);

    let (_, el_low) = apply_sun_drag_delta(0.5, 0.4, egui::vec2(0.0, 500.0), &cam, None);
    assert!((el_low - MIN_SUN_ELEVATION).abs() < 1e-5);
}

#[test]
fn sun_and_camera_gizmo_drag_follow_screen_view_across_camera_angles() {
    let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let mut cam_front = OrbitCamera::new();
    cam_front.yaw = 0.0;
    cam_front.pitch = 0.25;
    let mut cam_back = OrbitCamera::new();
    cam_back.yaw = std::f32::consts::PI;
    cam_back.pitch = 0.25;
    let mut cam_side = OrbitCamera::new();
    cam_side.yaw = std::f32::consts::FRAC_PI_2;
    cam_side.pitch = 0.25;

    for view_cam in [cam_front, cam_back, cam_side] {
        // Sun drag right (+x) moves projected sun right (+x) on screen; drag down (+y) moves down (+y).
        let az0 = 0.6;
        let el0 = 0.7;
        let r = sun_gizmo_radius(&view_cam, None);
        let s0 = project_world_point(
            light_world_position(view_cam.target, az0, el0, r),
            &view_cam,
            vp,
        )
        .unwrap();
        let (az_r, el_r) = apply_sun_drag_delta(az0, el0, egui::vec2(12.0, 0.0), &view_cam, None);
        let sr = project_world_point(
            light_world_position(view_cam.target, az_r, el_r, r),
            &view_cam,
            vp,
        )
        .unwrap();
        assert!(
            sr.x > s0.x,
            "sun drag right should move screen x right for yaw={}",
            view_cam.yaw
        );

        let (az_d, el_d) = apply_sun_drag_delta(az0, el0, egui::vec2(0.0, 12.0), &view_cam, None);
        let sd = project_world_point(
            light_world_position(view_cam.target, az_d, el_d, r),
            &view_cam,
            vp,
        )
        .unwrap();
        assert!(
            sd.y > s0.y,
            "sun drag down should move screen y down for yaw={}",
            view_cam.yaw
        );

        // Showcase camera drag right/down (both orbit and shift-pan) follows screen cursor.
        let mut sc_orbit = OrbitCamera::new();
        sc_orbit.yaw = -0.5;
        sc_orbit.pitch = 0.4;
        let c0 = project_world_point(sc_orbit.position(), &view_cam, vp).unwrap();
        let mut sc_right = sc_orbit;
        apply_camera_gizmo_drag_delta(&mut sc_right, &view_cam, egui::vec2(14.0, 0.0), false);
        let cr = project_world_point(sc_right.position(), &view_cam, vp).unwrap();
        assert!(
            cr.x > c0.x,
            "camera orbit drag right should move screen x right for yaw={}",
            view_cam.yaw
        );

        let mut sc_down = sc_orbit;
        apply_camera_gizmo_drag_delta(&mut sc_down, &view_cam, egui::vec2(0.0, 14.0), false);
        let cd = project_world_point(sc_down.position(), &view_cam, vp).unwrap();
        assert!(
            cd.y > c0.y,
            "camera orbit drag down should move screen y down for yaw={}",
            view_cam.yaw
        );

        let mut sc_pan = sc_orbit;
        apply_camera_gizmo_drag_delta(&mut sc_pan, &view_cam, egui::vec2(20.0, 10.0), true);
        let cp = project_world_point(sc_pan.position(), &view_cam, vp).unwrap();
        assert!(cp.x > c0.x && cp.y > c0.y);
    }
}

#[test]
fn sun_gizmo_radius_scales_outside_large_scene_bounds() {
    let mut cam = OrbitCamera::new();
    cam.distance = 60.0;
    let small_r = sun_gizmo_radius(&cam, None);
    assert!(small_r > 5.5, "expected no 5.5 cap, got {small_r}");

    let large_bounds = Some((
        glam::Vec3::new(-20.0, 0.0, -20.0),
        glam::Vec3::new(20.0, 30.0, 20.0),
    ));
    let large_r = sun_gizmo_radius(&cam, large_bounds);
    let max_corner = glam::Vec3::new(20.0, 30.0, 20.0);
    let min_expected = (max_corner - cam.target).length() + 1.0;
    assert!(
        large_r > min_expected,
        "sun radius {large_r} must clear large scene bounds ({min_expected})"
    );
}

#[test]
fn camera_gizmo_distance_drag_moves_showcase_camera_closer_and_further() {
    let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let mut view_cam = OrbitCamera::new();
    view_cam.yaw = 0.0;
    view_cam.pitch = 0.2;
    view_cam.distance = 30.0;

    let mut sc = OrbitCamera::new();
    sc.yaw = std::f32::consts::FRAC_PI_2;
    sc.pitch = 0.0;
    sc.distance = 4.2;

    let cam_2d = project_world_point(sc.position(), &view_cam, vp).unwrap();
    let tgt_2d = project_world_point(sc.target, &view_cam, vp).unwrap();
    let away_dir = (cam_2d - tgt_2d).normalized();

    let d0 = sc.distance;
    apply_camera_gizmo_distance_drag(&mut sc, &view_cam, away_dir * 30.0, vp);
    assert!(
        sc.distance > d0,
        "dragging away from target should increase showcase_camera.distance"
    );
    let d_far = sc.distance;
    apply_camera_gizmo_distance_drag(&mut sc, &view_cam, -away_dir * 30.0, vp);
    assert!(
        sc.distance < d_far,
        "dragging toward target should decrease showcase_camera.distance"
    );
}

#[test]
fn camera_gizmo_plain_drag_pulls_camera_away_from_object() {
    let mut view_cam = OrbitCamera::new();
    view_cam.yaw = 0.0;
    view_cam.pitch = 0.0;
    view_cam.distance = 30.0;

    let mut sc = OrbitCamera::new();
    sc.target = glam::Vec3::ZERO;
    sc.yaw = std::f32::consts::FRAC_PI_2;
    sc.pitch = 0.0;
    sc.distance = 4.2;

    // Dragging right in screen space moves the camera outward along +X, increasing distance.
    apply_camera_gizmo_drag_delta(&mut sc, &view_cam, egui::vec2(200.0, 0.0), false);
    assert!(
        sc.distance > 10.0,
        "plain drag outward should move showcase_camera away from object, got {}",
        sc.distance
    );
    assert!(
        (sc.target - glam::Vec3::ZERO).length() < 1e-5,
        "plain drag should keep showcase_camera.target anchored on object"
    );
}

#[test]
fn scene_gadget_interaction_coexists_with_free_view_and_keeps_sun_in_preview() {
    let both = ViewportGadgetVisibility {
        camera: true,
        sun: true,
    };
    let sun_only = ViewportGadgetVisibility {
        camera: false,
        sun: true,
    };
    let cam_only = ViewportGadgetVisibility {
        camera: true,
        sun: false,
    };
    let none = ViewportGadgetVisibility {
        camera: false,
        sun: false,
    };

    // Outside render_preview: both camera and sun are preserved.
    assert_eq!(effective_gadget_visibility(both, false), both);
    assert!(is_scene_gadget_interaction_enabled(false, false, both));
    assert!(is_scene_gadget_interaction_enabled(true, false, both));

    // Inside render_preview (UX2): camera hides, sun stays independently toggleable.
    assert_eq!(effective_gadget_visibility(both, true), sun_only);
    assert!(is_scene_gadget_interaction_enabled(false, true, both));
    assert!(is_scene_gadget_interaction_enabled(true, true, sun_only));
    assert!(!is_scene_gadget_interaction_enabled(false, true, cam_only));
    assert!(!is_scene_gadget_interaction_enabled(true, true, none));
}

#[test]
fn focus_camera_frames_off_center_selected_object() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "FarProp".into(),
                kind: PrimitiveKind::Cube,
                size: 4.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    let tx = Transform {
        translation: glam::Vec3::new(35.0, 4.0, -25.0),
        ..Default::default()
    };
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id,
                transform: tx,
            },
        )
        .unwrap();

    let mut cam = OrbitCamera::new();
    focus_camera_on_selection_or_scene(&scene, &mut cam);
    assert!(
        (cam.target - glam::Vec3::new(35.0, 6.0, -25.0)).length() < 1.0,
        "camera target should move to off-center object center, got {:?}",
        cam.target
    );
    assert!(cam.distance > 4.0);
}

#[test]
fn project_world_point_projects_in_front_and_rejects_behind() {
    let cam = OrbitCamera::new();
    let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let center = project_world_point(cam.target, &cam, vp).unwrap();
    assert!((center.x - 400.0).abs() < 2.0);
    assert!((center.y - 300.0).abs() < 2.0);

    let behind = cam.position() + (cam.position() - cam.target).normalize() * 2.0;
    assert!(project_world_point(behind, &cam, vp).is_none());
}

#[test]
fn project_world_point_and_bounds_match_orthographic_camera() {
    let mut cam = OrbitCamera::new();
    cam.orthographic = true;
    cam.distance = 8.0;
    let vp = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

    let center = project_world_point(cam.target, &cam, vp).unwrap();
    assert!((center.x - 400.0).abs() < 2.0);
    assert!((center.y - 300.0).abs() < 2.0);

    // In orthographic projection, a point offset perpendicular to view does not scale with depth.
    let p_near = cam.target + glam::Vec3::new(0.0, 1.0, 0.0);
    let s_ortho = project_world_point(p_near, &cam, vp).unwrap();
    let rect = project_bounds_to_screen_rect(
        cam.target - glam::Vec3::splat(0.5),
        cam.target + glam::Vec3::splat(0.5),
        &cam,
        vp,
    )
    .unwrap();
    assert!(rect.contains(center));
    assert!(s_ortho.y < center.y);
}

#[test]
fn cancel_gizmo_and_sun_drag_restores_initial_values() {
    let mut scene = SceneState::new();
    Command::CreateVoxelVolume { name: "Box".into() }
        .apply(&mut scene)
        .unwrap();
    let node_id = scene.active_voxel_node().unwrap();
    let start_tx = scene.nodes.get(&node_id).unwrap().transform;
    let start_rev = scene.revision;

    // Simulate mid-drag node mutation followed by cancel.
    scene.nodes.get_mut(&node_id).unwrap().transform.translation = glam::Vec3::new(3.0, 2.0, -1.0);
    let mut gizmo_drag = Some(GizmoDragState::Move {
        node_id,
        axis: GizmoAxis::X,
        start_transform: start_tx,
        start_world_pos: glam::Vec3::ZERO,
        parent_world_inv: glam::Mat4::IDENTITY,
        start_axis_t: 0.0,
        start_plane_hit: glam::Vec3::ZERO,
    });
    cancel_gizmo_drag(&mut scene, &mut gizmo_drag);
    assert!(gizmo_drag.is_none());
    assert_eq!(scene.nodes.get(&node_id).unwrap().transform, start_tx);
    assert_eq!(scene.revision, start_rev);
    assert!(scene.dirty_viewport);

    // Simulate mid-drag Sun mutation followed by cancel.
    let orig_az = scene.light_azimuth;
    let orig_el = scene.light_elevation;
    scene.light_azimuth = 2.5;
    scene.light_elevation = 0.3;
    scene.dirty_viewport = false;
    let mut showcase_cam = OrbitCamera::new();
    let mut gadget_drag = Some(SceneGadgetDrag::Sun {
        start_azimuth: orig_az,
        start_elevation: orig_el,
    });
    cancel_scene_gadget_drag(&mut scene, &mut showcase_cam, &mut gadget_drag);
    assert!(gadget_drag.is_none());
    assert!((scene.light_azimuth - orig_az).abs() < 1e-6);
    assert!((scene.light_elevation - orig_el).abs() < 1e-6);
    assert_eq!(scene.revision, start_rev);
    assert!(scene.dirty_viewport);
}

#[test]
fn hiding_gadget_cancels_only_hidden_drag() {
    let mut scene = SceneState::new();
    let orig_az = scene.light_azimuth;
    let orig_el = scene.light_elevation;
    let orig_cam = OrbitCamera::new();
    let mut showcase_cam = orig_cam;

    scene.light_azimuth = 2.0;
    let mut drag = Some(SceneGadgetDrag::Sun {
        start_azimuth: orig_az,
        start_elevation: orig_el,
    });
    cancel_hidden_scene_gadget_drag(
        &mut scene,
        &mut showcase_cam,
        &mut drag,
        ViewportGadgetVisibility {
            camera: false,
            sun: true,
        },
    );
    assert!(drag.is_some());

    cancel_hidden_scene_gadget_drag(
        &mut scene,
        &mut showcase_cam,
        &mut drag,
        ViewportGadgetVisibility {
            camera: true,
            sun: false,
        },
    );
    assert!(drag.is_none());
    assert!((scene.light_azimuth - orig_az).abs() < 1e-6);

    showcase_cam.distance = 45.0;
    let mut cam_drag = Some(SceneGadgetDrag::Camera {
        start_camera: orig_cam,
    });
    cancel_hidden_scene_gadget_drag(
        &mut scene,
        &mut showcase_cam,
        &mut cam_drag,
        ViewportGadgetVisibility {
            camera: false,
            sun: true,
        },
    );
    assert!(cam_drag.is_none());
    assert!((showcase_cam.distance - orig_cam.distance).abs() < 1e-6);
}

#[test]
fn raycast_placement_hits_ground_and_mesh_surface() {
    let mut scene = SceneState::new();
    // Downward ray hits y = 0 ground plane at (2, 0, -1).
    let pt = raycast_placement_point(
        &scene,
        glam::Vec3::new(2.0, 5.0, -1.0),
        glam::Vec3::new(0.0, -1.0, 0.0),
    )
    .unwrap();
    assert!((pt - glam::Vec3::new(2.0, 0.0, -1.0)).length() < 1e-4);

    // Upward ray misses ground plane.
    assert!(raycast_placement_point(
        &scene,
        glam::Vec3::new(0.0, 2.0, 0.0),
        glam::Vec3::new(0.0, 1.0, 0.0),
    )
    .is_none());

    // Adding a cube at origin causes downward ray at (0, 5, 0) to land on top of cube (y > 0.5).
    Command::CreatePrimitiveMesh {
        name: "Cube".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.0,
        material: scene.active_color,
    }
    .apply(&mut scene)
    .unwrap();
    let top_hit = raycast_placement_point(
        &scene,
        glam::Vec3::new(0.0, 5.0, 0.0),
        glam::Vec3::new(0.0, -1.0, 0.0),
    )
    .unwrap();
    assert!(top_hit.y > 0.5, "expected hit on cube top, got {top_hit:?}");
}

#[test]
fn pick_scene_node_selects_voxel_and_mesh_objects() {
    let mut scene = SceneState::new();
    Command::CreateVoxelVolume { name: "Vox".into() }
        .apply(&mut scene)
        .unwrap();
    let vox_id = scene.active_voxel_node().unwrap();
    Command::SetVoxels {
        node_id: vox_id,
        edits: vec![VoxelEdit {
            coord: VoxelCoord::new(0, 0, 0),
            color: Some(scene.active_color),
        }],
    }
    .apply(&mut scene)
    .unwrap();

    let (picked, face) = pick_scene_node(
        &scene,
        glam::Vec3::new(0.05, 2.0, 0.05),
        glam::Vec3::new(0.0, -1.0, 0.0),
        true,
    )
    .unwrap();
    assert_eq!(picked, vox_id);
    assert!(face.is_none());
}

#[test]
fn scale_gizmo_transform_handles_axis_uniform_clamp_and_nan() {
    let start = Transform::default();

    // Per-axis X scale by +0.5 -> scale.x = 1.5, Y/Z unchanged.
    let tx_x = compute_scale_gizmo_transform(start, GizmoAxis::X, 0.5, false);
    assert!((tx_x.scale.x - 1.5).abs() < 1e-4);
    assert!((tx_x.scale.y - 1.0).abs() < 1e-4);
    assert!((tx_x.scale.z - 1.0).abs() < 1e-4);

    // Uniform Shift scale by +1.0 -> all axes doubled.
    let tx_u = compute_scale_gizmo_transform(start, GizmoAxis::Y, 1.0, true);
    assert!((tx_u.scale - glam::Vec3::splat(2.0)).length() < 1e-4);

    // Extreme negative drag clamps safely above zero (never flips negative).
    let tx_min = compute_scale_gizmo_transform(start, GizmoAxis::Z, -50.0, false);
    assert!(tx_min.scale.z >= 0.005);

    // Mirrored (negative) scale preserves its sign.
    let mut mirrored = start;
    mirrored.scale = glam::Vec3::new(-2.0, 1.0, 1.0);
    let tx_mir = compute_scale_gizmo_transform(mirrored, GizmoAxis::X, 0.5, false);
    assert!(
        (tx_mir.scale.x + 3.0).abs() < 1e-4,
        "got {:?}",
        tx_mir.scale
    );

    // Uniform clamping preserves exact aspect ratio on non-uniform scales.
    let mut non_uniform = start;
    non_uniform.scale = glam::Vec3::new(10.0, 20.0, 50.0);
    let tx_clamped = compute_scale_gizmo_transform(non_uniform, GizmoAxis::X, 5.0, true);
    assert!((tx_clamped.scale.z - 100.0).abs() < 1e-3);
    assert!((tx_clamped.scale.x / tx_clamped.scale.z - 0.2).abs() < 1e-4);
    assert!((tx_clamped.scale.y / tx_clamped.scale.z - 0.4).abs() < 1e-4);

    // Non-finite delta returns start transform untouched.
    let tx_nan = compute_scale_gizmo_transform(start, GizmoAxis::X, f32::NAN, false);
    assert_eq!(tx_nan, start);
}

#[test]
fn g1_selected_node_world_bounds_skips_skinning_for_unrigged_node() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "StaticProp".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.0,
        material: scene.active_color,
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.selected_node.unwrap();
    let rest_bounds = selected_node_world_bounds(&scene, node_id).unwrap();

    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    let root_id = scene.character_rig.as_ref().unwrap().bones[0].id;
    Command::SetBoneTranslation {
        bone_id: root_id,
        translation: glam::Vec3::new(0.0, 10.0, 0.0),
    }
    .apply(&mut scene)
    .unwrap();

    let skinned_bounds = selected_node_world_bounds(&scene, node_id).unwrap();
    assert!(
        skinned_bounds.0.y > rest_bounds.0.y + 5.0,
        "skinned node bounds should follow root bone translation"
    );

    Command::SetNodeRigSkinned {
        node_id,
        skinned: false,
    }
    .apply(&mut scene)
    .unwrap();
    let unrigged_bounds = selected_node_world_bounds(&scene, node_id).unwrap();
    assert!(
        (unrigged_bounds.0 - rest_bounds.0).length() < 1e-4
            && (unrigged_bounds.1 - rest_bounds.1).length() < 1e-4,
        "unrigged node bounds must stay at rest transform"
    );

    // VoxelVolume bounds must also follow skinning when rigged and stay at rest when unrigged.
    Command::CreateVoxelVolume {
        name: "VoxHero".into(),
    }
    .apply(&mut scene)
    .unwrap();
    let vox_id = scene.active_voxel_node().unwrap();
    Command::SetVoxels {
        node_id: vox_id,
        edits: vec![VoxelEdit {
            coord: VoxelCoord::new(0, 8, 0),
            color: Some(scene.active_color),
        }],
    }
    .apply(&mut scene)
    .unwrap();
    // RV-01: Unbound VoxelVolume defaults to static/rigid segment workflow (not auto-skinned).
    let vox_default = selected_node_world_bounds(&scene, vox_id).unwrap();
    assert!(
        vox_default.0.y < 1.5,
        "unbound voxel bounds must stay at rest transform by default (RV-01)"
    );
    // Rigid binding activates bone transform cleanly.
    Command::BindNodeToBone {
        node_id: vox_id,
        bone_id: Some(root_id),
    }
    .apply(&mut scene)
    .unwrap();
    let vox_rigid = selected_node_world_bounds(&scene, vox_id).unwrap();
    assert!(
        vox_rigid.0.y > 5.0,
        "rigidly-bound voxel bounds should follow root bone translation"
    );
    Command::BindNodeToBone {
        node_id: vox_id,
        bone_id: None,
    }
    .apply(&mut scene)
    .unwrap();
    // Explicit opt-in smooth skinning follows root bone translation; opting out restores rest.
    Command::SetNodeRigSkinned {
        node_id: vox_id,
        skinned: true,
    }
    .apply(&mut scene)
    .unwrap();
    let vox_skinned = selected_node_world_bounds(&scene, vox_id).unwrap();
    assert!(
        vox_skinned.0.y > 5.0,
        "opt-in smooth-skinned voxel bounds should follow root bone translation"
    );
    Command::SetNodeRigSkinned {
        node_id: vox_id,
        skinned: false,
    }
    .apply(&mut scene)
    .unwrap();
    let vox_unrigged = selected_node_world_bounds(&scene, vox_id).unwrap();
    assert!(
        vox_unrigged.0.y < 1.5,
        "unrigged voxel bounds must stay at rest transform"
    );
}

#[test]
fn hidden_parent_group_blocks_picking_and_focus_frames_group_children() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "Props".into(),
                transform: Transform::default(),
                parent: None,
            },
        )
        .unwrap();
    let group_id = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "CubeChild".into(),
                kind: PrimitiveKind::Cube,
                size: 2.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let child_id = scene.selected_node.unwrap();
    let tx = Transform {
        translation: glam::Vec3::new(12.0, 1.0, 0.0),
        ..Default::default()
    };
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id: child_id,
                transform: tx,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: child_id,
                parent: Some(group_id),
            },
        )
        .unwrap();

    // Focusing while Group is selected frames the Group's child bounds.
    history
        .execute(&mut scene, Command::SelectNode(Some(group_id)))
        .unwrap();
    let mut cam = OrbitCamera::new();
    focus_camera_on_selection_or_scene(&scene, &mut cam);
    assert!((cam.target.x - 12.0).abs() < 0.1);

    // Hiding the parent Group hides the child from pick_scene_node & bounds.
    history
        .execute(
            &mut scene,
            Command::SetNodeVisibility {
                node_id: group_id,
                visible: false,
            },
        )
        .unwrap();
    assert!(selected_node_world_bounds(&scene, child_id).is_none());
    assert!(pick_scene_node(
        &scene,
        glam::Vec3::new(12.0, 10.0, 0.0),
        glam::Vec3::new(0.0, -1.0, 0.0),
        true,
    )
    .is_none());
}

#[test]
fn world_ray_to_local_rejects_singular_matrix_and_anisotropic_uniform_scale_moves() {
    let singular = glam::Mat4::from_scale(glam::Vec3::new(0.0, 1.0, 1.0));
    assert!(world_ray_to_local(singular, glam::Vec3::ZERO, glam::Vec3::Z).is_none());

    let tx = Transform {
        scale: glam::Vec3::new(0.001, 25.0, 1.0),
        ..Default::default()
    };
    let scaled = compute_scale_gizmo_transform(tx, GizmoAxis::X, 0.5, true);
    assert!(scaled.scale.y > tx.scale.y);
}

#[test]
fn camera_helper_dock_switches_pan_axis_and_orbit_modes_and_paints_cleanly() {
    let mut scene = SceneState::new();
    scene.lowpoly_paint_mode = true;
    scene.sculpt_mode = true;
    scene.weight_paint_mode = true;
    let mut tool = ViewportInteractionTool::Edit;
    let mut free_view = false;
    let mut pan_view = false;
    let mut pan_axis_lock = PanAxisLock::Free;
    let mut walk_view = true;

    apply_camera_helper_mode(
        &mut scene,
        &mut tool,
        &mut free_view,
        &mut pan_view,
        &mut pan_axis_lock,
        &mut walk_view,
        CameraHelperMode::HorizontalPan,
    );
    assert!(free_view && pan_view && !walk_view);
    assert_eq!(pan_axis_lock, PanAxisLock::Horizontal);
    assert_eq!(tool, ViewportInteractionTool::Select);
    assert!(!scene.lowpoly_paint_mode && !scene.sculpt_mode && !scene.weight_paint_mode);

    apply_camera_helper_mode(
        &mut scene,
        &mut tool,
        &mut free_view,
        &mut pan_view,
        &mut pan_axis_lock,
        &mut walk_view,
        CameraHelperMode::VerticalPan,
    );
    assert!(free_view && pan_view && !walk_view);
    assert_eq!(pan_axis_lock, PanAxisLock::Vertical);

    apply_camera_helper_mode(
        &mut scene,
        &mut tool,
        &mut free_view,
        &mut pan_view,
        &mut pan_axis_lock,
        &mut walk_view,
        CameraHelperMode::FreePan,
    );
    assert!(free_view && pan_view && !walk_view);
    assert_eq!(pan_axis_lock, PanAxisLock::Free);

    apply_camera_helper_mode(
        &mut scene,
        &mut tool,
        &mut free_view,
        &mut pan_view,
        &mut pan_axis_lock,
        &mut walk_view,
        CameraHelperMode::Orbit,
    );
    assert!(free_view && !pan_view && !walk_view);

    // Headless egui smoke test: dock paints without panic both with and without rotate HUD.
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(800.0, 600.0),
        )),
        ..Default::default()
    };
    let mut history = HistoryStack::new();
    let cam = OrbitCamera::new();
    for rotate_hud_visible in [false, true] {
        for at_pan_bounds in [false, true] {
            let mut sel_cam = at_pan_bounds.then_some(ShowcaseCameraHandle::Position);
            let _ = ctx.run(raw.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect = ui.max_rect();
                    show_camera_helper_dock(
                        ui,
                        rect,
                        &mut scene,
                        &mut history,
                        &cam,
                        &mut tool,
                        &mut free_view,
                        &mut pan_view,
                        &mut pan_axis_lock,
                        &mut walk_view,
                        false,
                        rotate_hud_visible,
                        at_pan_bounds,
                        &mut sel_cam,
                    );
                });
            });
        }
    }
}

#[test]
fn ux1_camera_gizmo_coexistence_wer_shortcuts_pan_locks_and_planar_move() {
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::LowPoly;
    // Gizmo stays enabled alongside free_view so camera navigation and gizmos coexist.
    assert!(is_transform_gizmo_enabled(
        &scene,
        ViewportInteractionTool::Select,
        true,
        false,
        true
    ));
    assert!(!is_transform_gizmo_enabled(
        &scene,
        ViewportInteractionTool::Select,
        false,
        true,
        true
    ));

    // Planar Move delta along XZ constrains Y strictly to 0.
    let origin = glam::Vec3::new(1.0, 2.0, 3.0);
    let start_hit = origin + glam::Vec3::new(0.3, 0.0, 0.3);
    let delta_xz = compute_move_gizmo_world_delta(
        GizmoAxis::XZ,
        origin + glam::Vec3::new(2.3, 5.0, -1.7),
        glam::Vec3::NEG_Y,
        origin,
        0.0,
        start_hit,
    )
    .unwrap();
    assert!((delta_xz.x - 2.0).abs() < 1e-4);
    assert!(delta_xz.y.abs() < 1e-5);
    assert!((delta_xz.z + 2.0).abs() < 1e-4);

    // Showcase camera Position handle translates both position & target together;
    // Target handle moves pivot while keeping eye position fixed.
    let start_cam = OrbitCamera::default_showcase();
    let start_eye = start_cam.position();
    let mut cam_pos_move = start_cam;
    apply_showcase_camera_world_delta(
        &mut cam_pos_move,
        start_cam,
        ShowcaseCameraHandle::Position,
        glam::Vec3::new(3.0, 1.0, -2.0),
    );
    assert!(
        (cam_pos_move.target - (start_cam.target + glam::Vec3::new(3.0, 1.0, -2.0))).length()
            < 1e-4
    );
    assert!(
        (cam_pos_move.position() - (start_eye + glam::Vec3::new(3.0, 1.0, -2.0))).length() < 1e-4
    );

    let mut cam_tgt_move = start_cam;
    apply_showcase_camera_world_delta(
        &mut cam_tgt_move,
        start_cam,
        ShowcaseCameraHandle::Target,
        glam::Vec3::new(1.5, 0.5, 0.0),
    );
    assert!(
        (cam_tgt_move.target - (start_cam.target + glam::Vec3::new(1.5, 0.5, 0.0))).length() < 1e-4
    );
    assert!(
        (cam_tgt_move.position() - start_eye).length() < 1e-3,
        "Target handle must keep camera eye fixed"
    );

    // H / V pan axis lock toggling.
    let mut lock = PanAxisLock::Free;
    assert!(toggle_pan_axis_lock_from_key(&mut lock, true, false));
    assert_eq!(lock, PanAxisLock::Horizontal);
    assert!(toggle_pan_axis_lock_from_key(&mut lock, true, false));
    assert_eq!(lock, PanAxisLock::Free);
    assert!(toggle_pan_axis_lock_from_key(&mut lock, false, true));
    assert_eq!(lock, PanAxisLock::Vertical);
    assert!(toggle_pan_axis_lock_from_key(&mut lock, false, true));
    assert_eq!(lock, PanAxisLock::Free);

    // W / E / R shortcuts switch Move / Rotate / Scale and exit free_view / pan_view;
    // H / V work during Pan mode; Esc exits camera selection and free_view cleanly.
    let ctx = egui::Context::default();
    let mut gizmo_mode = TransformGizmoMode::Move;
    let mut show_gizmo = false;
    let mut tool = ViewportInteractionTool::Edit;
    let mut free_view = true;
    let mut pan_view = true;
    let mut pan_lock = PanAxisLock::Free;
    let mut walk_view = false;
    let mut render_preview = true;
    let mut sel_cam = Some(ShowcaseCameraHandle::Position);

    let press_key = |key: egui::Key| egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };

    // H in Pan mode switches pan_lock to Horizontal.
    let _ = ctx.run(press_key(egui::Key::H), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert_eq!(pan_lock, PanAxisLock::Horizontal);

    // E switches to Rotate gizmo and clears free_view / pan_view / render_preview / sel_cam.
    let _ = ctx.run(press_key(egui::Key::E), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert_eq!(gizmo_mode, TransformGizmoMode::Rotate);
    assert!(show_gizmo && !free_view && !pan_view && !render_preview);
    assert!(sel_cam.is_none());

    // R switches to Scale; W switches back to Move.
    let _ = ctx.run(press_key(egui::Key::R), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert_eq!(gizmo_mode, TransformGizmoMode::Scale);

    let _ = ctx.run(press_key(egui::Key::W), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert_eq!(gizmo_mode, TransformGizmoMode::Move);

    // Esc deselects showcase camera first, then exits free_view on next press.
    sel_cam = Some(ShowcaseCameraHandle::Target);
    free_view = true;
    let _ = ctx.run(press_key(egui::Key::Escape), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(sel_cam.is_none());
    assert!(free_view);
    let _ = ctx.run(press_key(egui::Key::Escape), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(!free_view);
}

#[test]
fn ux2_scene_light_and_decal_raycast_picking_bounds_and_quick_edit_gizmo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Add a Spot light at (2, 1, 0) and verify 3D raycast picking + bounds.
    history
        .execute(
            &mut scene,
            Command::AddLightNode {
                name: "KeySpot".into(),
                light: tessel_core::SceneLight::default_for_kind(tessel_core::SceneLightKind::Spot),
                transform: Transform {
                    translation: glam::Vec3::new(2.0, 1.0, 0.0),
                    ..Transform::default()
                },
                parent: None,
            },
        )
        .unwrap();
    let light_id = scene.selected_node.unwrap();

    let hit_light = pick_scene_node(
        &scene,
        glam::Vec3::new(2.0, 1.0, 5.0),
        glam::Vec3::NEG_Z,
        true,
    );
    assert_eq!(hit_light, Some((light_id, None)));
    let (lmin, lmax) = selected_node_world_bounds(&scene, light_id).unwrap();
    assert!((lmin - glam::Vec3::new(1.76, 0.76, -0.24)).length() < 1e-4);
    assert!((lmax - glam::Vec3::new(2.24, 1.24, 0.24)).length() < 1e-4);

    // Hidden light must not be picked.
    scene.nodes.get_mut(&light_id).unwrap().visible = false;
    assert_eq!(
        pick_scene_node(
            &scene,
            glam::Vec3::new(2.0, 1.0, 5.0),
            glam::Vec3::NEG_Z,
            true,
        ),
        None
    );
    scene.nodes.get_mut(&light_id).unwrap().visible = true;

    // 2. Add a DecalNode at (-2, 1, 0) and verify 3D OBB raycast picking + bounds.
    history
        .execute(
            &mut scene,
            Command::AddDecalNode {
                name: "WallCrack".into(),
                decal: tessel_core::DecalNode {
                    box_extents: [0.6, 0.4, 0.2],
                    ..tessel_core::DecalNode::default()
                },
                transform: Transform {
                    translation: glam::Vec3::new(-2.0, 1.0, 0.0),
                    ..Transform::default()
                },
                parent: None,
            },
        )
        .unwrap();
    let decal_id = scene.selected_node.unwrap();

    let hit_decal = pick_scene_node(
        &scene,
        glam::Vec3::new(-2.0, 1.0, 4.0),
        glam::Vec3::NEG_Z,
        true,
    );
    assert_eq!(hit_decal, Some((decal_id, None)));
    let (dmin, dmax) = selected_node_world_bounds(&scene, decal_id).unwrap();
    assert!((dmin - glam::Vec3::new(-2.6, 0.6, -0.2)).length() < 1e-4);
    assert!((dmax - glam::Vec3::new(-1.4, 1.4, 0.2)).length() < 1e-4);

    // 3. Decal quick-edit extent drag math & clamping.
    let ext_x = compute_decal_extent_drag([0.6, 0.4, 0.2], DecalGizmoHandle::ExtentX, 0.35);
    assert!((ext_x[0] - 0.95).abs() < 1e-5 && (ext_x[1] - 0.4).abs() < 1e-5);
    let ext_y = compute_decal_extent_drag([0.6, 0.4, 0.2], DecalGizmoHandle::ExtentY, -10.0);
    assert!((ext_y[1] - 0.05).abs() < 1e-5);
    let ext_z = compute_decal_extent_drag([0.6, 0.4, 0.2], DecalGizmoHandle::ExtentZ, 0.5);
    assert!((ext_z[2] - 0.7).abs() < 1e-5);

    // 4. Decal normal aim ray computes valid quaternion aligned to dragged direction.
    let q = compute_decal_normal_from_ray(
        glam::Vec3::ZERO,
        glam::Vec3::new(0.0, 2.0, 5.0),
        glam::Vec3::NEG_Z,
        glam::Vec3::NEG_Z,
    )
    .expect("normal ray hit");
    let outward = (q * glam::Vec3::Z).normalize();
    assert!(
        (outward - glam::Vec3::Y).length() < 1e-4,
        "outward +Z normal should align with +Y, got {outward:?}"
    );

    // 5. Cancelling a DecalHandle drag restores both Transform and box_extents cleanly.
    let orig_tx = scene.nodes.get(&decal_id).unwrap().transform;
    let orig_ext = scene.decals.get(&decal_id).unwrap().box_extents;
    scene.preview_node_transform(
        decal_id,
        Transform {
            rotation: q,
            ..orig_tx
        },
    );
    scene.decals.get_mut(&decal_id).unwrap().box_extents = [2.0, 2.0, 1.0];
    let mut drag = Some(SceneGadgetDrag::DecalHandle {
        node_id: decal_id,
        handle: DecalGizmoHandle::ExtentX,
        start_transform: orig_tx,
        start_box_extents: orig_ext,
        start_axis_t: 0.6,
    });
    let mut sc = OrbitCamera::new();
    cancel_scene_gadget_drag(&mut scene, &mut sc, &mut drag);
    assert!(drag.is_none());
    assert_eq!(scene.nodes.get(&decal_id).unwrap().transform, orig_tx);
    assert_eq!(scene.decals.get(&decal_id).unwrap().box_extents, orig_ext);
}

#[test]
fn ux3_edit_mode_sub_element_picking_shortcuts_and_gizmo_transforms() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "EditCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 2.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();

    let ctx = egui::Context::default();
    let mut gizmo_mode = TransformGizmoMode::Move;
    let mut show_gizmo = false;
    let mut tool = ViewportInteractionTool::Select;
    let mut free_view = false;
    let mut pan_view = false;
    let mut pan_lock = PanAxisLock::Free;
    let mut walk_view = false;
    let mut render_preview = false;
    let mut sel_cam = None;

    let press = |key: egui::Key| egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };

    // 1. Tab toggles Object Mode -> Edit Mode and enables gizmo.
    assert!(!scene.is_mesh_edit_active());
    let _ = ctx.run(press(egui::Key::Tab), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(scene.is_mesh_edit_active());
    assert!(show_gizmo);
    assert!(
        active_gizmo_world_origin(&scene).is_none(),
        "gizmo must hide when 0 sub-elements are selected in Edit Mode"
    );

    // 2. O toggles Proportional Editing, A toggles Select All / Clear.
    let _ = ctx.run(press(egui::Key::O), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(scene.proportional_edit_enabled);
    let _ = ctx.run(press(egui::Key::A), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert_eq!(scene.mesh_selection.faces.len(), 6);
    assert!(active_gizmo_world_origin(&scene).is_some());

    // Esc clears selection first, second Esc exits Edit Mode -> Object Mode.
    let _ = ctx.run(press(egui::Key::Escape), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(scene.is_mesh_edit_active());
    assert!(scene.mesh_selection.faces.is_empty());

    let _ = ctx.run(press(egui::Key::Escape), |ctx| {
        assert!(handle_viewport_navigation_shortcuts(
            ctx,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(!scene.is_mesh_edit_active());

    // 3. Re-enter Edit Mode and verify screen-space Vertex, Edge, & Face picking + Shift multi-select.
    assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
    let mut cam = OrbitCamera::new();
    cam.target = glam::Vec3::new(0.0, 1.0, 0.0);
    cam.yaw = 0.45;
    cam.pitch = 0.35;
    cam.set_distance(5.0);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));

    // Vertex picking + Shift+Click multi-select
    scene.set_sub_element_mode(SubElementMode::Vertex);
    let mesh_snap = scene.lowpoly_meshes[&nid].clone();
    let v0_px = project_world_point(mesh_snap.vertices[0], &cam, rect).unwrap();
    let v1_px = project_world_point(mesh_snap.vertices[1], &cam, rect).unwrap();
    assert!(handle_edit_mode_sub_element_click(
        &mut scene, &cam, rect, v0_px, false, false
    ));
    assert_eq!(scene.mesh_selection.vertices.len(), 1);
    assert!(handle_edit_mode_sub_element_click(
        &mut scene, &cam, rect, v1_px, true, false
    ));
    assert_eq!(scene.mesh_selection.vertices.len(), 2);

    // Edge picking
    scene.set_sub_element_mode(SubElementMode::Edge);
    let first_edge = tessel_core::mesh_unique_edges(&mesh_snap)[0];
    let mid_world = (mesh_snap.vertices[first_edge.0] + mesh_snap.vertices[first_edge.1]) * 0.5;
    let mid_px = project_world_point(mid_world, &cam, rect).unwrap();
    assert!(handle_edit_mode_sub_element_click(
        &mut scene, &cam, rect, mid_px, false, false
    ));
    assert_eq!(scene.mesh_selection.edges.len(), 1);

    // Face picking via raycast
    scene.set_sub_element_mode(SubElementMode::Face);
    let picked_face = pick_mesh_face(
        &scene,
        nid,
        glam::Vec3::new(0.0, 1.0, 6.0),
        glam::Vec3::NEG_Z,
    )
    .expect("front face hit");
    scene.select_face_multi_ui(picked_face, false);
    assert!(active_gizmo_world_origin(&scene).is_some());

    // 4. Cancelling SubElementMove drag restores initial vertices with zero revision bump.
    let initial_verts = scene.lowpoly_meshes[&nid].vertices.clone();
    let rev_before = scene.revision;
    let (previewed, _, _) = tessel_core::compute_moved_vertices_symmetric(
        &initial_verts,
        &[0, 1],
        glam::Vec3::new(0.0, 0.5, 0.0),
        None,
        tessel_core::ProportionalFalloff::Smooth,
        false,
    )
    .unwrap();
    scene.preview_mesh_vertices(nid, &previewed);
    assert!((scene.lowpoly_meshes[&nid].vertices[0].y - previewed[0].y).abs() < 1e-5);
    assert_eq!(scene.revision, rev_before);

    let mut drag = Some(GizmoDragState::SubElementMove(SubElementMoveDrag {
        node_id: nid,
        axis: GizmoAxis::Y,
        single_face: Some(picked_face),
        vertex_ids: vec![0, 1],
        initial_vertices: initial_verts.clone(),
        start_world_pos: glam::Vec3::ZERO,
        node_world_inv: glam::Mat4::IDENTITY,
        start_axis_t: 0.0,
        start_plane_hit: glam::Vec3::ZERO,
        last_local_delta: glam::Vec3::new(0.0, 0.5, 0.0),
        falloff_radius: None,
        falloff_type: tessel_core::ProportionalFalloff::Smooth,
        mirror_x: false,
    }));
    cancel_gizmo_drag(&mut scene, &mut drag);
    assert!(drag.is_none());
    assert_eq!(scene.lowpoly_meshes[&nid].vertices, initial_verts);
    assert_eq!(scene.revision, rev_before);
}

#[test]
fn ux4_interactive_poly_tool_drag_preview_commit_cancel_and_prop_ring() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Ux4Box".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();
    let orig_faces = scene.lowpoly_meshes[&nid].faces.len();

    // 1. M shortcut toggles Live Mirror-X in Edit Mode, and Esc exits PolyTool.
    assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
    scene.set_sub_element_mode(SubElementMode::Face);
    scene.select_face_multi_ui(FaceId(0), false);
    assert!(!scene.lowpoly_mirror_x);

    let ctx = egui::Context::default();
    let mut gizmo_mode = TransformGizmoMode::Move;
    let mut show_gizmo = true;
    let mut tool = ViewportInteractionTool::PolyTool(PolyInteractiveTool::Extrude);
    let mut free_view = false;
    let mut pan_view = false;
    let mut pan_lock = PanAxisLock::Free;
    let mut walk_view = false;
    let mut render_preview = false;
    let mut sel_cam = None;

    let key_input = |key: egui::Key| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run(key_input(egui::Key::M), |c| {
        assert!(handle_viewport_navigation_shortcuts(
            c,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert!(scene.lowpoly_mirror_x);

    // 2. Active PolyToolDragState live-previews on mesh and cancels cleanly on Esc without touching history.
    let rev_before = scene.revision;
    let undo_before = history.undo_len();
    let orig_mesh = scene.lowpoly_meshes[&nid].clone();
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new(POLY_TOOL_DRAG_ID),
            Some(PolyToolDragState {
                scene_uid: scene.scene_uid(),
                node_id: nid,
                tool: PolyInteractiveTool::Extrude,
                original_mesh: orig_mesh.clone(),
                original_revision: rev_before,
                face_ids: vec![FaceId(0)],
                mirror_x: false,
                start_pointer_pos: egui::pos2(400.0, 300.0),
                extrude_screen_dir: egui::vec2(0.0, -1.0),
                current_value: 0.4,
                loop_edge: None,
                loop_cuts: 1,
                from_normal_handle: false,
                handle_origin_world: None,
                handle_normal_world: None,
                handle_local_normal: None,
            }),
        );
    });
    let (previewed, _) =
        tessel_core::extrude_faces_with_mirror_x(&orig_mesh, &[FaceId(0)], 0.4, false).unwrap();
    scene
        .lowpoly_meshes
        .insert(nid, std::sync::Arc::new(previewed));
    assert!(scene.lowpoly_meshes[&nid].faces.len() > orig_faces);

    let _ = ctx.run(key_input(egui::Key::Escape), |c| {
        assert!(handle_viewport_navigation_shortcuts(
            c,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut sel_cam,
        ));
    });
    assert_eq!(scene.lowpoly_meshes[&nid].faces.len(), orig_faces);
    assert_eq!(scene.revision, rev_before);
    assert_eq!(history.undo_len(), undo_before);

    // 3. Snap & parameter helpers behave deterministically across Extrude, Inset, Bevel, LoopCut.
    let dist = compute_extrude_drag_distance(
        egui::pos2(100.0, 200.0),
        egui::pos2(100.0, 120.0),
        egui::vec2(0.0, -1.0),
        5.0,
        true,
    );
    assert!(dist > 0.0 && ((dist / 0.05).round() * 0.05 - dist).abs() < 1e-5);
    assert!(compute_inset_drag_factor(egui::pos2(0.0, 0.0), egui::pos2(100.0, 0.0), true) >= 0.25);
    assert!(compute_bevel_drag_amount(egui::pos2(0.0, 0.0), egui::pos2(80.0, 0.0), true) >= 0.15);
    assert!(
        compute_loop_cut_slide_factor(egui::pos2(100.0, 0.0), egui::pos2(150.0, 0.0), false) > 0.5
    );

    // 4. Proportional ring geometry & rim drag resize `proportional_edit_radius` cleanly.
    scene.proportional_edit_enabled = true;
    scene.proportional_edit_radius = 0.75;
    let cam = OrbitCamera::new();
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let (center_2d, ring_px, handle_pos, px_per_unit) =
        proportional_ring_geometry(&scene, &cam, rect).expect("prop ring");
    assert!(ring_px >= 16.0);
    assert!(handle_pos.x > center_2d.x);
    assert!(px_per_unit > 0.0);

    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(rect),
            events: vec![
                egui::Event::PointerButton {
                    pos: handle_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerMoved(handle_pos + egui::vec2(45.0, 0.0)),
            ],
            ..Default::default()
        },
        |c| {
            c.data_mut(|d| d.insert_temp(egui::Id::new(PROP_RING_DRAG_ID), true));
            egui::CentralPanel::default().show(c, |ui| {
                let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                assert!(handle_proportional_ring_gizmo_input(
                    ui.ctx(),
                    rect,
                    &resp,
                    &mut scene,
                    &cam
                ));
                draw_proportional_ring_gizmo_overlay(ui, rect, &scene, &cam);
            });
        },
    );
    assert!(scene.proportional_edit_radius > 0.75);
}

#[test]
fn group_gizmo_origin_anchors_at_child_bounds_center_and_empty_group_falls_back() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "PropsGroup".to_string(),
                transform: Transform::default(),
                parent: None,
            },
        )
        .expect("create group");
    let group_id = scene.selected_node.expect("group id");

    // Empty group falls back to its own local origin [0, 0, 0].
    scene.selected_node = Some(group_id);
    let empty_origin = active_gizmo_world_origin(&scene).expect("empty group origin");
    assert!(empty_origin.abs_diff_eq(glam::Vec3::ZERO, 1e-4));

    // Add a child mesh located far away at [50, 0, 50] under the Group at [0, 0, 0].
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "FarCube".to_string(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 2.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .expect("create cube");
    let child_id = scene.selected_node.expect("child id");
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: child_id,
                parent: Some(group_id),
            },
        )
        .expect("parent child");
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id: child_id,
                transform: Transform {
                    translation: glam::Vec3::new(50.0, 0.0, 50.0),
                    rotation: glam::Quat::IDENTITY,
                    scale: glam::Vec3::ONE,
                },
            },
        )
        .expect("move child");

    scene.selected_node = Some(group_id);
    let (bmin, bmax) = selected_node_world_bounds(&scene, group_id).expect("group bounds");
    let expected_center = (bmin + bmax) * 0.5;
    let group_origin = active_gizmo_world_origin(&scene).expect("group gizmo origin");
    assert!(
        group_origin.abs_diff_eq(expected_center, 1e-4),
        "expected group gizmo at child bounds center {expected_center:?}, got {group_origin:?}"
    );
    assert!(
        group_origin.x > 48.0 && group_origin.z > 48.0,
        "group gizmo should be near [50, _, 50], got {group_origin:?}"
    );
}

#[test]
fn sun_origin_and_target_gizmo_drag_updates_azimuth_and_elevation() {
    let mut cam = OrbitCamera::new();
    cam.target = glam::Vec3::new(2.0, 1.0, -3.0);
    let init_az = 0.8_f32;
    let init_el = 0.7_f32;
    let start_origin = sun_handle_world_pos(&cam, (init_az, init_el), None, SunGizmoHandle::Origin);
    let start_target = sun_handle_world_pos(&cam, (init_az, init_el), None, SunGizmoHandle::Target);
    assert!(start_target.abs_diff_eq(cam.target, 1e-5));

    // Round-trip at zero delta preserves azimuth & elevation.
    let (rt_az, rt_el) = apply_sun_gizmo_world_delta(
        start_origin,
        start_target,
        SunGizmoHandle::Origin,
        glam::Vec3::ZERO,
    )
    .expect("zero delta");
    assert!((rt_az - init_az).abs() < 1e-4);
    assert!((rt_el - init_el).abs() < 1e-4);

    // Moving Origin upward (+Y) increases elevation.
    let (_, higher_el) = apply_sun_gizmo_world_delta(
        start_origin,
        start_target,
        SunGizmoHandle::Origin,
        glam::Vec3::new(0.0, 3.0, 0.0),
    )
    .expect("origin +Y");
    assert!(higher_el > init_el && higher_el <= MAX_SUN_ELEVATION);

    // Moving Target upward (+Y) lowers Origin-Target vector, decreasing elevation.
    let (_, lower_el) = apply_sun_gizmo_world_delta(
        start_origin,
        start_target,
        SunGizmoHandle::Target,
        glam::Vec3::new(0.0, 2.0, 0.0),
    )
    .expect("target +Y");
    assert!(lower_el < init_el && lower_el >= MIN_SUN_ELEVATION);
}

#[test]
fn spot_and_rim_light_target_gizmo_drag_updates_light_rotation() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let down_rot = tessel_core::quat_from_light_direction(glam::Vec3::NEG_Y).expect("down rot");
    history
        .execute(
            &mut scene,
            Command::AddLightNode {
                name: "KeySpot".to_string(),
                light: tessel_core::SceneLight {
                    kind: tessel_core::SceneLightKind::Spot,
                    range: 10.0,
                    ..tessel_core::SceneLight::default()
                },
                transform: Transform {
                    translation: glam::Vec3::new(0.0, 4.0, 0.0),
                    rotation: down_rot,
                    scale: glam::Vec3::ONE,
                },
                parent: None,
            },
        )
        .expect("create spot");
    let spot_id = scene.selected_node.expect("spot id");
    history
        .execute(
            &mut scene,
            Command::AddLightNode {
                name: "FillPoint".to_string(),
                light: tessel_core::SceneLight {
                    kind: tessel_core::SceneLightKind::Point,
                    ..tessel_core::SceneLight::default()
                },
                transform: Transform {
                    translation: glam::Vec3::new(2.0, 2.0, 0.0),
                    ..Transform::default()
                },
                parent: None,
            },
        )
        .expect("create point");
    let point_id = scene.selected_node.expect("point id");

    assert!(scene_light_target_world_pos(&scene, point_id).is_none());
    let initial_target =
        scene_light_target_world_pos(&scene, spot_id).expect("spot target world pos");
    assert!(initial_target.y < 4.0);

    // Drag the Spot light target to [+6, 0, +4] and verify its world emission direction aims there.
    let start_tx = scene.nodes.get(&spot_id).expect("spot node").transform;
    let origin =
        tessel_core::light_node_world_matrix(&scene, spot_id).transform_point3(glam::Vec3::ZERO);
    let desired_target = glam::Vec3::new(6.0, 0.0, 4.0);
    let next_tx =
        compute_light_target_transform(start_tx, glam::Quat::IDENTITY, origin, desired_target)
            .expect("updated light transform");
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id: spot_id,
                transform: next_tx,
            },
        )
        .expect("commit light transform");

    let updated_dir = tessel_core::light_direction_from_world_matrix(
        tessel_core::light_node_world_matrix(&scene, spot_id),
    );
    let expected_dir = (desired_target - origin).normalize();
    assert!(
        updated_dir.dot(expected_dir) > 0.999,
        "spot light should aim at {desired_target:?}: got {updated_dir:?} vs {expected_dir:?}"
    );
}

#[test]
fn arp2_studio_viewport_draws_drop_hover_overlay_when_files_hovered() {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        hovered_files: vec![egui::HoveredFile {
            path: Some(std::path::PathBuf::from("/tmp/prop.glb")),
            ..Default::default()
        }],
        ..Default::default()
    };
    let out = ctx.run(raw, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            let rect = ui.max_rect();
            draw_studio_drop_hover_overlay(ui, rect);
        });
    });
    let dump = format!("{:?}", out.shapes);
    assert!(dump.contains("Drop .tessel / .glb / .obj to Import into TesselStudio"));
}

#[test]
fn arp3_edit_mode_marquee_box_lasso_edge_loop_and_scroll_proportional_radius() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "LoopBox".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 2.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();
    // Subdivide once with a loop cut so interior valence-4 vertices exist for edge-loop walking.
    let seed_edge = tessel_core::mesh_unique_edges(&scene.lowpoly_meshes[&nid])[0];
    history
        .execute(
            &mut scene,
            Command::LoopCutMesh {
                node_id: nid,
                params: tessel_core::LoopCutParams {
                    target: tessel_core::LoopCutTarget::Edge(seed_edge.0, seed_edge.1),
                    cuts: 2,
                    factor: 0.5,
                },
            },
        )
        .unwrap();

    assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
    let mesh = scene.lowpoly_meshes[&nid].clone();

    // 1. Edge-loop & Face-loop walkers select closed quad rings (>1 edge / >1 face).
    let all_edges = tessel_core::mesh_unique_edges(&mesh);
    let best_edge_loop = all_edges
        .iter()
        .map(|&e| compute_mesh_edge_loop(&mesh, e))
        .max_by_key(|l| l.len())
        .unwrap_or_default();
    assert!(
        best_edge_loop.len() >= 4,
        "quad mesh must produce a closed edge loop of >= 4 edges, got {}",
        best_edge_loop.len()
    );
    let best_face_loop = all_edges
        .iter()
        .map(|&e| compute_mesh_face_loop(&mesh, e))
        .max_by_key(|l| l.len())
        .unwrap_or_default();
    assert!(
        best_face_loop.len() >= 4,
        "quad mesh must produce a closed face loop of >= 4 faces, got {}",
        best_face_loop.len()
    );

    // 2. B shortcut cycles Box -> Lasso -> None and Esc cancels cleanly.
    let ctx = egui::Context::default();
    assert_eq!(cycle_edit_marquee_mode(&ctx), Some(EditMarqueeMode::Box));
    assert_eq!(cycle_edit_marquee_mode(&ctx), Some(EditMarqueeMode::Lasso));
    assert!(cancel_edit_marquee(&ctx));
    assert_eq!(active_edit_marquee_mode(&ctx), None);

    // 3. Marquee Box selects projected vertices; Lasso polygon selects inside points and subtracts cleanly.
    let cam = OrbitCamera::new();
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    scene.set_sub_element_mode(SubElementMode::Vertex);
    let hits_box = apply_edit_mode_marquee_selection(
        &mut scene,
        &cam,
        rect,
        &EditMarqueeRegion::Box(rect),
        false,
        false,
    );
    assert_eq!(hits_box, mesh.vertices.len());
    assert_eq!(scene.mesh_selection.vertices.len(), mesh.vertices.len());

    let lasso_poly = vec![
        egui::pos2(0.0, 0.0),
        egui::pos2(800.0, 0.0),
        egui::pos2(800.0, 600.0),
        egui::pos2(0.0, 600.0),
    ];
    assert!(point_in_polygon_2d(egui::pos2(400.0, 300.0), &lasso_poly));
    assert!(!point_in_polygon_2d(egui::pos2(-10.0, 300.0), &lasso_poly));
    let sub_hits = apply_edit_mode_marquee_selection(
        &mut scene,
        &cam,
        rect,
        &EditMarqueeRegion::Lasso(lasso_poly),
        false,
        true,
    );
    assert_eq!(sub_hits, mesh.vertices.len());
    assert!(scene.mesh_selection.vertices.is_empty());

    // 4. Scroll-wheel proportional radius adjustment scales smoothly and clamps to [0.05, 50.0].
    let r_up = adjust_proportional_radius_from_scroll(1.0, 40.0);
    let r_down = adjust_proportional_radius_from_scroll(1.0, -40.0);
    assert!(r_up > 1.05 && r_up < 1.25);
    assert!(r_down < 0.95 && r_down > 0.80);
    assert!((adjust_proportional_radius_from_scroll(50.0, 120.0) - 50.0).abs() < 1e-5);
    assert!((adjust_proportional_radius_from_scroll(0.05, -120.0) - 0.05).abs() < 1e-5);
    assert!((adjust_proportional_radius_from_scroll(1.5, f32::NAN) - 1.5).abs() < 1e-5);
}

#[test]
fn arp3_poly_normal_handle_and_loop_cut_scroll_wheel_adjust_cuts() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "ExtrudeCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 2.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    assert!(scene.set_mesh_edit_mode(MeshEditMode::Edit));
    scene.set_sub_element_mode(SubElementMode::Face);
    scene.select_face_multi_ui(FaceId(0), false);

    let ctx = egui::Context::default();
    let ext_handle = compute_active_poly_face_handle(&ctx, &scene, PolyInteractiveTool::Extrude)
        .expect("Extrude must produce a 3D normal face handle for selected face");
    assert!(!ext_handle.is_inset);
    assert!(!ext_handle.active);
    assert!((glam::Vec3::from_array(ext_handle.normal).length() - 1.0).abs() < 1e-4);

    let ins_handle = compute_active_poly_face_handle(&ctx, &scene, PolyInteractiveTool::Inset)
        .expect("Inset must produce a 3D normal face handle for selected face");
    assert!(ins_handle.is_inset);
    assert!(compute_active_poly_face_handle(&ctx, &scene, PolyInteractiveTool::Bevel).is_none());

    // Inset handle drag inward along -screen_dir yields positive inset factor.
    let factor = compute_inset_handle_drag_factor(
        egui::pos2(200.0, 200.0),
        egui::pos2(200.0, 260.0),
        egui::vec2(0.0, -1.0),
        false,
    );
    assert!(factor > 0.2 && factor <= 0.92);

    // Scroll wheel adjusts Loop Cut cuts within [1, MAX_LOOP_CUTS] without multi-frame decay runaway.
    let mut accum = 0.0_f32;
    assert_eq!(step_loop_cut_scroll_accum(1, &mut accum, 40.0), 2);
    assert_eq!(step_loop_cut_scroll_accum(2, &mut accum, -40.0), 1);
    assert_eq!(step_loop_cut_scroll_accum(1, &mut accum, -40.0), 1);
    assert_eq!(
        step_loop_cut_scroll_accum(tessel_core::MAX_LOOP_CUTS, &mut accum, 40.0),
        tessel_core::MAX_LOOP_CUTS
    );
    assert_eq!(step_loop_cut_scroll_accum(3, &mut accum, f32::NAN), 3);
    // Fine trackpad deltas accumulate until threshold (20 px) before stepping.
    let mut tp_accum = 0.0_f32;
    assert_eq!(step_loop_cut_scroll_accum(1, &mut tp_accum, 8.0), 1);
    assert_eq!(step_loop_cut_scroll_accum(1, &mut tp_accum, 8.0), 1);
    assert_eq!(step_loop_cut_scroll_accum(1, &mut tp_accum, 8.0), 2);
}

#[test]
fn arp3_light_gizmos_visibility_gates_picking_and_badges() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::AddLightNode {
                name: "KeyLight".into(),
                light: tessel_core::SceneLight::default_for_kind(
                    tessel_core::SceneLightKind::Point,
                ),
                transform: Transform {
                    translation: glam::Vec3::new(0.0, 1.0, 0.0),
                    ..Transform::default()
                },
                parent: None,
            },
        )
        .unwrap();
    let light_id = scene.selected_node.unwrap();
    let cam = OrbitCamera::new();
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let world_pos =
        tessel_core::light_node_world_matrix(&scene, light_id).transform_point3(glam::Vec3::ZERO);
    let sp = project_world_point(world_pos, &cam, rect).expect("light projects on screen");

    assert_eq!(
        pick_viewport_light_or_decal_badge(&scene, &cam, rect, sp, true),
        Some(light_id)
    );
    assert_eq!(
        pick_viewport_light_or_decal_badge(&scene, &cam, rect, sp, false),
        None,
        "hidden light gizmos must not be pickable via 2D viewport badges"
    );
    assert_eq!(
        pick_scene_node(
            &scene,
            glam::Vec3::new(0.0, 1.0, 4.0),
            glam::Vec3::NEG_Z,
            true
        ),
        Some((light_id, None))
    );
    assert_eq!(
        pick_scene_node(
            &scene,
            glam::Vec3::new(0.0, 1.0, 4.0),
            glam::Vec3::NEG_Z,
            false
        ),
        None,
        "hidden light gizmos must not be raycast-picked in 3D when light_gizmos is false"
    );
}

#[test]
fn dp3_voxel_shortcuts_switch_tools_and_toggle_symmetry() {
    let ctx = egui::Context::default();
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Voxel;
    let mut gizmo_mode = TransformGizmoMode::Move;
    let mut show_gizmo = true;
    let mut tool = ViewportInteractionTool::Select;
    let mut free_view = true;
    let mut pan_view = true;
    let mut pan_lock = PanAxisLock::Horizontal;
    let mut walk_view = false;
    let mut render_preview = false;
    let mut selected_cam = None;

    let press = |key: egui::Key| egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };

    for (key, expected) in [
        (egui::Key::B, VoxelTool::Place),
        (egui::Key::C, VoxelTool::Erase),
        (egui::Key::P, VoxelTool::Paint),
        (egui::Key::G, VoxelTool::BoxFill),
        (egui::Key::O, VoxelTool::EllipsoidFill),
        (egui::Key::I, VoxelTool::Eyedropper),
    ] {
        let mut handled = false;
        let _ = ctx.run(press(key), |c| {
            handled = handle_viewport_navigation_shortcuts(
                c,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut selected_cam,
            );
        });
        assert!(handled);
        assert_eq!(scene.voxel_tool, expected);
        assert_eq!(tool, ViewportInteractionTool::Edit);
        assert!(!free_view);
        assert!(!pan_view);
    }

    for key in [egui::Key::X, egui::Key::Y, egui::Key::Z] {
        let mut handled = false;
        let _ = ctx.run(press(key), |c| {
            handled = handle_viewport_navigation_shortcuts(
                c,
                &mut scene,
                &mut gizmo_mode,
                &mut show_gizmo,
                &mut tool,
                &mut free_view,
                &mut pan_view,
                &mut pan_lock,
                &mut walk_view,
                &mut render_preview,
                &mut selected_cam,
            );
        });
        assert!(handled);
    }
    assert!(scene.voxel_symmetry.x);
    assert!(scene.voxel_symmetry.y);
    assert!(scene.voxel_symmetry.z);

    let mut handled_q = false;
    let _ = ctx.run(press(egui::Key::Q), |c| {
        handled_q = handle_viewport_navigation_shortcuts(
            c,
            &mut scene,
            &mut gizmo_mode,
            &mut show_gizmo,
            &mut tool,
            &mut free_view,
            &mut pan_view,
            &mut pan_lock,
            &mut walk_view,
            &mut render_preview,
            &mut selected_cam,
        );
    });
    assert!(handled_q);
    assert_eq!(tool, ViewportInteractionTool::Select);
}

#[test]
fn dp3_voxel_box_stamp_and_symmetry_hollow_expansion() {
    let (mn, mx) = voxel_box_stamp_bounds(VoxelCoord::new(2, 0, 2), [3, 3, 3]);
    assert_eq!(mn, VoxelCoord::new(1, 0, 1));
    assert_eq!(mx, VoxelCoord::new(3, 2, 3));

    let color = tessel_core::PaletteIndex::new(4).unwrap();
    let sym = tessel_core::Symmetry3D {
        x: true,
        y: false,
        z: false,
    };
    let edits = expand_voxel_box_with_symmetry(mn, mx, Some(color), true, sym);
    // 3x3x3 hollow shell = 26 voxels, mirrored across X=0 (x=1..=3 -> x=-4..=-2, disjoint) = 52 voxels.
    assert_eq!(edits.len(), 52);
}
