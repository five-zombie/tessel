use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::WindowEvent;

use tessel_ai::LiveMcpServerHandle;
use tessel_core::{Command, GroupTypeFile, HistoryStack, SceneState, ViewRendererHelper};
use tessel_render::{OrbitCamera, WalkthroughHelperVisual};

use crate::mcp_render_worker::McpRenderJob;
use crate::tabs::{create_project_scene, NewProjectKind, TabId};
use crate::ui;

use super::camera_mcp::{
    apply_live_screenshot_preview_default, handle_camera_tool_call, smooth_step_camera,
    smooth_step_light,
};
use super::state::{
    advance_walkthrough_gait_state, handle_dropped_files, load_project_or_detect_legacy,
    normalize_bundle_save_path, request_mode_switch, resolve_studio_import_placement,
    save_scene_bundle_to_path, GaitStepInput, ModeSwitchContext, OpenBundleError,
    PendingModeSwitch, StudioState,
};
use super::{
    compute_next_idle_wakeup, compute_next_repaint_delay, format_window_title,
    should_engage_first_person_pointer_lock, should_forward_window_event_to_egui,
    JOB_POLL_INTERVAL, LIVE_MCP_POLL_INTERVAL,
};

#[test]
fn format_window_title_shows_filename_and_dirty_star() {
    assert_eq!(format_window_title(None, false), "Tessel — Untitled");
    assert_eq!(format_window_title(None, true), "Tessel — Untitled*");
    let path = std::path::Path::new("/tmp/hero.tessel");
    assert_eq!(
        format_window_title(Some(path), false),
        "Tessel — hero.tessel"
    );
    assert_eq!(
        format_window_title(Some(path), true),
        "Tessel — hero.tessel*"
    );
}

#[test]
fn camera_tools_drive_viewport_state() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let mut cam = OrbitCamera::new();
    let mut scene_cam = OrbitCamera::default_showcase();
    assert!((cam.distance - 9.0).abs() < 1e-6);

    let res = handle_camera_tool_call(
        "camera_zoom",
        &serde_json::json!({ "distance": 3.0 }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((res["camera"]["distance"].as_f64().unwrap() - 3.0).abs() < 1e-4);

    handle_camera_tool_call(
        "camera_zoom",
        &serde_json::json!({ "factor": 0.5 }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.distance - 1.5).abs() < 1e-4);

    handle_camera_tool_call(
        "camera_look_at",
        &serde_json::json!({ "target": [1.0, 0.5, -2.0] }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert_eq!(cam.target, glam::Vec3::new(1.0, 0.5, -2.0));
    let before = (cam.yaw, cam.pitch);
    handle_camera_tool_call(
        "camera_orbit",
        &serde_json::json!({ "dx": 40.0, "dy": -15.0 }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.yaw - before.0).abs() > 1e-6);
    assert!((cam.pitch - before.1).abs() > 1e-6);
    let target_before = cam.target;
    handle_camera_tool_call(
        "camera_pan",
        &serde_json::json!({ "dx": 30.0, "dy": 10.0 }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.target - target_before).length() > 1e-6);

    handle_camera_tool_call(
        "camera_preset",
        &serde_json::json!({ "name": "front" }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!(cam.yaw.abs() < 1e-6);
    handle_camera_tool_call(
        "camera_reset",
        &serde_json::json!({}),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.distance - 9.0).abs() < 1e-6);

    let pose_res = handle_camera_tool_call(
        "camera_set_pose",
        &serde_json::json!({
            "camera": "scene",
            "target": [0.0, 1.2, 0.0],
            "yaw_deg": 90.0,
            "pitch_deg": 20.0,
            "distance": 5.0,
            "fov_deg": 65.0
        }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert_eq!(pose_res["target_camera"], "scene");
    assert!((scene_cam.yaw - 90.0_f32.to_radians()).abs() < 1e-5);
    assert!((scene_cam.distance - 5.0).abs() < 1e-5);
    assert!((scene_cam.fov_y_radians.to_degrees() - 65.0).abs() < 1e-3);
    assert!((cam.distance - 9.0).abs() < 1e-6);

    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "OffCenter".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 4.0,
                material: tessel_core::PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id: nid,
                transform: tessel_core::Transform {
                    translation: glam::Vec3::new(30.0, 2.0, -20.0),
                    ..Default::default()
                },
            },
        )
        .unwrap();
    handle_camera_tool_call(
        "camera_focus",
        &serde_json::json!({}),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.target - glam::Vec3::new(30.0, 4.0, -20.0)).length() < 1.0);
}

#[test]
fn smooth_step_camera_and_light_converge() {
    let mut cam = OrbitCamera::new();
    let mut goal = OrbitCamera::new();
    goal.yaw = 2.4;
    goal.pitch = 0.8;
    goal.distance = 4.0;
    goal.target = glam::Vec3::new(1.0, 1.5, -0.5);
    let mut moving = true;
    for _ in 0..120 {
        moving = smooth_step_camera(&mut cam, goal, 0.016);
        if !moving {
            break;
        }
    }
    assert!(!moving);
    assert!((cam.distance - goal.distance).abs() < 1e-4);

    let mut az = 0.1_f32;
    let mut el = 0.4_f32;
    let mut light_moving = true;
    for _ in 0..120 {
        light_moving = smooth_step_light(&mut az, &mut el, 5.9, 1.1, 0.016);
        if !light_moving {
            break;
        }
    }
    assert!(!light_moving);
    assert!((el - 1.1).abs() < 1e-4);
}

#[test]
fn q1_large_distance_smooth_step_and_zoom_converge_without_spin() {
    let mut cur = OrbitCamera::new();
    let mut goal = OrbitCamera::new();
    goal.target = glam::Vec3::new(600.0, 0.0, -600.0);
    goal.set_distance(tessel_render::MAX_CAMERA_DISTANCE);
    let mut steps = 0usize;
    while smooth_step_camera(&mut cur, goal, 0.016) && steps < 500 {
        steps += 1;
    }
    assert!(
        steps < 500,
        "smooth_step_camera must converge without ULP spin at distance=1000"
    );
    assert!((cur.distance - tessel_render::MAX_CAMERA_DISTANCE).abs() < 1e-4);
    assert!((cur.target - goal.target).length() < 1e-3);

    let scene = SceneState::new();
    let mut cam = OrbitCamera::new();
    let mut scene_cam = OrbitCamera::default_showcase();
    cam.set_distance(tessel_render::MIN_CAMERA_DISTANCE);
    handle_camera_tool_call(
        "camera_zoom",
        &serde_json::json!({ "distance": 1000.0 }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.distance - 1000.0).abs() < 1e-4);

    handle_camera_tool_call(
        "camera_zoom",
        &serde_json::json!({ "distance": 0.25 }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.distance - 0.25).abs() < 1e-4);
}

#[test]
fn camera_tools_reject_bad_input() {
    let scene = SceneState::new();
    let mut cam = OrbitCamera::new();
    let mut scene_cam = OrbitCamera::default_showcase();
    for (name, v) in [
        ("camera_zoom", serde_json::json!({})),
        ("camera_zoom", serde_json::json!({ "factor": -1.0 })),
        ("camera_zoom", serde_json::json!({ "distance": 0.0 })),
        ("camera_orbit", serde_json::json!({ "dx": 1.0 })),
        (
            "camera_look_at",
            serde_json::json!({ "target": [0.0, 0.0] }),
        ),
        (
            "camera_preset",
            serde_json::json!({ "name": "upside-down" }),
        ),
        ("camera_preset", serde_json::json!({})),
        ("camera_set_pose", serde_json::json!({})),
        ("camera_set_pose", serde_json::json!({ "distance": 0.0 })),
        ("camera_set_pose", serde_json::json!({ "telephoto": "yes" })),
        ("camera_set_pose", serde_json::json!({ "orthographic": 1 })),
        ("camera_set_pose", serde_json::json!({ "fov_deg": 5.0 })),
        ("camera_set_pose", serde_json::json!({ "fov_deg": 150.0 })),
        (
            "camera_set_pose",
            serde_json::json!({ "target": [1.0, 2.0, 3.0], "fov_deg": 5.0 }),
        ),
        ("camera_get", serde_json::json!({ "camera": "invalid" })),
        ("camera_get", serde_json::json!({ "camera": 123 })),
        ("camera_get", serde_json::json!({ "camera": true })),
        ("camera_nope", serde_json::json!({})),
    ] {
        assert!(
            handle_camera_tool_call(name, &v, &scene, &mut cam, &mut scene_cam).is_err(),
            "{name} should be rejected"
        );
    }
    assert!((cam.distance - 9.0).abs() < 1e-6);
    assert_eq!(cam.target, glam::Vec3::new(0.0, 0.8, 0.0));

    handle_camera_tool_call(
        "camera_set_pose",
        &serde_json::json!({
            "target": null,
            "yaw_deg": null,
            "distance": null,
            "telephoto": true,
            "fov_deg": 75.0
        }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    assert!((cam.fov_y_radians.to_degrees() - 75.0).abs() < 1e-3);

    scene_cam.set_distance(50.0);
    handle_camera_tool_call(
        "camera_focus",
        &serde_json::json!({ "camera": "scene" }),
        &scene,
        &mut cam,
        &mut scene_cam,
    )
    .unwrap();
    let def_sc = OrbitCamera::default_showcase();
    assert!((scene_cam.distance - def_sc.distance).abs() < 1e-5);
    assert!((scene_cam.yaw - def_sc.yaw).abs() < 1e-5);
}

#[test]
fn external_scene_replace_clears_project_path_and_bumps_generation() {
    let mut studio = StudioState::default();
    studio
        .tabs
        .active_mut()
        .set_file_path(Some(std::path::PathBuf::from("hero.tessel")));
    studio.tabs.active_mut().camera_3d_target = Some(OrbitCamera::new());
    let prev_gen = studio.tabs.active().scene_generation;
    studio.tabs.active_mut().scene = SceneState::new();
    studio.sync_after_external_scene_replace();
    assert!(studio.tabs.active().project_files.current_path.is_none());
    assert!(studio.tabs.active().file_path().is_none());
    assert_eq!(
        studio.tabs.active().scene_generation,
        prev_gen.wrapping_add(1)
    );
    assert!(studio.tabs.active().camera_3d_target.is_none());
}

#[test]
fn compute_next_repaint_delay_sleeps_when_idle_and_honors_earliest_wakeup() {
    assert_eq!(compute_next_repaint_delay(Duration::MAX, false, None), None);
    assert_eq!(
        compute_next_repaint_delay(Duration::ZERO, true, Some(Duration::from_secs(5))),
        Some(Duration::ZERO)
    );
    assert_eq!(
        compute_next_repaint_delay(Duration::MAX, true, Some(Duration::from_secs(5))),
        Some(JOB_POLL_INTERVAL)
    );
    assert_eq!(
        compute_next_repaint_delay(Duration::MAX, false, Some(Duration::from_secs(3))),
        Some(Duration::from_secs(3))
    );
    assert_eq!(
        compute_next_repaint_delay(
            Duration::from_millis(25),
            true,
            Some(Duration::from_secs(3))
        ),
        Some(Duration::from_millis(25))
    );
}

#[test]
fn create_project_scene_initializes_requested_mode() {
    let (pixel_scene, _) = create_project_scene(NewProjectKind::Pixel).unwrap();
    assert_eq!(pixel_scene.active_mode, tessel_core::AppMode::Pixel);
    assert!(pixel_scene.active_pixel_node().is_some());

    let (voxel_scene, _) = create_project_scene(NewProjectKind::Voxel).unwrap();
    assert_eq!(voxel_scene.active_mode, tessel_core::AppMode::Voxel);
    assert!(voxel_scene.active_voxel_node().is_some());

    let (lowpoly_scene, _) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    assert_eq!(lowpoly_scene.active_mode, tessel_core::AppMode::Poly);
}

#[test]
fn mode_switch_between_canvas_modes_starts_new_project_and_prompts_when_dirty() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let mut character_origin = NewProjectKind::Voxel;
    let mut pending = None;
    let mut pending_new_project = None;

    request_mode_switch(
        ModeSwitchContext {
            scene: &mut scene,
            history: &mut history,
            character_origin: &mut character_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: false,
            has_saved_file: false,
        },
        tessel_core::AppMode::Pixel,
    )
    .unwrap();
    assert!(pending.is_none());
    assert_eq!(pending_new_project, Some(NewProjectKind::Pixel));

    pending_new_project = None;
    request_mode_switch(
        ModeSwitchContext {
            scene: &mut scene,
            history: &mut history,
            character_origin: &mut character_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: false,
            has_saved_file: true,
        },
        tessel_core::AppMode::Poly,
    )
    .unwrap();
    assert_eq!(
        pending,
        Some(PendingModeSwitch {
            target_kind: NewProjectKind::LowPoly
        })
    );
    assert!(pending_new_project.is_none());

    let (mut lp_scene, mut lp_history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    assert!(lp_scene.lowpoly_meshes.is_empty());
    let mut lp_origin = NewProjectKind::LowPoly;
    pending = None;
    pending_new_project = None;
    request_mode_switch(
        ModeSwitchContext {
            scene: &mut lp_scene,
            history: &mut lp_history,
            character_origin: &mut lp_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: false,
            has_saved_file: false,
        },
        tessel_core::AppMode::Character,
    )
    .unwrap();
    assert_eq!(lp_scene.active_mode, tessel_core::AppMode::Character);
    assert_eq!(lp_origin, NewProjectKind::LowPoly);
    assert!(pending.is_none());
    assert!(pending_new_project.is_none());

    request_mode_switch(
        ModeSwitchContext {
            scene: &mut lp_scene,
            history: &mut lp_history,
            character_origin: &mut lp_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: false,
            has_saved_file: false,
        },
        tessel_core::AppMode::Poly,
    )
    .unwrap();
    assert_eq!(lp_scene.active_mode, tessel_core::AppMode::Poly);
    assert!(pending.is_none());
    assert!(pending_new_project.is_none());

    request_mode_switch(
        ModeSwitchContext {
            scene: &mut lp_scene,
            history: &mut lp_history,
            character_origin: &mut lp_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: false,
            has_saved_file: false,
        },
        tessel_core::AppMode::Character,
    )
    .unwrap();
    request_mode_switch(
        ModeSwitchContext {
            scene: &mut lp_scene,
            history: &mut lp_history,
            character_origin: &mut lp_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: false,
            has_saved_file: false,
        },
        tessel_core::AppMode::Voxel,
    )
    .unwrap();
    assert_eq!(pending_new_project, Some(NewProjectKind::Voxel));

    let (mut vox_scene, mut vox_history) = create_project_scene(NewProjectKind::Voxel).unwrap();
    let mut vox_origin = NewProjectKind::Voxel;
    pending = None;
    pending_new_project = None;
    request_mode_switch(
        ModeSwitchContext {
            scene: &mut vox_scene,
            history: &mut vox_history,
            character_origin: &mut vox_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: true,
            has_saved_file: false,
        },
        tessel_core::AppMode::Character,
    )
    .unwrap();
    assert_eq!(vox_scene.active_mode, tessel_core::AppMode::Character);
    assert_eq!(vox_origin, NewProjectKind::Voxel);

    request_mode_switch(
        ModeSwitchContext {
            scene: &mut vox_scene,
            history: &mut vox_history,
            character_origin: &mut vox_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: true,
            has_saved_file: false,
        },
        tessel_core::AppMode::Poly,
    )
    .unwrap();
    assert_eq!(
        pending,
        Some(PendingModeSwitch {
            target_kind: NewProjectKind::LowPoly
        })
    );
    assert_eq!(vox_scene.active_mode, tessel_core::AppMode::Character);

    pending = None;
    request_mode_switch(
        ModeSwitchContext {
            scene: &mut vox_scene,
            history: &mut vox_history,
            character_origin: &mut vox_origin,
            pending: &mut pending,
            pending_new_project: &mut pending_new_project,
            has_unsaved_changes: true,
            has_saved_file: false,
        },
        tessel_core::AppMode::Voxel,
    )
    .unwrap();
    assert!(pending.is_none());
    assert!(pending_new_project.is_none());
    assert_eq!(vox_scene.active_mode, tessel_core::AppMode::Voxel);
}

#[test]
fn replace_scene_bumps_generation_resets_render_preview_and_clears_recovery() {
    let mut studio = StudioState::default();
    let tmp_recovery = std::env::temp_dir().join("tessel_replace_scene_recovery_test.tessel");
    let _ = std::fs::write(&tmp_recovery, b"stale-autosave");
    studio.tabs.active_mut().project_files =
        crate::project_files::ProjectFileManager::with_recovery_path(tmp_recovery.clone());
    studio.dialogs.quick_start.has_recovery =
        studio.tabs.active().project_files.has_recovery_snapshot();
    assert!(studio.dialogs.quick_start.has_recovery);

    studio.tabs.active_mut().render_preview = true;
    studio.dialogs.new_project_kind = NewProjectKind::Voxel;
    let prev_gen = studio.tabs.active().scene_generation;

    let (next_scene, next_history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    studio.replace_scene(next_scene, next_history, true);

    assert_eq!(
        studio.tabs.active().scene_generation,
        prev_gen.wrapping_add(1)
    );
    assert!(!studio.tabs.active().render_preview);
    assert_eq!(studio.dialogs.new_project_kind, NewProjectKind::LowPoly);
    assert!(!tmp_recovery.exists());
    assert!(!studio.dialogs.quick_start.has_recovery);
}

#[test]
fn compute_next_idle_wakeup_honors_mcp_poll_and_debounce_deadline() {
    let now = Instant::now();
    assert_eq!(compute_next_idle_wakeup(now, None, None, false), None);

    let poll_deadline = compute_next_idle_wakeup(now, None, None, true).unwrap();
    assert_eq!(poll_deadline, now + LIVE_MCP_POLL_INTERVAL);

    let flush_sooner = now + Duration::from_millis(30);
    assert_eq!(
        compute_next_idle_wakeup(now, None, Some(flush_sooner), true),
        Some(flush_sooner)
    );

    let repaint_sooner = now + Duration::from_millis(10);
    assert_eq!(
        compute_next_idle_wakeup(now, Some(repaint_sooner), Some(flush_sooner), true),
        Some(repaint_sooner)
    );
}

#[test]
fn live_screenshot_inherits_render_preview_unless_explicitly_overridden() {
    let mut omitted = serde_json::json!({ "width": 320, "height": 240 });
    apply_live_screenshot_preview_default(&mut omitted, true);
    assert_eq!(omitted["preview"], serde_json::json!(true));

    let mut null_preview = serde_json::json!({ "preview": null });
    apply_live_screenshot_preview_default(&mut null_preview, true);
    assert_eq!(null_preview["preview"], serde_json::json!(true));

    let mut explicit_false = serde_json::json!({ "preview": false });
    apply_live_screenshot_preview_default(&mut explicit_false, true);
    assert_eq!(explicit_false["preview"], serde_json::json!(false));

    let mut preview_off = serde_json::json!({ "width": 320 });
    apply_live_screenshot_preview_default(&mut preview_off, false);
    assert!(preview_off.get("preview").is_none());
}

#[test]
fn camera_get_set_pose_and_apply_bookmark_return_framing_diagnostics() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "HeroCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 2.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SaveCameraBookmark {
                bookmark: tessel_core::CameraBookmark {
                    name: "hero_shot".into(),
                    target: [0.0, 0.0, 0.0],
                    yaw: 0.5,
                    pitch: 0.25,
                    distance: 8.0,
                },
            },
        )
        .unwrap();

    let mut vp_cam = OrbitCamera::new();
    let mut sc_cam = OrbitCamera::default_showcase();

    let got = handle_camera_tool_call(
        "camera_get",
        &serde_json::json!({ "node_name": "HeroCube" }),
        &scene,
        &mut vp_cam,
        &mut sc_cam,
    )
    .unwrap();
    assert_eq!(got["framing"]["target_kind"], "node");
    assert!(got["framing"]["recommended_distance"].as_f64().unwrap() > 0.25);

    vp_cam.set_orthographic(true);
    vp_cam.set_fov_degrees(22.0);
    let applied = handle_camera_tool_call(
        "camera_apply_bookmark",
        &serde_json::json!({ "name": "hero_shot" }),
        &scene,
        &mut vp_cam,
        &mut sc_cam,
    )
    .unwrap();
    assert_eq!(applied["bookmark"], "hero_shot");
    assert_eq!(applied["framing"]["fully_in_frustum"], true);
    assert!((vp_cam.distance - 8.0).abs() < 1e-4);
    assert!(!vp_cam.orthographic);
    assert!((vp_cam.fov_y_radians - OrbitCamera::DEFAULT_FOV_Y_RADIANS).abs() < 1e-4);

    let hero_id = scene.nodes.keys().next().unwrap().0;
    assert!(handle_camera_tool_call(
        "camera_get",
        &serde_json::json!({ "node_id": hero_id, "node_name": "WrongName" }),
        &scene,
        &mut vp_cam,
        &mut sc_cam,
    )
    .is_err());

    assert!(handle_camera_tool_call(
        "camera_apply_bookmark",
        &serde_json::json!({ "name": "nonexistent" }),
        &scene,
        &mut vp_cam,
        &mut sc_cam,
    )
    .is_err());
}

#[test]
fn w4_live_mcp_multi_workspace_isolation_load_to_gui_and_limit() {
    use std::io::{Read as _, Write as _};

    let base = std::env::temp_dir().join(format!("tessel_w4_app_live_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let default_exports = base.join("exports");
    let ws_a_dir = base.join("ws_a");
    let ws_b_dir = base.join("ws_b");
    let ws_c_dir = base.join("ws_c");
    let ws_d_dir = base.join("ws_d");
    for d in [&default_exports, &ws_a_dir, &ws_b_dir, &ws_c_dir, &ws_d_dir] {
        std::fs::create_dir_all(d).unwrap();
    }

    let mut saved_a = SceneState::new();
    (Command::CreatePrimitiveMesh {
        name: "AlphaAsset".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.0,
        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
    })
    .apply(&mut saved_a)
    .unwrap();
    tessel_io::save_tessel_project_atomic(&ws_a_dir.join("alpha.tessel"), &saved_a).unwrap();

    let mut saved_b = SceneState::new();
    (Command::CreatePrimitiveMesh {
        name: "BetaAsset".into(),
        kind: tessel_core::PrimitiveKind::Sphere,
        size: 1.0,
        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
    })
    .apply(&mut saved_b)
    .unwrap();
    tessel_io::save_tessel_project_atomic(&ws_b_dir.join("beta.tessel"), &saved_b).unwrap();

    let mut studio = StudioState::default();
    studio.dialogs.export_dialog.output_dir = default_exports.clone();
    studio.settings.allowed_export_dir = default_exports.clone();
    studio.settings.workspaces.clear();

    let ws_a = studio.settings.add_workspace(ws_a_dir.clone()).unwrap();
    let ws_b = studio.settings.add_workspace(ws_b_dir.clone()).unwrap();
    let _ws_c = studio.settings.add_workspace(ws_c_dir.clone()).unwrap();
    assert!(studio.settings.add_workspace(ws_d_dir.clone()).is_err());
    assert_eq!(
        studio.settings.workspaces.len(),
        tessel_io::MAX_ACTIVE_WORKSPACES
    );

    let handle = LiveMcpServerHandle::start_with_token(0, "tsl_w4_live_test".into()).unwrap();
    let port = handle.port;
    let token = handle.token.clone();
    studio.mcp.server = Some(handle);

    let send_http = |studio: &mut StudioState,
                     header_ws: Option<&str>,
                     body: serde_json::Value|
     -> serde_json::Value {
        let addr = format!("127.0.0.1:{port}");
        let tok = token.clone();
        let hdr_ws = header_ws.map(str::to_string);
        let body_str = body.to_string();
        let client = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(&addr).unwrap();
            let ws_line = hdr_ws
                .map(|id| format!("X-Tessel-Workspace-Id: {id}\r\n"))
                .unwrap_or_default();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok}\r\n{ws_line}Content-Length: {}\r\n\r\n{body_str}",
                body_str.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });

        for _ in 0..200 {
            studio.poll_live_mcp(Instant::now(), (640, 480), 1.0, |job| {
                job.reply_error(tessel_ai::AiError::RendererUnavailable("no gpu".into()));
            });
            if client.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let raw = client.join().unwrap();
        let body_part = raw.split("\r\n\r\n").nth(1).unwrap();
        serde_json::from_str(body_part).unwrap()
    };

    let parse_res = |resp: &serde_json::Value| -> (bool, serde_json::Value) {
        let is_err = resp["result"]["isError"].as_bool().unwrap();
        let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
        (is_err, serde_json::from_str(txt).unwrap())
    };

    let r_req = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "workspace_load_to_gui", "arguments": { "path": "alpha.tessel" } }
        }),
    );
    assert_eq!(parse_res(&r_req).1["code"], "WORKSPACE_REQUIRED");

    let r_def_exp = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "project_export", "arguments": { "filename": "starter.glb", "format": "glb" } }
        }),
    );
    assert!(!parse_res(&r_def_exp).0);
    assert!(default_exports.join("starter.glb").exists());

    let tabs_before_stateless = studio.tabs.len();
    let r_init = send_http(
        &mut studio,
        Some(&ws_a.id),
        serde_json::json!({ "jsonrpc": "2.0", "id": 101, "method": "initialize" }),
    );
    assert_eq!(r_init["result"]["export_dir"], ".");
    let r_ver = send_http(
        &mut studio,
        Some(&ws_a.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 102, "method": "tools/call",
            "params": { "name": "workspace_verify", "arguments": {} }
        }),
    );
    assert!(!parse_res(&r_ver).0);
    assert!(parse_res(&r_ver).1.get("workspace_id").is_none());
    assert_eq!(studio.tabs.len(), tabs_before_stateless);

    let r_load_a = send_http(
        &mut studio,
        Some(&ws_a.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "workspace_load_to_gui", "arguments": { "path": "alpha.tessel" } }
        }),
    );
    let (is_err, val_a) = parse_res(&r_load_a);
    assert!(!is_err, "ws_a load_to_gui failed: {val_a}");
    assert!(val_a.get("workspace_id").is_none());
    assert_eq!(val_a["path"], "alpha.tessel");
    assert!(!studio.dialogs.quick_start.open);
    let tab_a_id = TabId(val_a["tab_id"].as_u64().unwrap());
    assert_eq!(studio.tabs.active_id(), tab_a_id);
    assert!(studio
        .tabs
        .by_id(tab_a_id)
        .unwrap()
        .scene
        .nodes
        .values()
        .any(|n| n.name == "AlphaAsset"));

    let r_save_a = send_http(
        &mut studio,
        Some(&ws_a.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 103, "method": "tools/call",
            "params": { "name": "project_save", "arguments": { "filename": "alpha_saved.tessel" } }
        }),
    );
    let (save_err, save_val) = parse_res(&r_save_a);
    assert!(!save_err, "project_save failed: {save_val}");
    assert_eq!(save_val["output_path"], "alpha_saved.tessel");
    assert!(!studio.tabs.by_id(tab_a_id).unwrap().is_dirty());
    assert_eq!(
        studio.tabs.by_id(tab_a_id).unwrap().title(),
        "alpha_saved.tessel"
    );

    let r_b_mut = send_http(
        &mut studio,
        Some(&ws_b.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "mesh_create_primitive", "arguments": { "name": "OnlyInBeta", "kind": "cube" } }
        }),
    );
    assert!(!parse_res(&r_b_mut).0);
    assert_eq!(studio.tabs.active_id(), tab_a_id);

    let r_bg_prev = send_http(
        &mut studio,
        Some(&ws_b.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 104, "method": "resources/read",
            "params": { "uri": "tessel://viewport/preview" }
        }),
    );
    assert!(
        r_bg_prev["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("background workspace tabs"),
        "unexpected background preview error: {r_bg_prev}"
    );
    assert!(!studio
        .tabs
        .by_id(tab_a_id)
        .unwrap()
        .scene
        .nodes
        .values()
        .any(|n| n.name == "OnlyInBeta"));

    let r_load_b = send_http(
        &mut studio,
        Some(&ws_b.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "workspace_load_to_gui", "arguments": { "path": "beta.tessel" } }
        }),
    );
    let (is_err, val_b) = parse_res(&r_load_b);
    assert!(!is_err, "ws_b load_to_gui failed: {val_b}");
    let tab_b_id = TabId(val_b["tab_id"].as_u64().unwrap());
    assert_ne!(tab_a_id, tab_b_id);
    assert!(studio
        .tabs
        .by_id(tab_b_id)
        .unwrap()
        .scene
        .nodes
        .values()
        .any(|n| n.name == "BetaAsset"));
    assert!(studio
        .tabs
        .by_id(tab_a_id)
        .unwrap()
        .scene
        .nodes
        .values()
        .any(|n| n.name == "AlphaAsset"));

    let r_escape = send_http(
        &mut studio,
        Some(&ws_a.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": { "name": "workspace_load_to_gui", "arguments": { "path": "../ws_b/beta.tessel" } }
        }),
    );
    assert_eq!(parse_res(&r_escape).1["code"], "WORKSPACE_ACCESS_DENIED");

    assert!(studio.settings.remove_workspace(&ws_a.id));
    studio.tabs.detach_workspace(&ws_a.id);
    let r_revoked = send_http(
        &mut studio,
        Some(&ws_a.id),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "workspace_verify", "arguments": {} }
        }),
    );
    assert_eq!(parse_res(&r_revoked).1["code"], "WORKSPACE_NOT_FOUND");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn poll_live_mcp_dispatches_render_and_contended_read_chunk_without_blocking() {
    let mut studio = StudioState::default();
    let handle = LiveMcpServerHandle::start_with_token(0, "tok_x2".into()).unwrap();
    let port = handle.port;
    studio.mcp.server = Some(handle);

    let held_store = Arc::clone(&studio.tabs.active().mcp_chunk_store);
    let held_guard = held_store.lock().unwrap();

    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 77,
        "method": "tools/call",
        "params": {
            "name": "viewport_screenshot_read_chunk",
            "arguments": { "job_id": "missing", "chunk_index": 0 }
        }
    })
    .to_string();
    let client = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok_x2\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    });

    let mut dispatched: Vec<McpRenderJob> = Vec::new();
    let start = Instant::now();
    for _ in 0..100 {
        studio.poll_live_mcp(Instant::now(), (640, 480), 1.0, |job| dispatched.push(job));
        if !dispatched.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "poll_live_mcp must not block while mcp_chunk_store is locked"
    );
    assert_eq!(dispatched.len(), 1);
    assert!(matches!(dispatched[0], McpRenderJob::ReadChunk { .. }));

    drop(held_guard);
    dispatched
        .pop()
        .unwrap()
        .reply_error(tessel_ai::AiError::InvalidArguments(
            "chunk not found".into(),
        ));
    let raw = client.join().unwrap();
    assert!(raw.contains("chunk not found"));
}

#[test]
fn mf5c_open_detects_legacy_zip_and_roundtrips_modular_v3_bundles() {
    let base = std::env::temp_dir().join(format!("tessel_mf5c_bundle_io_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let legacy_path = base.join("old_asset.tessel");
    let mut legacy_scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "LegacyCube".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.0,
        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut legacy_scene)
    .unwrap();
    tessel_io::save_tessel_project_atomic(&legacy_path, &legacy_scene).unwrap();
    assert!(matches!(
        load_project_or_detect_legacy(&legacy_path),
        Err(OpenBundleError::Legacy { schema_version: 2 })
    ));

    let mut studio_scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "HouseMesh".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 2.0,
        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut studio_scene)
    .unwrap();
    let studio_path = normalize_bundle_save_path(base.join("town"), tessel_io::BundleKind::Studio);
    assert_eq!(
        studio_path.extension().and_then(|e| e.to_str()),
        Some("tesselstudio")
    );
    save_scene_bundle_to_path(
        &studio_path,
        tessel_io::BundleKind::Studio,
        &studio_scene,
        None,
    )
    .unwrap();
    let loaded = load_project_or_detect_legacy(&studio_path)
        .ok()
        .expect("modular v3 .tesselstudio bundle must load cleanly");
    assert_eq!(loaded.kind, tessel_io::BundleKind::Studio);
    assert!(tessel_core::validate_studio_hierarchy(&loaded.scene).is_ok());
    assert_eq!(loaded.scene.lowpoly_meshes.len(), 1);
    assert_eq!(loaded.scene.nodes.len(), 3);
    assert!(!loaded.scene.render_refs.is_empty());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn mf5c_virtual_studio_roundtrip_commits_atomically_and_view_renderer_locks() {
    let mut studio = StudioState::default();
    let main_tab_id = studio.tabs.active_id();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let gp_house_main = tessel_core::GroupPath::studio_group("house").unwrap();
    let gp_house = gp_house_main.join("unit").unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: gp_house_main,
                name: "house".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: gp_house.clone(),
                name: "unit".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: gp_house.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "House".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                }),
            },
        )
        .unwrap();
    let house_id = scene.selected_node.unwrap();

    let gp_tree_main = tessel_core::GroupPath::studio_group("tree").unwrap();
    let gp_tree = gp_tree_main.join("unit").unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: gp_tree_main,
                name: "tree".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: gp_tree.clone(),
                name: "unit".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: gp_tree.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "Tree".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                }),
            },
        )
        .unwrap();
    for e in scene.render_refs.values_mut() {
        e.dirty = false;
    }
    studio.replace_scene(scene, history, true);

    let vs_id = studio.open_virtual_studio_for_node(house_id, None).unwrap();
    assert_eq!(studio.tabs.active_id(), vs_id);
    assert!(studio.tabs.active().is_virtual_studio());
    assert_eq!(studio.tabs.active().scene.nodes.len(), 2);

    {
        let tab = studio.tabs.active_mut();
        tessel_core::apply_virtual_studio_stage(
            &mut tab.scene,
            tessel_core::VirtualStudioStage::TexturingStudio,
        );
        tab.history
            .execute(
                &mut tab.scene,
                Command::RenameNode {
                    node_id: house_id,
                    name: "HouseEdited".into(),
                },
            )
            .unwrap();
    }

    let undo_before = studio.tabs.by_id(main_tab_id).unwrap().history.undo_len();
    studio.commit_active_virtual_studio(None).unwrap();
    assert_eq!(studio.tabs.active_id(), main_tab_id);
    assert!(!studio.tabs.active().is_virtual_studio());
    assert_eq!(
        studio.tabs.active().scene.nodes[&house_id].name,
        "HouseEdited"
    );
    assert!(studio.tabs.active().scene.render_refs[&gp_house].dirty);
    assert!(!studio.tabs.active().scene.render_refs[&gp_tree].dirty);
    assert_eq!(studio.tabs.active().history.undo_len(), undo_before + 1);

    studio.set_view_renderer_mode(true, Some(ViewRendererHelper::SpawnCharacterHelper), None);
    assert!(studio.tabs.active().scene.is_view_renderer_locked());
    assert!(studio.walkthrough.character.is_some());
    assert!(studio.open_virtual_studio_for_node(house_id, None).is_err());

    studio.set_view_renderer_mode(false, None, None);
    assert!(!studio.tabs.active().scene.is_view_renderer_locked());
    assert!(studio.walkthrough.character.is_none());
}

#[test]
fn so3_resolve_studio_import_placement_and_drag_drop_work() {
    let mut studio = StudioState::default();
    studio.tabs.active_mut().bundle_kind = tessel_io::BundleKind::Studio;

    let tmp_dir = std::env::temp_dir().join(format!("tessel_so3_drop_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let legacy_a = tmp_dir.join("legacy_a.tessel");
    let legacy_b = tmp_dir.join("legacy_b.tessel");
    std::fs::write(&legacy_a, b"dummy").unwrap();
    std::fs::write(&legacy_b, b"dummy").unwrap();

    studio.dialogs.converter_dialog.open_batch_dialog();
    let ctx = egui::Context::default();
    let mut raw_conv = egui::RawInput::default();
    raw_conv.dropped_files.push(egui::DroppedFile {
        path: Some(legacy_a.clone()),
        ..Default::default()
    });
    raw_conv.dropped_files.push(egui::DroppedFile {
        path: Some(legacy_b.clone()),
        ..Default::default()
    });
    let _ = ctx.run(raw_conv, |c| {
        assert!(handle_dropped_files(c, &mut studio));
    });
    assert_eq!(studio.dialogs.converter_dialog.source_paths.len(), 2);
    studio.dialogs.converter_dialog.open = false;

    let obj_path = tmp_dir.join("crate_prop.obj");
    std::fs::write(&obj_path, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();

    let mut raw_studio = egui::RawInput::default();
    raw_studio.dropped_files.push(egui::DroppedFile {
        path: Some(obj_path),
        ..Default::default()
    });
    let _ = ctx.run(raw_studio, |c| {
        assert!(handle_dropped_files(c, &mut studio));
    });
    assert!(studio.dialogs.last_error.is_none());
    let main_gp = tessel_core::GroupPath::new("group-scenes/crate_prop").unwrap();
    let child_gp = tessel_core::GroupPath::new("group-scenes/crate_prop/crate_prop").unwrap();
    assert!(studio
        .tabs
        .active()
        .scene
        .render_refs
        .contains_key(&main_gp));
    assert!(studio
        .tabs
        .active()
        .scene
        .render_refs
        .contains_key(&child_gp));

    let main_id = studio.tabs.active().scene.render_refs[&main_gp]
        .root_node_id
        .unwrap();
    studio.tabs.active_mut().scene.selected_node = None;
    studio
        .interaction
        .outliner_rename
        .checked_groups
        .insert(main_id);
    let placement = resolve_studio_import_placement(
        &studio.tabs.active().scene,
        &studio.interaction.outliner_rename.checked_groups,
    );
    assert_eq!(
        placement,
        tessel_io::ContextualGroupPlacement::ChildOf(main_gp)
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn m5_walkthrough_gait_froude_distance_driven_phase_transitions() {
    let step = |phase, blend, moved, grounded| {
        advance_walkthrough_gait_state(GaitStepInput {
            current_phase_rad: phase,
            current_blend: blend,
            moved_dist: moved,
            dt: 0.1,
            grounded,
            character_height_m: 1.75,
            walk_speed_mps: 3.6,
            gravity: 9.81,
        })
    };

    let (p_walk, b_walk, m_walk) = step(0.0, 0.0, 0.14, true);
    assert_eq!(m_walk, tessel_core::math::GaitMode::Walk);
    assert!(p_walk > 0.0 && p_walk < std::f32::consts::TAU);
    assert!(b_walk > 0.0);

    let (p_jog, _, m_jog) = step(0.0, 0.0, 0.32, true);
    assert_eq!(m_jog, tessel_core::math::GaitMode::JogTrot);
    assert!(p_jog > 0.0);

    let (p_sprint, b_sprint, m_sprint) = step(0.0, 0.5, 0.65, true);
    assert_eq!(m_sprint, tessel_core::math::GaitMode::SprintGallop);
    assert!(p_sprint > 0.0);
    assert!(b_sprint > 0.5);

    let (p_air, b_air, m_air) = step(1.2, 0.8, 0.4, false);
    assert_eq!(m_air, tessel_core::math::GaitMode::Idle);
    assert!((p_air - 1.2).abs() < 1e-6);
    assert!(b_air < 0.8);

    let (p_idle, b_idle, m_idle) = step(0.5, 0.0, 0.001, true);
    assert_eq!(m_idle, tessel_core::math::GaitMode::Idle);
    assert!((p_idle - 0.5).abs() < 1e-6);
    assert_eq!(b_idle, 0.0);
}

#[test]
fn arp3_first_person_pointer_lock_guards_mode_helper_focus_and_modals() {
    use ui::view_renderer_bar::WalkthroughCameraView;

    assert!(should_engage_first_person_pointer_lock(
        true,
        ViewRendererHelper::SpawnCharacterHelper,
        WalkthroughCameraView::FirstPersonEye,
        true,
        true,
        false,
    ));
    assert!(!should_engage_first_person_pointer_lock(
        false,
        ViewRendererHelper::SpawnCharacterHelper,
        WalkthroughCameraView::FirstPersonEye,
        true,
        true,
        false,
    ));
    assert!(!should_engage_first_person_pointer_lock(
        true,
        ViewRendererHelper::CameraWalkNoclip,
        WalkthroughCameraView::FirstPersonEye,
        true,
        true,
        false,
    ));
    assert!(!should_engage_first_person_pointer_lock(
        true,
        ViewRendererHelper::SpawnCharacterHelper,
        WalkthroughCameraView::ThirdPerson,
        true,
        true,
        false,
    ));
    assert!(!should_engage_first_person_pointer_lock(
        true,
        ViewRendererHelper::SpawnCharacterHelper,
        WalkthroughCameraView::FirstPersonEye,
        false,
        true,
        false,
    ));
    assert!(!should_engage_first_person_pointer_lock(
        true,
        ViewRendererHelper::SpawnCharacterHelper,
        WalkthroughCameraView::FirstPersonEye,
        true,
        false,
        false,
    ));
    assert!(!should_engage_first_person_pointer_lock(
        true,
        ViewRendererHelper::SpawnCharacterHelper,
        WalkthroughCameraView::FirstPersonEye,
        true,
        true,
        true,
    ));

    let focus_ev = WindowEvent::Focused(false);
    assert!(should_forward_window_event_to_egui(true, &focus_ev));
    let wheel_ev = WindowEvent::MouseWheel {
        device_id: winit::event::DeviceId::dummy(),
        delta: winit::event::MouseScrollDelta::LineDelta(0.0, 1.0),
        phase: winit::event::TouchPhase::Moved,
    };
    assert!(!should_forward_window_event_to_egui(true, &wheel_ev));
    assert!(should_forward_window_event_to_egui(false, &wheel_ev));
}

#[test]
fn pv4_pixel_standalone_toggles_2d_preview_not_3d_view_renderer() {
    let mut studio = StudioState::default();
    let (pixel_scene, pixel_history) = create_project_scene(NewProjectKind::Pixel).unwrap();
    studio.replace_scene(pixel_scene, pixel_history, false);
    assert!(!studio.tabs.active().is_studio_workspace());
    assert_eq!(
        studio.tabs.active().scene.active_mode,
        tessel_core::AppMode::Pixel
    );

    studio.toggle_preview_or_view_renderer(None);
    assert!(studio.dialogs.pixel_preview.open);
    assert!(!studio.tabs.active().scene.view_renderer.active);
    assert!(studio.walkthrough.character.is_none());

    studio.toggle_preview_or_view_renderer(None);
    assert!(!studio.dialogs.pixel_preview.open);
    assert!(!studio.tabs.active().scene.view_renderer.active);

    let (studio_scene, studio_history) =
        create_project_scene(NewProjectKind::TesselStudio).unwrap();
    studio.replace_scene(studio_scene, studio_history, true);
    studio.toggle_preview_or_view_renderer(None);
    assert!(!studio.dialogs.pixel_preview.open);
    assert!(studio.tabs.active().scene.view_renderer.active);
    assert_eq!(
        studio.active_view_renderer_workspace_kind(),
        ui::view_renderer_bar::ViewRendererWorkspaceKind::Studio
    );
    assert_eq!(
        studio.walkthrough.helper_visual,
        WalkthroughHelperVisual::HumanClay
    );
}

#[test]
fn pv4_voxel_standalone_view_renderer_auto_selects_voxel_character() {
    let mut studio = StudioState::default();
    let (voxel_scene, voxel_history) = create_project_scene(NewProjectKind::Voxel).unwrap();
    studio.replace_scene(voxel_scene, voxel_history, false);
    assert!(!studio.tabs.active().is_studio_workspace());
    assert_eq!(
        studio.tabs.active().scene.active_mode,
        tessel_core::AppMode::Voxel
    );

    studio.walkthrough.helper_visual = WalkthroughHelperVisual::HumanClay;
    studio.toggle_preview_or_view_renderer(None);
    assert!(!studio.dialogs.pixel_preview.open);
    assert!(studio.tabs.active().scene.view_renderer.active);
    assert_eq!(
        studio.active_view_renderer_workspace_kind(),
        ui::view_renderer_bar::ViewRendererWorkspaceKind::VoxelStandalone
    );
    assert_eq!(
        studio.walkthrough.helper_visual,
        WalkthroughHelperVisual::VoxelCharacter
    );

    studio.walkthrough.helper_visual = WalkthroughHelperVisual::HumanClay;
    studio.set_view_renderer_mode(true, Some(ViewRendererHelper::SpawnCharacterHelper), None);
    assert_eq!(
        studio.walkthrough.helper_visual,
        WalkthroughHelperVisual::VoxelCharacter
    );
    assert!(studio.walkthrough.character.is_some());
}

#[test]
fn d23_01_stateless_tools_list_and_tools_resource_preserve_active_tab_tier_without_spawning_tab() {
    let mut studio = StudioState::default();
    let (lp_scene, lp_history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    studio.replace_scene(lp_scene, lp_history, false);
    assert_eq!(
        studio.tabs.active().scene.standalone_asset_type_file_lock(),
        Some(GroupTypeFile::LowPoly)
    );
    let tab_count_before = studio.tabs.len();

    let tab = studio
        .tabs
        .find_mcp_target_tab_mut(None)
        .expect("active default tab must match");
    let list_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {}
    });
    let list_resp = tessel_ai::dispatch_mcp_message_with_options(
        &list_req,
        &mut tab.scene,
        &mut tab.history,
        &studio.dialogs.export_dialog.output_dir,
        tessel_ai::McpDispatchOptions {
            preview_png: None,
            tool_modes: &studio.dialogs.mcp_dialog.tool_modes,
            workspaces: &studio.settings.workspaces,
            header_workspace_id: None,
            is_background_tab: false,
            change_sessions: None,
            progress_tx: None,
            session_mode: tessel_ai::McpSessionMode::LiveGui,
        },
    )
    .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    let mesh_edit = tools
        .iter()
        .find(|t| t["name"] == "mesh_edit")
        .expect("mesh_edit tool present");
    let actions = mesh_edit["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(
        !actions.iter().any(|a| a == "sculpt_stroke"),
        "low-poly standalone tier lock must filter sculpt_stroke from tools/list"
    );

    let res_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "resources/read",
        "params": { "uri": "tessel://tools/mesh_edit" }
    });
    let res_resp = tessel_ai::dispatch_mcp_message_with_options(
        &res_req,
        &mut tab.scene,
        &mut tab.history,
        &studio.dialogs.export_dialog.output_dir,
        tessel_ai::McpDispatchOptions {
            preview_png: None,
            tool_modes: &studio.dialogs.mcp_dialog.tool_modes,
            workspaces: &studio.settings.workspaces,
            header_workspace_id: None,
            is_background_tab: false,
            change_sessions: None,
            progress_tx: None,
            session_mode: tessel_ai::McpSessionMode::LiveGui,
        },
    )
    .unwrap();
    let text = res_resp["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(!text.contains("sculpt_stroke"));
    assert_eq!(studio.tabs.len(), tab_count_before);
    assert!(studio
        .tabs
        .find_mcp_target_tab_mut(Some("ws_unknown"))
        .is_none());
    assert_eq!(studio.tabs.len(), tab_count_before);
}

#[test]
fn camera_snap_syncs_both_directions_and_rejects_invalid_from() {
    let scene = SceneState::new();
    let mut viewport_cam = OrbitCamera::default();
    let mut scene_cam = OrbitCamera::default_showcase();
    scene_cam.target = glam::Vec3::new(1.5, 2.0, -3.5);
    scene_cam.yaw = 0.75;
    scene_cam.pitch = 2.4;
    scene_cam.set_distance(7.25);
    scene_cam.set_fov_degrees(38.0);
    scene_cam.set_orthographic(true);

    let res_default = handle_camera_tool_call(
        "camera_snap",
        &serde_json::json!({}),
        &scene,
        &mut viewport_cam,
        &mut scene_cam,
    )
    .unwrap();
    assert_eq!(res_default["ok"], true);
    assert_eq!(res_default["from"], "scene");
    assert_eq!(res_default["target_camera"], "viewport");
    assert!(res_default.get("camera").is_some());
    assert!(res_default.get("viewport").is_some());
    assert!(res_default.get("scene").is_some());
    assert!(res_default.get("framing").is_some());
    assert!((viewport_cam.target - scene_cam.target).length() < 1e-5);
    assert!((viewport_cam.yaw - scene_cam.yaw).abs() < 1e-5);
    assert!((viewport_cam.pitch - 1.52).abs() < 1e-5);
    assert!((viewport_cam.distance - 7.25).abs() < 1e-5);
    assert!((viewport_cam.fov_y_radians - scene_cam.fov_y_radians).abs() < 1e-5);
    assert!(viewport_cam.orthographic);

    viewport_cam.target = glam::Vec3::new(-2.0, 0.5, 4.0);
    viewport_cam.yaw = -1.1;
    viewport_cam.pitch = -0.45;
    viewport_cam.set_distance(4.5);
    viewport_cam.set_fov_degrees(52.0);
    viewport_cam.set_orthographic(false);

    let res_vp = handle_camera_tool_call(
        "camera_snap",
        &serde_json::json!({ "from": "viewport" }),
        &scene,
        &mut viewport_cam,
        &mut scene_cam,
    )
    .unwrap();
    assert_eq!(res_vp["ok"], true);
    assert_eq!(res_vp["from"], "viewport");
    assert_eq!(res_vp["target_camera"], "scene");
    assert!((scene_cam.target - viewport_cam.target).length() < 1e-5);
    assert!((scene_cam.yaw - viewport_cam.yaw).abs() < 1e-5);
    assert!((scene_cam.pitch - viewport_cam.pitch).abs() < 1e-5);
    assert!((scene_cam.distance - 4.5).abs() < 1e-5);
    assert!((scene_cam.fov_y_radians - viewport_cam.fov_y_radians).abs() < 1e-5);
    assert!(!scene_cam.orthographic);

    let res_null = handle_camera_tool_call(
        "camera_snap",
        &serde_json::json!({ "from": null }),
        &scene,
        &mut viewport_cam,
        &mut scene_cam,
    )
    .unwrap();
    assert_eq!(res_null["from"], "scene");
    assert_eq!(res_null["target_camera"], "viewport");

    for (raw, expected_from) in [
        ("\t scene \t", "scene"),
        ("viewport\t", "viewport"),
        ("  SCENE  ", "scene"),
    ] {
        let res_ws = handle_camera_tool_call(
            "camera_snap",
            &serde_json::json!({ "from": raw }),
            &scene,
            &mut viewport_cam,
            &mut scene_cam,
        )
        .unwrap();
        assert_eq!(res_ws["from"], expected_from);
    }

    for bad in [
        serde_json::json!({ "from": "other" }),
        serde_json::json!({ "from": "" }),
        serde_json::json!({ "from": 123 }),
        serde_json::json!({ "from": true }),
        serde_json::json!({ "from": "scene\n" }),
        serde_json::json!({ "from": "scene\r" }),
        serde_json::json!({ "from": "\u{00A0}scene" }),
        serde_json::json!({ "from": "viewport\u{200B}" }),
        serde_json::json!({ "from": "\u{FEFF}scene" }),
    ] {
        assert!(
            handle_camera_tool_call(
                "camera_snap",
                &bad,
                &scene,
                &mut viewport_cam,
                &mut scene_cam
            )
            .is_err(),
            "expected camera_snap to reject {bad}"
        );
    }
}

#[test]
fn wt3_live_gui_and_mcp_walkthrough_capsule_sync_multifloor_and_isolation() {
    use std::io::{Read as _, Write as _};

    let base = std::env::temp_dir().join(format!("tessel_wt3_live_gui_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let default_exports = base.join("exports");
    let ws_bg_dir = base.join("ws_bg");
    std::fs::create_dir_all(&default_exports).unwrap();
    std::fs::create_dir_all(&ws_bg_dir).unwrap();

    let mut studio = StudioState::default();
    studio.dialogs.export_dialog.output_dir = default_exports.clone();
    studio.settings.allowed_export_dir = default_exports.clone();
    studio.settings.workspaces.clear();
    let ws_bg = studio.settings.add_workspace(ws_bg_dir).unwrap();

    // Build a 2-floor + stair + doorway Poly scene on the active tab.
    let (mut scene, mut history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    scene.environment.show_grid = false;
    let mut add_box = |name: &str, size: [f32; 3], pos: [f32; 3]| -> tessel_core::NodeId {
        let created = tessel_ai::translator::execute_tool_call(
            "mesh_create_primitive",
            &serde_json::json!({
                "name": name,
                "kind": "cube",
                "size": size,
                "position": pos,
                "anchor": "bottom"
            }),
            &mut scene,
            &mut history,
            &default_exports,
        )
        .unwrap();
        tessel_core::NodeId(created["node_id"].as_u64().unwrap())
    };

    let floor1_id = add_box("Floor1", [16.0, 0.2, 16.0], [0.0, -0.2, 0.0]);
    let _door_l = add_box("DoorLeft", [2.0, 2.8, 0.3], [-1.7, 0.0, 1.5]);
    let _door_r = add_box("DoorRight", [2.0, 2.8, 0.3], [1.7, 0.0, 1.5]);
    let _door_lintel = add_box("DoorLintel", [1.4, 0.6, 0.3], [0.0, 2.2, 1.5]);
    for step in 1..=4 {
        let top_y = (step as f32) * 0.25;
        let z_c = -0.3 - ((step - 1) as f32) * 0.65;
        add_box(&format!("Step_{step}"), [2.4, top_y, 0.70], [0.0, 0.0, z_c]);
    }
    let floor2_id = add_box("Floor2", [8.0, 0.2, 4.5], [0.0, 0.80, -4.8]);
    let wall_blocker_id = add_box("EndWall", [4.0, 3.0, 0.4], [0.0, 1.0, -6.5]);

    studio.replace_scene(scene, history, true);

    let handle = LiveMcpServerHandle::start_with_token(0, "tsl_wt3_live_test".into()).unwrap();
    let port = handle.port;
    let token = handle.token.clone();
    studio.mcp.server = Some(handle);

    let send_http = |studio: &mut StudioState,
                     header_ws: Option<&str>,
                     body: serde_json::Value|
     -> (serde_json::Value, bool) {
        let addr = format!("127.0.0.1:{port}");
        let tok = token.clone();
        let hdr_ws = header_ws.map(str::to_string);
        let body_str = body.to_string();
        let client = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(&addr).unwrap();
            let ws_line = hdr_ws
                .map(|id| format!("X-Tessel-Workspace-Id: {id}\r\n"))
                .unwrap_or_default();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok}\r\n{ws_line}Content-Length: {}\r\n\r\n{body_str}",
                body_str.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });

        let mut any_redraw = false;
        for _ in 0..200 {
            let poll_out = studio.poll_live_mcp(Instant::now(), (640, 480), 1.0, |job| match job {
                McpRenderJob::OffscreenRender {
                    req_id,
                    tool_name,
                    reply_tx,
                    ..
                } => {
                    let content = match tool_name.as_str() {
                        "viewport_screenshot" => serde_json::json!([
                            { "type": "text", "text": "viewport 320x240 PNG" },
                            { "type": "image", "data": "QUFB", "mimeType": "image/png" }
                        ]),
                        "viewport_screenshot_grid" => serde_json::json!([
                            { "type": "text", "text": "contact sheet PNG" },
                            { "type": "image", "data": "QkJC", "mimeType": "image/png" }
                        ]),
                        _ => serde_json::json!([{ "type": "text", "text": "{\"ok\":true}" }]),
                    };
                    let _ = reply_tx.send(Some(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": { "content": content, "isError": false }
                    })));
                }
                other => other.reply_error(tessel_ai::AiError::RendererUnavailable(
                    "mock unused".into(),
                )),
            });
            any_redraw |= poll_out.request_redraw;
            if client.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let raw = client.join().unwrap();
        let body_part = raw.split("\r\n\r\n").nth(1).unwrap();
        (serde_json::from_str(body_part).unwrap(), any_redraw)
    };

    let parse_tool = |resp: &serde_json::Value| -> (bool, serde_json::Value) {
        let is_err = resp["result"]["isError"].as_bool().unwrap();
        let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
        (is_err, serde_json::from_str(txt).unwrap())
    };

    // 1) Enable View Renderer + SpawnCharacterHelper via Live HTTP MCP -> syncs GUI WalkthroughState.
    let (vr_resp, vr_redraw) = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "viewport",
                "arguments": {
                    "action": "set_view_renderer",
                    "active": true,
                    "helper": "spawn_character_helper"
                }
            }
        }),
    );
    assert!(!parse_tool(&vr_resp).0);
    assert!(vr_redraw);
    assert!(studio.tabs.active().scene.view_renderer.active);
    assert!(studio.walkthrough.character.is_some());
    assert!(studio.interaction.free_view);

    let rev_locked = studio.tabs.active().scene.revision;
    let undo_locked = studio.tabs.active().history.undo_len();

    // 2) MCP walkthrough_teleport updates live GUI capsule, custom config, and camera yaw/pitch.
    let (tp_resp, tp_redraw) = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "viewport",
                "arguments": {
                    "action": "walkthrough_teleport",
                    "position": [0.0, 0.0, 3.2],
                    "yaw_deg": 0.0,
                    "pitch_deg": -10.0,
                    "snap_to_ground": true,
                    "capsule_radius_m": 0.28,
                    "capsule_height_m": 1.80,
                    "step_up_height_m": 0.35
                }
            }
        }),
    );
    let (tp_err, tp_val) = parse_tool(&tp_resp);
    assert!(!tp_err, "teleport failed: {tp_val}");
    assert!(tp_redraw);
    assert_eq!(tp_val["standing_on_node_id"], floor1_id.0);
    let gui_ch = studio
        .walkthrough
        .character
        .expect("live GUI capsule must be synced after MCP teleport");
    assert!((gui_ch.feet_position.z - 3.2).abs() < 0.05);
    assert!((gui_ch.config.radius - 0.28).abs() < 1e-3);
    assert!((gui_ch.config.height - 1.80).abs() < 1e-3);
    assert_eq!(
        studio.walkthrough.character_preset,
        ui::view_renderer_bar::WalkthroughCharacterPreset::Custom
    );
    assert!((studio.tabs.active().camera_3d.pitch.to_degrees() - (-10.0)).abs() < 0.2);

    // 3) MCP walkthrough_move with include_screenshot=true preserves image block through render_hook
    //    and advances live GUI capsule through the doorway.
    let (mv_resp, mv_redraw) = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "viewport",
                "arguments": {
                    "action": "walkthrough_move",
                    "forward_m": 2.4,
                    "include_screenshot": true
                }
            }
        }),
    );
    let (mv_err, mv_val) = parse_tool(&mv_resp);
    assert!(!mv_err, "move failed: {mv_val}");
    assert!(mv_redraw);
    assert_eq!(mv_val["was_blocked"], false);
    assert_eq!(mv_val["screenshot_captured"], true);
    let mv_blocks = mv_resp["result"]["content"].as_array().unwrap();
    assert_eq!(mv_blocks.len(), 2);
    assert_eq!(mv_blocks[1]["type"], "image");
    assert_eq!(mv_blocks[1]["data"], "QUFB");
    let gui_after_mv = studio.walkthrough.character.unwrap();
    assert!(
        (gui_after_mv.feet_position.z - mv_val["end_position"][2].as_f64().unwrap() as f32).abs()
            < 1e-3
    );

    // 4) MCP walkthrough_follow_path climbs 4 stairs to Floor2 and returns contact sheet image.
    let (path_resp, _) = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "viewport",
                "arguments": {
                    "action": "walkthrough_follow_path",
                    "waypoints": [[0.0, 1.0, -4.2], [0.0, 1.0, -7.2]],
                    "include_contact_sheet": true
                }
            }
        }),
    );
    let (path_err, path_val) = parse_tool(&path_resp);
    assert!(!path_err, "follow_path failed: {path_val}");
    assert_eq!(path_val["segments"][0]["passed"], true);
    assert_eq!(path_val["segments"][1]["passed"], false);
    assert_eq!(
        path_val["segments"][1]["blocking_node_id"],
        wall_blocker_id.0
    );
    assert_eq!(path_val["standing_on_node_id"], floor2_id.0);
    assert_eq!(path_val["contact_sheet_captured"], true);
    assert_eq!(path_resp["result"]["content"].as_array().unwrap().len(), 2);
    assert_eq!(path_resp["result"]["content"][1]["data"], "QkJC");
    let gui_on_floor2 = studio.walkthrough.character.unwrap();
    assert!(gui_on_floor2.feet_position.y >= 0.95);
    assert_eq!(gui_on_floor2.standing_on_node_id, Some(floor2_id));

    // 5) GUI-side movement & pitch update immediately surface in MCP get_walkthrough_state
    //    and tessel://scene/summary.
    {
        let tab = studio.tabs.active_mut();
        tab.camera_3d.pitch = 12.0_f32.to_radians();
        studio.walkthrough.bvh.sync(&tab.scene);
        let ch = studio.walkthrough.character.as_mut().unwrap();
        ch.feet_position.x = 1.25;
        ch.yaw = 0.5;
    }
    let (st_resp, _) = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "viewport",
                "arguments": { "action": "get_walkthrough_state" }
            }
        }),
    );
    let (st_err, st_val) = parse_tool(&st_resp);
    assert!(!st_err);
    assert!((st_val["position"][0].as_f64().unwrap() - 1.25).abs() < 1e-3);
    assert!((st_val["pitch_deg"].as_f64().unwrap() - 12.0).abs() < 0.2);

    let (sum_resp, _) = send_http(
        &mut studio,
        None,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "resources/read",
            "params": { "uri": "tessel://scene/summary" }
        }),
    );
    let sum_json: serde_json::Value =
        serde_json::from_str(sum_resp["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert!((sum_json["walkthrough"]["position"][0].as_f64().unwrap() - 1.25).abs() < 1e-3);
    assert_eq!(sum_json["walkthrough"]["standing_on_node_id"], floor2_id.0);

    // 6) Background workspace tab walkthrough teleport MUST NOT clobber active GUI capsule.
    let active_pos_before_bg = studio.walkthrough.character.unwrap().feet_position;
    let (bg_resp, _) = send_http(
        &mut studio,
        Some(&ws_bg.id),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "viewport",
                "arguments": {
                    "action": "walkthrough_teleport",
                    "position": [99.0, 0.0, 99.0],
                    "snap_to_ground": false
                }
            }
        }),
    );
    assert!(!parse_tool(&bg_resp).0);
    assert_eq!(
        studio.walkthrough.character.unwrap().feet_position,
        active_pos_before_bg
    );

    // 7) Tab switching saves & restores active tab walkthrough capsule cleanly.
    let main_tab_id = studio.tabs.active_id();
    let other_tab_id = studio
        .tabs
        .tabs()
        .iter()
        .find(|t| t.tab_id != main_tab_id)
        .unwrap()
        .tab_id;
    assert!(studio.switch_to_tab(other_tab_id, None));
    assert!(studio.walkthrough.character.is_none());
    assert!(studio.switch_to_tab(main_tab_id, None));
    let restored_ch = studio
        .walkthrough
        .character
        .expect("switching back to View Renderer tab must restore walkthrough capsule");
    assert!((restored_ch.feet_position - active_pos_before_bg).length() < 1e-4);

    // Scene revision and history remained strictly untouched during all walkthrough operations.
    assert_eq!(studio.tabs.active().scene.revision, rev_locked);
    assert_eq!(studio.tabs.active().history.undo_len(), undo_locked);

    let _ = std::fs::remove_dir_all(&base);
}
