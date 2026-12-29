use super::*;
use tessel_core::{BoneId, NodeId, PaletteIndex};

#[test]
fn ai_tools_pose_and_keyframe_character_rig() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_bone_pose",
        &json!({ "bone_id": 4, "rotation_deg": [0.0, 0.0, 45.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "Wave",
            "duration_secs": 1.0,
            "bone_id": 4,
            "time_secs": 0.5,
            "rotation_deg": [0.0, 0.0, 90.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let rig = scene.character_rig.as_ref().unwrap();
    assert_eq!(rig.animations.len(), 3);
    assert_eq!(rig.animations[2].name, "Wave");
    assert_eq!(rig.animations[2].keyframe_times(Some(BoneId(4))), vec![0.5]);
}

#[test]
fn ai_tool_mesh_import_loads_exported_obj_and_glb() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_ai_mesh_import_test");
    let _ = std::fs::create_dir_all(&dir);

    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "project_export",
        &json!({ "filename": "cube_test.glb", "format": "glb" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let res = execute_tool_call(
        "mesh_import",
        &json!({ "filename": "cube_test.glb", "name": "Imported Cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["faces"], 12);
    assert_eq!(scene.lowpoly_meshes.len(), 2);

    let imported_id = res["node_id"].as_u64().unwrap();
    let del = execute_tool_call(
        "scene_delete_node",
        &json!({ "node_id": imported_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(del["ok"], true);
    assert_eq!(scene.lowpoly_meshes.len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ai_tools_set_node_transform_and_primitive_position() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({
            "kind": "cube",
            "size": 1.0,
            "position": [1.5, 2.0, -0.5],
            "scale": [0.5, 2.0, 0.5]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = NodeId(created["node_id"].as_u64().unwrap());
    let node = scene.nodes.get(&node_id).unwrap();
    assert_eq!(node.transform.translation, glam::Vec3::new(1.5, 2.0, -0.5));
    assert_eq!(node.transform.scale, glam::Vec3::new(0.5, 2.0, 0.5));

    execute_tool_call(
        "set_node_transform",
        &json!({
            "node_id": node_id.0,
            "position": [-2.0, 0.5, 1.0],
            "rotation_deg": [0.0, 90.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let updated = scene.nodes.get(&node_id).unwrap();
    assert_eq!(
        updated.transform.translation,
        glam::Vec3::new(-2.0, 0.5, 1.0)
    );
    assert_eq!(updated.transform.scale, glam::Vec3::new(0.5, 2.0, 0.5));
    let summary = scene_summary_json(&scene);
    assert_eq!(summary["nodes"][0]["position"], json!([-2.0, 0.5, 1.0]));

    // Verify palette_set_color, mesh_inspect, mesh_inset_face, mesh_extrude_face, scene_inspect
    let pal_res = execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 12, "name": "CamoOlive", "hex": "#4B5320" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pal_res["palette_index"], 12);

    let minspect = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": node_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(minspect["face_count"], 6);

    let inset = execute_tool_call(
        "mesh_inset_face",
        &json!({ "node_id": node_id.0, "face_id": 0, "factor": 0.25 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inset["total_faces"], 10);

    let extrude = execute_tool_call(
        "mesh_extrude_face",
        &json!({ "node_id": node_id.0, "face_id": 0, "distance": 0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(extrude["total_faces"], 14);

    let sinspect =
        execute_tool_call("scene_inspect", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert_eq!(sinspect["ok"], true);
    assert_eq!(
        sinspect["export_dir"],
        crate::translator::canonical_export_dir_string(&dir)
    );

    let beveled = execute_tool_call(
        "mesh_bevel",
        &json!({ "node_id": node_id.0, "amount": 0.15 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(beveled["ok"], true);

    let sphere = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "sphere", "size": 1.0, "position": [0.0, 2.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sphere["ok"], true);
    let sphere_id = sphere["node_id"].as_u64().unwrap();

    let parented = execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": sphere_id, "parent_node_id": node_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(parented["parent_node_id"], node_id.0);

    let strap = execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "name": "ShoulderStrap",
            "points": [[0.0, 0.2, 0.0], [0.2, 0.6, 0.2], [0.0, 1.0, 0.0]],
            "radius": 0.08,
            "flatness": 0.25
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(strap["ok"], true);
    let strap_id = strap["node_id"].as_u64().unwrap();

    let dec = execute_tool_call(
        "mesh_decimate",
        &json!({ "node_id": strap_id, "ratio": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(dec["ok"], true);

    let bone = execute_tool_call(
        "character_add_bone",
        &json!({ "name": "FlapHinge", "position": [0.0, 1.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bone["bone_id"], 0);

    let bind = execute_tool_call(
        "character_bind_node",
        &json!({ "node_id": strap_id, "bone_id": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bind["bone_id"], 0);

    let light = execute_tool_call(
        "scene_set_lighting",
        &json!({ "azimuth_deg": 45.0, "elevation_deg": 60.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(light["ok"], true);
}

#[test]
fn ai_tools_move_vertices_set_vertex_and_face_uvs() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    let before_v0 = mesh.vertices[0];
    let before_v1 = mesh.vertices[1];

    let moved = execute_tool_call(
        "mesh_move_vertices",
        &json!({ "node_id": node_id, "vertex_ids": [0], "delta": [0.25, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(moved["ok"], true);
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert!((mesh.vertices[0].x - (before_v0.x + 0.25)).abs() < 1e-6);
    assert_eq!(mesh.vertices[1], before_v1);

    let placed = execute_tool_call(
        "mesh_set_vertex",
        &json!({ "node_id": node_id, "vertex_id": 1, "position": [0.1, 0.2, 0.3] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(placed["ok"], true);
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert_eq!(mesh.vertices[1], glam::Vec3::new(0.1, 0.2, 0.3));

    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let unwrapped = execute_tool_call(
        "mesh_set_face_uvs",
        &json!({ "node_id": node_id, "face_id": 0, "uvs": uvs }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(unwrapped["ok"], true);
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert_eq!(mesh.faces[0].uvs, uvs);

    // Rejected inputs surface as errors, not silent no-ops.
    assert!(execute_tool_call(
        "mesh_move_vertices",
        &json!({ "node_id": node_id, "vertex_ids": [], "delta": [0.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "mesh_set_face_uvs",
        &json!({ "node_id": node_id, "face_id": 0, "uvs": [[0.0, 0.0]] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // Undo restores the mesh snapshot taken before the last command.
    history.undo(&mut scene).unwrap();
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert!(mesh.faces[0].uvs.is_empty());
}

#[test]
fn ai_tool_set_keyframe_stores_trs() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let res = execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "Bounce",
            "duration_secs": 2.0,
            "bone_id": 1,
            "time_secs": 0.5,
            "rotation_deg": [0.0, 0.0, 45.0],
            "translation": [0.0, 0.1, 0.0],
            "scale": [1.0, 1.0, 2.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    // f32 JSON round-trip is approximate: compare with tolerance.
    let got_t: Vec<f32> = serde_json::from_value(res["translation"].clone()).unwrap();
    let got_s: Vec<f32> = serde_json::from_value(res["scale"].clone()).unwrap();
    for (got, want) in got_t.iter().zip([0.0f32, 0.1, 0.0]) {
        assert!((got - want).abs() < 1e-6);
    }
    for (got, want) in got_s.iter().zip([1.0f32, 1.0, 2.0]) {
        assert!((got - want).abs() < 1e-6);
    }

    let rig = scene.character_rig.as_ref().unwrap();
    let clip = rig.animations.iter().find(|c| c.name == "Bounce").unwrap();
    let ch = clip
        .channels
        .iter()
        .find(|c| c.bone_id == BoneId(1))
        .unwrap();
    assert_eq!(ch.keyframes.len(), 1);
    assert_eq!(ch.keyframes[0].translation, glam::Vec3::new(0.0, 0.1, 0.0));
    assert_eq!(ch.keyframes[0].scale, glam::Vec3::new(1.0, 1.0, 2.0));

    // Rotation-only callers keep working with TRS defaults.
    execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "Bounce",
            "bone_id": 1,
            "time_secs": 1.0,
            "rotation_deg": [0.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let clip = rig.animations.iter().find(|c| c.name == "Bounce").unwrap();
    let ch = clip
        .channels
        .iter()
        .find(|c| c.bone_id == BoneId(1))
        .unwrap();
    assert_eq!(ch.keyframes.len(), 2);

    // Malformed TRS arrays are rejected, not stored.
    assert!(execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "Bounce",
            "bone_id": 1,
            "time_secs": 1.5,
            "rotation_deg": [0.0, 0.0, 0.0],
            "translation": [0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
}

#[test]
fn ai_tool_camera_calls_need_live_viewport() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // Headless dispatch has no camera: every camera_* tool must fail
    // closed with a clear message instead of misrouting to UnknownTool.
    for (name, args) in [
        ("camera_get", json!({})),
        (
            "camera_set_pose",
            json!({ "yaw_deg": 45.0, "pitch_deg": 20.0 }),
        ),
        ("camera_look_at", json!({ "target": [0.0, 0.5, 0.0] })),
        ("camera_zoom", json!({ "factor": 0.5 })),
        ("camera_orbit", json!({ "dx": 10.0, "dy": 0.0 })),
        ("camera_pan", json!({ "dx": 10.0, "dy": 0.0 })),
        ("camera_reset", json!({})),
        ("camera_preset", json!({ "name": "front" })),
        ("camera_snap", json!({ "from": "scene" })),
    ] {
        let err = execute_tool_call(name, &args, &mut scene, &mut history, &dir)
            .expect_err("camera tools must fail without a live viewport");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("live GUI viewport"),
            "unexpected error for {name}: {msg}"
        );
    }
}

#[test]
fn ai_tool_solve_ik_reaches_target() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // Straight 3-bone leg: hip(0,1,0) -> knee(0,0.5,0) -> ankle(0,0,0).
    for (name, parent, pos) in [
        ("Hip", None, [0.0, 1.0, 0.0]),
        ("Knee", Some(0), [0.0, -0.5, 0.0]),
        ("Ankle", Some(1), [0.0, -0.5, 0.0]),
    ] {
        let mut args = serde_json::Map::new();
        args.insert("name".into(), json!(name));
        args.insert("position".into(), json!(pos));
        if let Some(pid) = parent {
            args.insert("parent_bone_id".into(), json!(pid));
        }
        execute_tool_call(
            "character_add_bone",
            &Value::Object(args),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
    }

    let solved = execute_tool_call(
        "character_solve_ik",
        &json!({
            "root_bone_id": 0,
            "mid_bone_id": 1,
            "end_bone_id": 2,
            "target": [0.0, 0.5, 0.5]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(solved["ok"], true);
    let reached: Vec<f32> = serde_json::from_value(solved["reached"].clone()).unwrap();
    let target = glam::Vec3::new(0.0, 0.5, 0.5);
    assert!(
        (glam::Vec3::from_array([reached[0], reached[1], reached[2]]) - target).length() < 1e-3,
        "reached {reached:?}"
    );

    // Undo restores the straight pose.
    history.undo(&mut scene).unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let world = rig.world_pose_matrices();
    let ankle = world
        .get(&BoneId(2))
        .unwrap()
        .transform_point3(glam::Vec3::ZERO);
    assert!((ankle - glam::Vec3::new(0.0, 0.0, 0.0)).length() < 1e-5);

    // Non-linked triple is rejected, not solved.
    assert!(execute_tool_call(
        "character_solve_ik",
        &json!({
            "root_bone_id": 0,
            "mid_bone_id": 2,
            "end_bone_id": 1,
            "target": [0.0, 0.5, 0.5]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
}

#[test]
fn ai_tool_vertex_weights_paint_and_clear() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();

    let painted = execute_tool_call(
        "mesh_set_vertex_weights",
        &json!({ "node_id": node_id, "vertex_ids": [0, 1], "joints": [2, 0, 0, 0], "weights": [3.0, 1.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(painted["ok"], true);
    assert_eq!(painted["painted"], 2);
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert!((mesh.skin_weights[&0].weights[0] - 0.75).abs() < 1e-6);

    let inspect = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inspect["manual_weights"], 2);

    // Undo restores the unpainted mesh.
    history.undo(&mut scene).unwrap();
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert!(mesh.skin_weights.is_empty());

    // Re-paint then clear one vertex.
    execute_tool_call(
        "mesh_set_vertex_weights",
        &json!({ "node_id": node_id, "vertex_ids": [0, 1], "joints": [2, 0, 0, 0], "weights": [1.0, 0.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_clear_vertex_weights",
        &json!({ "node_id": node_id, "vertex_ids": [0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert_eq!(mesh.skin_weights.len(), 1);

    // Rejected inputs: empty ids, short quads, negative weights.
    for bad in [
        json!({ "node_id": node_id, "vertex_ids": [], "joints": [0, 0, 0, 0], "weights": [1.0, 0.0, 0.0, 0.0] }),
        json!({ "node_id": node_id, "vertex_ids": [0], "joints": [0, 0, 0], "weights": [1.0, 0.0, 0.0, 0.0] }),
        json!({ "node_id": node_id, "vertex_ids": [0], "joints": [0, 0, 0, 0], "weights": [-1.0, 1.0, 0.0, 0.0] }),
    ] {
        assert!(execute_tool_call(
            "mesh_set_vertex_weights",
            &bad,
            &mut scene,
            &mut history,
            &dir
        )
        .is_err());
    }
}

#[test]
fn ai_tool_rig_introspection_and_small_batch() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // No rig yet: returns clean empty read-only response (#12).
    let empty_listed = execute_tool_call(
        "character_list_bones",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(empty_listed["ok"], json!(true));
    assert_eq!(empty_listed["has_rig"], json!(false));
    assert_eq!(empty_listed["count"], json!(0));
    assert_eq!(empty_listed["bone_count"], json!(0));
    assert_eq!(empty_listed["bones"], json!([]));

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // List bones: 7-bone biped with parents.
    let listed = execute_tool_call(
        "character_list_bones",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(listed["bone_count"], 7);
    assert_eq!(listed["bones"][1]["name"], "Torso");
    assert_eq!(listed["bones"][1]["parent_bone_id"], 0);
    assert!(listed["coordinate_space"].as_str().is_some());
    let torso_local = listed["bones"][1]["local_rest_position"]
        .as_array()
        .unwrap();
    let torso_world = listed["bones"][1]["world_rest_position"]
        .as_array()
        .unwrap();
    assert_eq!(torso_local.len(), 3);
    assert_eq!(torso_world.len(), 3);
    let head_world_y = listed["bones"][2]["world_rest_position"][1]
        .as_f64()
        .unwrap();
    let head_local_y = listed["bones"][2]["local_rest_position"][1]
        .as_f64()
        .unwrap();
    assert!(head_world_y > head_local_y);

    // Inspect the Idle clip (index 0): Torso channel has 3 keys.
    let insp = execute_tool_call(
        "character_inspect_clip",
        &json!({ "clip_name": "Idle" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(insp["name"], "Idle");
    assert!(insp["is_active"].as_bool().unwrap());
    let torso_ch = insp["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["bone_id"] == 1)
        .unwrap();
    assert_eq!(torso_ch["keyframes"].as_array().unwrap().len(), 3);

    // Sample the pose halfway: torso lifted by half the breathing offset.
    let sampled = execute_tool_call(
        "character_sample_pose",
        &json!({ "clip_name": "Idle", "time_secs": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let torso = sampled["bones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bone_id"] == 1)
        .unwrap();
    assert!((torso["world_position"][1].as_f64().unwrap() - 1.115).abs() < 1e-3);

    // Switch active clip to Walk, then remove a keyframe off it.
    execute_tool_call(
        "character_set_active_clip",
        &json!({ "clip_name": "Walk" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    assert_eq!(rig.animations[rig.active_animation].name, "Walk");
    let left_arm_keys = |scene: &SceneState| {
        scene.character_rig.as_ref().unwrap().animations[1]
            .channels
            .iter()
            .find(|c| c.bone_id == BoneId(3))
            .map(|c| c.keyframes.len())
            .unwrap_or(0)
    };
    assert_eq!(left_arm_keys(&scene), 3);
    execute_tool_call(
        "character_remove_keyframe",
        &json!({ "clip_index": 1, "bone_id": 3, "time_secs": 0.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(left_arm_keys(&scene), 2);

    // Duplicate a low-poly node: cube -> copy with offset + inherited name.
    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();
    let dup = execute_tool_call(
        "scene_duplicate_node",
        &json!({ "node_id": node_id, "name": "Twin" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_ne!(dup["node_id"], node_id);
    let twin = scene
        .lowpoly_meshes
        .get(&NodeId(dup["node_id"].as_u64().unwrap()))
        .unwrap();
    assert_eq!(twin.vertices.len(), 8);
    // Undo drops the copy.
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes.len(), 1);

    // Visibility toggle with undo.
    execute_tool_call(
        "scene_set_node_visibility",
        &json!({ "node_id": node_id, "visible": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(!scene.nodes.get(&NodeId(node_id)).unwrap().visible);
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.get(&NodeId(node_id)).unwrap().visible);

    // Clear texture round-trips through undo.
    execute_tool_call(
        "mesh_fill_texture",
        &json!({ "node_id": node_id, "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene
        .lowpoly_meshes
        .get(&NodeId(node_id))
        .unwrap()
        .texture
        .is_some());
    execute_tool_call(
        "mesh_clear_texture",
        &json!({ "node_id": node_id, "target": "color" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene
        .lowpoly_meshes
        .get(&NodeId(node_id))
        .unwrap()
        .texture
        .is_none());
    history.undo(&mut scene).unwrap();
    assert!(scene
        .lowpoly_meshes
        .get(&NodeId(node_id))
        .unwrap()
        .texture
        .is_some());
    assert!(execute_tool_call(
        "mesh_clear_texture",
        &json!({ "node_id": node_id, "target": "bogus" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // Remove one clip, then one leaf bone (RightArm has no children;
    // removing Torso would drop the body chain).
    let clips_before = scene.character_rig.as_ref().unwrap().animations.len();
    execute_tool_call(
        "character_remove_clip",
        &json!({ "clip_name": "Idle" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations.len(),
        clips_before - 1
    );
    let removed = execute_tool_call(
        "character_remove_bone",
        &json!({ "bone_id": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(removed["removed_bones"], 1);
    let listed = execute_tool_call(
        "character_list_bones",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(listed["bone_count"], 6);
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .all(|b| b.name != "RightArm"));
    // Unknown bone / clip fail cleanly.
    assert!(execute_tool_call(
        "character_remove_bone",
        &json!({ "bone_id": 99 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "character_remove_clip",
        &json!({ "clip_name": "Nope" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
}

#[test]
fn ai_tool_morph_delta_and_clear() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();

    let added = execute_tool_call(
        "mesh_morph_delta",
        &json!({ "node_id": node_id, "name": "Smile", "vertex_ids": [0], "delta": [0.0, 0.1, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(added["ok"], true);
    assert_eq!(added["morph"], "Smile");

    let inspect = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inspect["morphs"], json!(["Smile"]));

    // Undo drops the morph; re-add then clear by name.
    history.undo(&mut scene).unwrap();
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert!(mesh.morphs.is_empty());
    execute_tool_call(
        "mesh_morph_delta",
        &json!({ "node_id": node_id, "name": "Smile", "vertex_ids": [0], "delta": [0.0, 0.1, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_morph_clear",
        &json!({ "node_id": node_id, "name": "Smile" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let mesh = scene.lowpoly_meshes.get(&NodeId(node_id)).unwrap();
    assert!(mesh.morphs.is_empty());

    // Rejected inputs: empty name, empty ids, short delta.
    for bad in [
        json!({ "node_id": node_id, "name": "", "vertex_ids": [0], "delta": [0.0, 0.0, 0.0] }),
        json!({ "node_id": node_id, "name": "X", "vertex_ids": [], "delta": [0.0, 0.0, 0.0] }),
        json!({ "node_id": node_id, "name": "X", "vertex_ids": [0], "delta": [0.0, 0.0] }),
    ] {
        assert!(
            execute_tool_call("mesh_morph_delta", &bad, &mut scene, &mut history, &dir).is_err()
        );
    }
}

#[test]
fn ai_tool_morph_weight_keyframes() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();
    execute_tool_call(
        "mesh_morph_delta",
        &json!({ "node_id": node_id, "name": "Smile", "vertex_ids": [0], "delta": [0.0, 0.1, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let set = execute_tool_call(
        "character_set_morph_weight",
        &json!({ "clip_name": "Talk", "node_id": node_id, "target": "Smile", "time_secs": 0.5, "weight": 0.75 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(set["ok"], true);
    let clip_index = set["clip_index"].as_u64().unwrap() as usize;
    let rig = scene.character_rig.as_ref().unwrap();
    let clip = rig.animations.iter().find(|c| c.name == "Talk").unwrap();
    assert_eq!(clip.morph_tracks.len(), 1);
    assert_eq!(clip.morph_tracks[0].keys.len(), 1);

    let removed = execute_tool_call(
        "character_remove_morph_weight",
        &json!({ "clip_index": clip_index, "node_id": node_id, "target": "Smile", "time_secs": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(removed["ok"], true);
    let rig = scene.character_rig.as_ref().unwrap();
    let clip = rig.animations.iter().find(|c| c.name == "Talk").unwrap();
    assert!(clip.morph_tracks.is_empty());

    // Unknown clip index is rejected.
    assert!(execute_tool_call(
        "character_remove_morph_weight",
        &json!({ "clip_index": 99, "node_id": node_id, "target": "Smile", "time_secs": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
}

#[test]
fn ai_tool_list_vertices_paginates_cube_corners() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();

    let first = execute_tool_call(
        "mesh_list_vertices",
        &json!({ "node_id": node_id, "offset": 0, "limit": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(first["vertex_count"], 8);
    assert_eq!(first["vertices"].as_array().unwrap().len(), 4);
    assert_eq!(first["vertices"][0]["vertex_id"], 0);
    assert_eq!(first["vertices"][0]["position"], json!([-0.5, 0.0, 0.5]));

    let rest = execute_tool_call(
        "mesh_list_vertices",
        &json!({ "node_id": node_id, "offset": 6, "limit": 64 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(rest["vertices"].as_array().unwrap().len(), 2);
    assert_eq!(rest["vertices"][1]["vertex_id"], 7);

    assert!(execute_tool_call(
        "mesh_list_vertices",
        &json!({ "node_id": 9999 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
}

#[test]
fn lowpoly_1to1_modeling_and_humanoid_rig_tools_roundtrip_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. mesh_create_raw with per-face materials
    let raw = execute_tool_call(
        "mesh_create_raw",
        &json!({
            "name": "CustomVisor",
            "vertices": [
                [-0.1, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.2, 0.0], [-0.1, 0.2, 0.0]
            ],
            "faces": [
                { "vertices": [0, 1, 2, 3], "palette_index": 2 }
            ],
            "smooth": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let raw_id = raw["node_id"].as_u64().unwrap();
    assert_eq!(raw["vertices"], 4);
    assert_eq!(raw["faces"], 1);

    // 2. mesh_set_vertices (batch) & mesh_set_face_material
    let batch = execute_tool_call(
        "mesh_set_vertices",
        &json!({
            "node_id": raw_id,
            "updates": [
                { "vertex_id": 2, "position": [0.12, 0.22, 0.02] },
                { "vertex_id": 3, "position": [-0.12, 0.22, 0.02] }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(batch["updated"], 2);

    let mat = execute_tool_call(
        "mesh_set_face_material",
        &json!({ "node_id": raw_id, "face_ids": [0], "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mat["palette_index"], 5);

    // 3. mesh_taper, mesh_bend, mesh_mirror, mesh_set_origin
    execute_tool_call(
        "mesh_taper",
        &json!({ "node_id": raw_id, "axis": "y", "start_scale": 0.8, "end_scale": 1.1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_bend",
        &json!({ "node_id": raw_id, "bend_axis": "x", "curve_axis": "z", "angle_deg": 35.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let mir = execute_tool_call(
        "mesh_mirror",
        &json!({ "node_id": raw_id, "axis": "x", "merge_original": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mir["faces"], 2);
    execute_tool_call(
        "mesh_set_origin",
        &json!({ "node_id": raw_id, "mode": "center" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 4. Thin primitive (size 0.015m) is NOT clamped to 0.1m anymore!
    let thin = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Tie", "kind": "cube", "size": 0.015, "palette_index": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(thin["clamped"], false);
    let thin_id = thin["node_id"].as_u64().unwrap();

    // 5. mesh_join merges thin into raw_id and deletes thin_id; undo restores both
    let joined = execute_tool_call(
        "mesh_join",
        &json!({ "target_node_id": raw_id, "source_node_ids": [thin_id] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(joined["faces"], 8);
    assert!(!scene.nodes.contains_key(&NodeId(thin_id)));
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.contains_key(&NodeId(thin_id)));

    // 6. Humanoid 19-bone rig (Left=+X, Right=-X) + character_set_bone_rest_position
    let rig = execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(rig["bones"], 19);
    let bones = execute_tool_call(
        "character_list_bones",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let left_shoulder = bones["bones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "LeftShoulder")
        .unwrap();
    assert!(left_shoulder["rest_position"][0].as_f64().unwrap() > 0.0);

    execute_tool_call(
        "character_set_bone_rest_position",
        &json!({ "bone_id": 4, "position": [0.0, 0.15, 0.01] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(
        (scene.character_rig.as_ref().unwrap().bones[4]
            .rest_local
            .translation
            .y
            - 0.15)
            .abs()
            < 1e-5
    );
}

#[test]
fn audit_p1_input_validation_and_transaction_undo_revision() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. i64 wrapping bypass in parse_ivec3 must be rejected (4_294_967_296 wraps to 0 as i32)
    assert!(execute_tool_call(
        "voxel_fill_box",
        &json!({ "min": [4_294_967_296_i64, 0, 0], "max": [1, 1, 1], "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 2. Oversized ellipsoid fails fast before allocating edits
    assert!(matches!(
        execute_tool_call(
            "voxel_fill_ellipsoid",
            &json!({ "center": [0, 0, 0], "radii": [200.0, 200.0, 200.0], "palette_index": 4 }),
            &mut scene,
            &mut history,
            &dir,
        ),
        Err(AiError::BatchLimitExceeded)
    ));

    // 3. Out-of-range rgb in palette_set_color is rejected (no silent unwrap_or(0))
    assert!(execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 9, "rgb": [300, 10, 10] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 4. Undo of a Transaction bumps scene.revision and sets dirty_viewport
    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Box", "kind": "cube", "size": 1.0, "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let nid = created["node_id"].as_u64().unwrap();
    execute_tool_call(
        "mesh_set_origin",
        &json!({ "node_id": nid, "mode": "center" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    scene.dirty_viewport = false;
    let rev_before = scene.revision;
    history.undo(&mut scene).unwrap();
    assert!(scene.revision > rev_before);
    assert!(scene.dirty_viewport);
}

#[test]
fn texture_paint_line_rect_uv_project_and_local_face_subdivide_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Torso", "kind": "cube", "size": 1.0, "palette_index": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let nid = created["node_id"].as_u64().unwrap();

    // Project cylindrical UVs
    let proj = execute_tool_call(
        "mesh_project_uvs",
        &json!({ "node_id": nid, "mode": "cylindrical" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(proj["faces_projected"], 6);
    assert_eq!(scene.lowpoly_meshes[&NodeId(nid)].faces[0].uvs.len(), 4);

    // Paint line & rect on RGBA texture + undo
    execute_tool_call(
        "mesh_paint_line",
        &json!({
            "node_id": nid,
            "uv_start": [0.1, 0.2],
            "uv_end": [0.9, 0.2],
            "width_px": 6.0,
            "palette_index": 1
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_paint_rect",
        &json!({
            "node_id": nid,
            "uv_min": [0.4, 0.4],
            "uv_max": [0.6, 0.6],
            "palette_index": 5
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene.lowpoly_meshes[&NodeId(nid)].texture.is_some());

    // Local face subdivision: 6 faces -> 1 quad replaced by 4 quads = 9 faces
    let sub = execute_tool_call(
        "mesh_subdivide_face",
        &json!({ "node_id": nid, "face_id": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sub["faces"], 9);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&NodeId(nid)].faces.len(), 6);

    // Apply transform bakes world offset + scale into vertices so mirror_x works across world X=0
    execute_tool_call(
        "scene_set_node_transform",
        &json!({ "node_id": nid, "position": [0.3, 0.0, 0.0], "scale": [0.1, 0.1, 0.1] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_apply_transform",
        &json!({ "node_id": nid }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        scene.nodes[&NodeId(nid)].transform,
        tessel_core::Transform::default()
    );
    execute_tool_call(
        "mesh_mirror",
        &json!({ "node_id": nid, "axis": "x", "merge_original": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let (lo, hi) = scene.lowpoly_meshes[&NodeId(nid)].bounds();
    assert!((lo.x + 0.35).abs() < 1e-4);
    assert!((hi.x - 0.35).abs() < 1e-4);
}

#[test]
fn mcp_project_save_open_and_node_bone_mask_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_mcp_proj_io_test");
    let _ = std::fs::remove_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Legs", "kind": "cube", "size": 0.4, "palette_index": 7, "position": [-0.15, 0.7, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let nid = created["node_id"].as_u64().unwrap();
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Restrict Legs node to Root(0) + leg bones (13..=18) so hanging RightHand(12) never pulls hip
    execute_tool_call(
        "character_set_node_bone_mask",
        &json!({ "node_id": nid, "bone_ids": [0, 13, 14, 15, 16, 17, 18] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let inspected = execute_tool_call(
        "character_inspect_weights",
        &json!({ "node_id": nid, "point": [-0.25, 0.85, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    for inf in inspected["influences"].as_array().unwrap() {
        let j = inf["joint_index"].as_u64().unwrap();
        assert!(
            j == 0 || (13..=18).contains(&j),
            "unexpected arm bone influence {j} on masked legs node"
        );
    }

    // Save .tessel atomically inside allowed_export_dir
    let saved = execute_tool_call(
        "project_save",
        &json!({ "filename": "hero_checkpoint.tessel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(saved["file_size_bytes"].as_u64().unwrap() > 0);

    // Path traversal must be denied on both save and open
    assert!(execute_tool_call(
        "project_save",
        &json!({ "filename": "../escape.tessel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "project_open",
        &json!({ "filename": "../escape.tessel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // Load into a fresh SceneState and verify rig + bone mask survived round-trip
    let mut fresh_scene = SceneState::new();
    let mut fresh_history = HistoryStack::new();
    let opened = execute_tool_call(
        "project_open",
        &json!({ "filename": "hero_checkpoint.tessel" }),
        &mut fresh_scene,
        &mut fresh_history,
        &dir,
    )
    .unwrap();
    assert_eq!(opened["has_character_rig"], true);
    assert!(fresh_scene
        .character_rig
        .as_ref()
        .unwrap()
        .node_bone_masks
        .contains_key(&NodeId(nid)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mcp_v18_animation_scrub_pose_reset_rename_and_clear_roundtrip() {
    let dir = std::env::temp_dir();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. scene_clear removes all nodes atomically and is undoable
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "StarterA", "kind": "cube", "size": 0.5, "palette_index": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "StarterB", "kind": "sphere", "size": 0.5, "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let before = scene.nodes.len();
    assert_eq!(before, 2);
    let cleared =
        execute_tool_call("scene_clear", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert_eq!(cleared["removed_nodes"], before);
    assert!(scene.nodes.is_empty());
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes.len(), before);

    // 2. scene_rename_node renames cleanly + undo
    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "TempPart", "kind": "cube", "size": 0.5, "palette_index": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let nid = created["node_id"].as_u64().unwrap();
    execute_tool_call(
        "scene_rename_node",
        &json!({ "node_id": nid, "name": "PUBG_Helmet" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(scene.nodes[&NodeId(nid)].name, "PUBG_Helmet");
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes[&NodeId(nid)].name, "TempPart");

    // 3. character_set_playback_time scrubs Walk clip live + character_reset_pose resets
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "Walk", "time_secs": 0.25 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    assert_eq!(rig.active_animation, 1);
    assert!(
        rig.bone(BoneId(13))
            .unwrap()
            .pose_local
            .rotation
            .angle_between(glam::Quat::IDENTITY)
            > 0.1
    );

    execute_tool_call(
        "character_reset_pose",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    assert!(
        rig.bone(BoneId(13))
            .unwrap()
            .pose_local
            .rotation
            .angle_between(glam::Quat::IDENTITY)
            < 1e-5
    );
}

#[test]
fn mcp_v19_batch_atomic_rollback_weld_and_flip_normals() {
    let dir = std::env::temp_dir();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Atomic scene_batch succeeds and returns per-call results (explicitly opting out of
    //    default mirror seam-welding here so step 2 can exercise standalone mesh_weld_vertices).
    let ok = execute_tool_call(
        "scene_batch",
        &json!({
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "Half", "kind": "cube", "size": 1.0, "palette_index": 4, "position": [0.5, 0.0, 0.0] } },
                { "name": "mesh_apply_transform", "arguments": {} },
                { "name": "mesh_mirror", "arguments": { "axis": "x", "merge_original": true, "weld_seam": false, "remove_internal_faces": false } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ok["count"], 3);
    let nid = ok["results"][0]["node_id"].as_u64().unwrap();
    assert_eq!(scene.lowpoly_meshes[&NodeId(nid)].vertices.len(), 16);

    // 2. mesh_weld_vertices collapses the 4 duplicated center-seam vertices at X=0 (16 -> 12)
    let welded = execute_tool_call(
        "mesh_weld_vertices",
        &json!({ "node_id": nid, "tolerance": 0.001 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(welded["removed"], 4);
    assert_eq!(welded["vertices_after"], 12);

    // 3. mesh_flip_normals reverses face 0 winding
    let orig_f0 = scene.lowpoly_meshes[&NodeId(nid)].faces[0].vertices.clone();
    execute_tool_call(
        "mesh_flip_normals",
        &json!({ "node_id": nid, "face_ids": [0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let mut expected = orig_f0;
    expected.reverse();
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(nid)].faces[0].vertices,
        expected
    );

    // 4. Failed scene_batch rolls back completely (scene node count unchanged!)
    let count_before = scene.nodes.len();
    let failed = execute_tool_call(
        "scene_batch",
        &json!({
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "WillRollback", "kind": "cube", "size": 1.0, "palette_index": 2 } },
                { "name": "scene_delete_node", "arguments": { "node_id": 999999 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(failed.is_err());
    assert_eq!(scene.nodes.len(), count_before);
}

#[test]
fn v27_mcp_friction_fixes_ik_morph_and_glb_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_v27_mcp_roundtrip");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. scene_set_mode accepts "Low-Poly" (matching scene_inspect output)
    let mode_res = execute_tool_call(
        "scene_set_mode",
        &json!({ "mode": "Low-Poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mode_res["active_mode"], "Low-Poly");

    // 2. mesh_create_primitive accepts non-uniform size [sx, sy, sz]
    let prim = execute_tool_call(
        "mesh_create_primitive",
        &json!({
            "name": "Torso",
            "kind": "cube",
            "size": [0.42, 0.56, 0.24],
            "palette_index": 2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = prim["node_id"].as_u64().unwrap();
    let (lo, hi) = scene.lowpoly_meshes[&tessel_core::NodeId(node_id)].bounds();
    assert!(((hi.x - lo.x) - 0.42).abs() < 1e-4 && ((hi.y - lo.y) - 0.56).abs() < 1e-4);

    // 3. Apply humanoid rig & verify character_solve_ik moves arm bones
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let upper = rig
        .bones
        .iter()
        .find(|b| b.name == "RightUpperArm")
        .unwrap()
        .id
        .0;
    let mid = rig
        .bones
        .iter()
        .find(|b| b.name == "RightForearm")
        .unwrap()
        .id
        .0;
    let end = rig
        .bones
        .iter()
        .find(|b| b.name == "RightHand")
        .unwrap()
        .id
        .0;
    let before_rot = rig
        .bone(tessel_core::BoneId(upper))
        .unwrap()
        .pose_local
        .rotation;
    execute_tool_call(
        "character_solve_ik",
        &json!({
            "root_bone_id": upper,
            "mid_bone_id": mid,
            "end_bone_id": end,
            "target": [-0.35, 1.35, 0.45],
            "pole": [-0.5, 1.1, -0.3]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let after_rot = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bone(tessel_core::BoneId(upper))
        .unwrap()
        .pose_local
        .rotation;
    assert!(before_rot.angle_between(after_rot) > 1e-3);

    // 4. Verify morph target creation & weight application
    execute_tool_call(
        "mesh_morph_delta",
        &json!({
            "node_id": node_id,
            "name": "Breathe",
            "vertex_ids": [0, 1],
            "delta": [0.0, 0.04, 0.02]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let morph_res = execute_tool_call(
        "character_set_morph_weight",
        &json!({
            "clip_name": "Idle",
            "node_id": node_id,
            "target": "Breathe",
            "time_secs": 0.5,
            "weight": 0.75
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(morph_res["ok"], true);
    let idle = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "Idle")
        .unwrap();
    assert!(idle
        .morph_tracks
        .iter()
        .any(|t| t.target == "Breathe" && !t.keys.is_empty()));

    // 5. Export .glb (using absolute path inside exports dir) & round-trip parse it
    let abs_out = dir.join("v27_character.glb");
    let exp = execute_tool_call(
        "project_export",
        &json!({
            "format": "glb",
            "filename": abs_out.to_string_lossy(),
            "preset": "godot4"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(exp["file_size_bytes"].as_u64().unwrap() > 0);
    assert!(exp["triangles"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&abs_out).unwrap();
    let parsed =
        tessel_io::import_glb_bytes(&bytes, tessel_core::PaletteIndex::new(1).unwrap()).unwrap();
    assert!(!parsed.vertices.is_empty());
    assert!(!parsed.faces.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mesh_create_lathe_builds_helmet_dome_and_visor() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let dome = execute_tool_call(
        "mesh_create_lathe",
        &json!({
            "name": "AltynDome",
            "profile": [[0.14, 0.0], [0.15, 0.08], [0.11, 0.16], [0.0, 0.19]],
            "segments": 16,
            "angle_deg": 360.0,
            "cap_ends": true,
            "palette_index": 3,
            "position": [0.0, 1.55, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(dome["ok"], true);
    assert_eq!(dome["vertices"], 49);
    assert_eq!(dome["faces"], 49);

    let visor = execute_tool_call(
        "mesh_create_lathe",
        &json!({
            "name": "AltynVisor",
            "profile": [[0.155, 0.0], [0.155, 0.10]],
            "segments": 8,
            "angle_deg": 160.0,
            "palette_index": 5
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(visor["ok"], true);
    assert_eq!(visor["faces"], 8);
}

#[test]
fn v29_ik_end_rotation_snapshot_keyframe_and_morph_bounds() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let upper = rig
        .bones
        .iter()
        .find(|b| b.name == "RightUpperArm")
        .unwrap()
        .id
        .0;
    let mid = rig
        .bones
        .iter()
        .find(|b| b.name == "RightForearm")
        .unwrap()
        .id
        .0;
    let end = rig
        .bones
        .iter()
        .find(|b| b.name == "RightHand")
        .unwrap()
        .id
        .0;

    // 1. Solve IK with pole direction + end_rotation_deg and inspect returned rotations_deg
    let ik = execute_tool_call(
        "character_solve_ik",
        &json!({
            "root_bone_id": upper,
            "mid_bone_id": mid,
            "end_bone_id": end,
            "target": [-0.25, 1.30, 0.40],
            "pole_vector": [0.0, -1.0, -1.0],
            "end_rotation_deg": [0.0, 20.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(ik["rotations_deg"]["root"].is_array());
    assert!((ik["rotations_deg"]["end"][1].as_f64().unwrap() - 20.0).abs() < 1e-2);

    // 2. Snapshot solved pose directly into a new clip keyframe
    let snap = execute_tool_call(
        "character_snapshot_pose_to_keyframe",
        &json!({
            "clip_name": "AimClip",
            "duration_secs": 1.0,
            "time_secs": 0.5,
            "bone_ids": [upper, mid, end]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(snap["ok"], true);
    assert_eq!(snap["keyframed_bones"], 3);
    let aim_clip = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "AimClip")
        .unwrap();
    assert_eq!(aim_clip.channels.len(), 3);

    // 3. Spatial bounding-box morph target selection (without manual vertex_ids)
    let mesh_res = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Head", "kind": "cube", "size": 1.0, "palette_index": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = mesh_res["node_id"].as_u64().unwrap();
    let morph = execute_tool_call(
        "mesh_morph_delta",
        &json!({
            "node_id": node_id,
            "name": "RaiseTop",
            "bounds_min": [-1.0, 0.5, -1.0],
            "bounds_max": [1.0, 1.5, 1.0],
            "delta": [0.0, 0.2, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(morph["ok"], true);
    assert_eq!(morph["affected_vertices"], 4);
}

#[test]
fn v30_extruded_polygon_and_ik_world_end_rotation() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. Create necktie silhouette via mesh_create_extruded_polygon
    let tie = execute_tool_call(
        "mesh_create_extruded_polygon",
        &json!({
            "name": "Necktie",
            "points": [[-0.03, 0.0], [0.03, 0.0], [0.045, -0.32], [0.0, -0.38], [-0.045, -0.32]],
            "depth": 0.015,
            "palette_index": 1,
            "position": [0.0, 1.42, 0.12]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tie["ok"], true);
    assert_eq!(tie["vertices"], 10);
    assert_eq!(tie["faces"], 11); // 3 front tris + 3 back tris + 5 side quads

    // 2. IK with pole_target (world point) + end_world_rotation_deg (world-space aim)
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let upper = rig
        .bones
        .iter()
        .find(|b| b.name == "RightUpperArm")
        .unwrap()
        .id;
    let mid = rig
        .bones
        .iter()
        .find(|b| b.name == "RightForearm")
        .unwrap()
        .id;
    let end = rig.bones.iter().find(|b| b.name == "RightHand").unwrap().id;

    execute_tool_call(
        "character_solve_ik",
        &json!({
            "root_bone_id": upper.0,
            "mid_bone_id": mid.0,
            "end_bone_id": end.0,
            "target": [-0.18, 1.25, 0.35],
            "pole_target": [-0.35, 0.90, -0.15],
            "end_world_rotation_deg": [0.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let end_world_mat = scene.character_rig.as_ref().unwrap().world_pose_matrices()[&end];
    let end_world_rot = glam::Quat::from_mat4(&end_world_mat).normalize();
    assert!(
        end_world_rot.angle_between(glam::Quat::IDENTITY) < 1e-2,
        "end_bone_id world rotation should match identity [0,0,0] regardless of forearm IK"
    );
}

#[test]
fn v32_loft_mesh_and_multi_character_subrig_append() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. Create tapered torso via mesh_create_loft
    let loft = execute_tool_call(
        "mesh_create_loft",
        &json!({
            "name": "TaperedTorso",
            "sections": [
                [[0.0, 0.0, 0.2], [0.25, 0.0, 0.0], [0.0, 0.0, -0.2], [-0.25, 0.0, 0.0]],
                [[0.0, 0.5, 0.16], [0.20, 0.5, 0.0], [0.0, 0.5, -0.16], [-0.20, 0.5, 0.0]]
            ],
            "cap_ends": true,
            "palette_index": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(loft["ok"], true);
    assert_eq!(loft["vertices"], 8);
    assert_eq!(loft["faces"], 6);

    // 2. Apply P1 humanoid rig, then append P2 humanoid sub-rig at z=2.0 facing -Z (yaw 180)
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({
            "preset": "humanoid",
            "append": true,
            "prefix": "P2_",
            "offset": [0.0, 0.0, 2.0],
            "yaw_deg": 180.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(p2["ok"], true);
    assert_eq!(p2["bones_added"], 19);
    assert_eq!(p2["bone_ids"]["P2_Root"], 19);
    assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 38);
}

#[test]
fn v33_scene_batch_chains_prior_results_and_bakes_vector_size() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let batch = execute_tool_call(
        "scene_batch",
        &json!({
            "calls": [
                {
                    "name": "mesh_create_primitive",
                    "arguments": {
                        "name": "Helmet",
                        "kind": "cube",
                        "size": [0.3, 0.2, 0.25],
                        "palette_index": 3
                    }
                },
                {
                    "name": "character_apply_biped_rig",
                    "arguments": { "preset": "humanoid" }
                },
                {
                    "name": "character_bind_node",
                    "arguments": {
                        "node_id": "$0.node_id",
                        "bone_id": 4
                    }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(batch["ok"], true);
    assert_eq!(batch["count"], 3);
    let helmet_id = batch["results"][0]["node_id"].as_u64().unwrap();
    let actual_sz = batch["results"][0]["actual_size"].as_array().unwrap();
    assert!((actual_sz[0].as_f64().unwrap() - 0.3).abs() < 1e-5);
    assert!((actual_sz[1].as_f64().unwrap() - 0.2).abs() < 1e-5);
    assert!((actual_sz[2].as_f64().unwrap() - 0.25).abs() < 1e-5);
    let (lo, hi) = scene.lowpoly_meshes[&tessel_core::NodeId(helmet_id)].bounds();
    assert!(((hi.x - lo.x) - 0.3).abs() < 1e-4);
    assert!(((hi.y - lo.y) - 0.2).abs() < 1e-4);
    assert!(((hi.z - lo.z) - 0.25).abs() < 1e-4);
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .bindings
        .iter()
        .any(|b| b.node_id == tessel_core::NodeId(helmet_id) && b.bone_id == BoneId(4)));
}

#[test]
fn v34_closes_all_gaps_v2_items() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 2.2 & 2.3: Append P2 humanoid facing -Z (yaw 180) with default clips remapped
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({
            "preset": "humanoid",
            "append": true,
            "prefix": "P2_",
            "offset": [0.0, 0.0, 2.0],
            "yaw_deg": 180.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2_root = p2["bone_ids"]["P2_Root"].as_u64().unwrap() as u32;
    let p2_left_thigh = p2["bone_ids"]["P2_LeftThigh"].as_u64().unwrap() as u32;

    // Walk clip now animates P2's LeftThigh automatically (#2.2)
    let walk = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "Walk")
        .unwrap();
    assert!(walk
        .channels
        .iter()
        .any(|c| c.bone_id == BoneId(p2_left_thigh)));

    // P2_Root carries yaw=180 rest rotation (#2.3) so child local axes are character-local
    let p2_root_bone = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bone(BoneId(p2_root))
        .unwrap();
    assert!(
        p2_root_bone
            .rest_local
            .rotation
            .angle_between(glam::Quat::from_rotation_y(std::f32::consts::PI))
            < 1e-4
    );

    // 2.5: Pose supports translation + snapshot preserves translation delta
    execute_tool_call(
        "character_set_bone_pose",
        &json!({
            "bone_id": p2_root,
            "translation": [0.25, -0.1, 0.0],
            "rotation_deg": [0.0, 15.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_snapshot_pose_to_keyframe",
        &json!({
            "clip_name": "Dodge",
            "duration_secs": 1.0,
            "time_secs": 0.4,
            "bone_ids": [p2_root]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let dodge = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "Dodge")
        .unwrap();
    let kf = dodge.sample_bone(BoneId(p2_root), 0.4).unwrap();
    assert!((kf.translation.x - 0.25).abs() < 1e-4);
    assert!((kf.translation.y - (-0.1)).abs() < 1e-4);

    // 2.4: Per-node visibility keyframes toggle live visibility on playback scrub
    let flash = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "MuzzleFlash", "kind": "sphere", "size": 0.08, "palette_index": 6 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let flash_id = flash["node_id"].as_u64().unwrap();
    execute_tool_call(
        "character_set_visibility_keyframe",
        &json!({ "clip_name": "Dodge", "node_id": flash_id, "time_secs": 0.0, "visible": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_visibility_keyframe",
        &json!({ "clip_name": "Dodge", "node_id": flash_id, "time_secs": 0.3, "visible": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_visibility_keyframe",
        &json!({ "clip_name": "Dodge", "node_id": flash_id, "time_secs": 0.5, "visible": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "Dodge", "time_secs": 0.1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(!scene.character_rig.as_ref().unwrap().node_visibility[&NodeId(flash_id)]);
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "Dodge", "time_secs": 0.35 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene.character_rig.as_ref().unwrap().node_visibility[&NodeId(flash_id)]);
}

#[test]
fn v36_clip_layers_interpolation_and_floor_clamp() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({
            "preset": "humanoid",
            "append": true,
            "prefix": "P2_",
            "offset": [0.0, 0.0, 2.0],
            "yaw_deg": 180.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2_root = p2["bone_ids"]["P2_Root"].as_u64().unwrap() as u32;

    // 1. Step & ease_in_out keyframe interpolation on ShotFall clip
    execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "ShotFall",
            "duration_secs": 1.0,
            "bone_id": p2_root,
            "time_secs": 0.0,
            "rotation_deg": [0.0, 0.0, 0.0],
            "interpolation": "step"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "ShotFall",
            "bone_id": p2_root,
            "time_secs": 0.5,
            "rotation_deg": [-85.0, 0.0, 0.0],
            "interpolation": "ease_out"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let shot = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "ShotFall")
        .unwrap();
    // Step interpolation holds 0° until t=0.5s
    let mid_kf = shot.sample_bone(BoneId(p2_root), 0.25).unwrap();
    assert!(mid_kf.rotation.angle_between(glam::Quat::IDENTITY) < 1e-4);

    // 2. Simultaneous per-character clip layers: P1 Walk + P2 ShotFall
    execute_tool_call(
        "character_set_clip_layer",
        &json!({ "clip_name": "ShotFall", "bone_prefix": "P2_" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "Walk", "time_secs": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let p2_bone = rig.bone(BoneId(p2_root)).unwrap();
    let p2_delta = p2_bone.rest_local.rotation.inverse() * p2_bone.pose_local.rotation;
    assert!(p2_delta.angle_between(glam::Quat::IDENTITY) > 1.0);

    // 3. Floor clamp shifts P2_Root Y so lowest joint sits flush on y = 0.0
    let clamp = execute_tool_call(
        "character_clamp_to_floor",
        &json!({ "floor_y": 0.0, "bone_prefix": "P2_" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(clamp["ok"], true);
    let mats = scene.character_rig.as_ref().unwrap().world_pose_matrices();
    let min_y = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .filter(|b| b.name.starts_with("P2_"))
        .map(|b| mats[&b.id].transform_point3(glam::Vec3::ZERO).y)
        .fold(f32::INFINITY, f32::min);
    assert!(
        min_y.abs() < 1e-3,
        "min_y after floor clamp should be ~0, got {min_y}"
    );
}

#[test]
fn v39_snapshot_interpolation_bake_clip_layers_and_subframe_floor_clamp() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "HeroBody", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({
            "preset": "starter",
            "append": true,
            "prefix": "P2_",
            "offset": [0.0, 0.0, 2.0],
            "yaw_deg": 180.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let p2_root = p2["bone_ids"]["P2_Root"].as_u64().unwrap() as u32;

    // 1. character_snapshot_pose_to_keyframe with interpolation: "ease_out"
    execute_tool_call(
        "character_set_bone_pose",
        &json!({ "bone_id": p2_root, "rotation_deg": [-86.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_snapshot_pose_to_keyframe",
        &json!({
            "clip_name": "FallArc",
            "duration_secs": 1.0,
            "time_secs": 0.0,
            "bone_ids": [p2_root],
            "interpolation": "ease_out"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    // Reset root to upright at t=0 and fallen at t=1.0
    execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "FallArc",
            "bone_id": p2_root,
            "time_secs": 0.0,
            "rotation_deg": [0.0, 0.0, 0.0],
            "interpolation": "ease_out"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "FallArc",
            "bone_id": p2_root,
            "time_secs": 1.0,
            "rotation_deg": [-86.0, 0.0, 0.0],
            "interpolation": "linear"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let fall_clip = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "FallArc")
        .unwrap();
    let ch = fall_clip
        .channels
        .iter()
        .find(|c| c.bone_id == BoneId(p2_root))
        .unwrap();
    assert_eq!(
        ch.keyframes[0].interpolation,
        tessel_core::KeyframeInterpolation::EaseOut
    );

    // 2. Sub-frame floor clamp keeps P2 flush on y=0.0 even at mid-arc t=0.5s
    let clamped = execute_tool_call(
        "character_clamp_clip_to_floor",
        &json!({ "clip_name": "FallArc", "bone_prefix": "P2_", "floor_y": 0.0, "fps": 20 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(clamped["ok"], true);
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "FallArc", "time_secs": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let mats = scene.character_rig.as_ref().unwrap().world_pose_matrices();
    let mid_min_y = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .filter(|b| b.name.starts_with("P2_"))
        .map(|b| mats[&b.id].transform_point3(glam::Vec3::ZERO).y)
        .fold(f32::INFINITY, f32::min);
    assert!(
        mid_min_y.abs() < 0.02,
        "mid-arc min_y after sub-frame floor clamp should be ~0, got {mid_min_y}"
    );

    // 3. Bake multi-character clip_layers into 1 standalone clip ready for .glb
    execute_tool_call(
        "character_set_clip_layer",
        &json!({ "clip_name": "Walk", "bone_prefix": "" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_clip_layer",
        &json!({ "clip_name": "FallArc", "bone_prefix": "P2_" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let baked = execute_tool_call(
        "character_bake_clip_layers",
        &json!({ "name": "CombinedBattle", "fps": 12, "floor_y": 0.0, "clear_layers": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(baked["ok"], true);
    assert_eq!(baked["name"], "CombinedBattle");
    assert!(baked["channels"].as_u64().unwrap() >= 14);
    assert!(scene.character_rig.as_ref().unwrap().clip_layers.is_empty());

    // Verify .glb export includes the baked clip cleanly
    execute_tool_call(
        "scene_set_mode",
        &json!({ "mode": "character" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let (glb, _) = tessel_io::export_glb_bytes(&scene, tessel_io::ExportPreset::Godot4).unwrap();
    assert!(glb.starts_with(b"glTF"));
    let json_len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
    let glb_json = std::str::from_utf8(&glb[20..20 + json_len]).unwrap();
    assert!(glb_json.contains("\"CombinedBattle\""));
}

#[test]
fn v40_dynamic_parent_switch_weapon_drop_and_glb_export() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    execute_tool_call(
        "scene_set_mode",
        &json!({ "mode": "character" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rifle = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Rifle", "kind": "cube", "size": [0.1, 0.1, 0.8] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rifle_id = rifle["node_id"].as_u64().unwrap();
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let right_arm = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .find(|b| b.name == "RightArm")
        .unwrap()
        .id
        .0 as u64;

    // Hold rifle in RightArm at t=0.0, detach & drop to floor at t=0.5 -> t=1.0
    execute_tool_call(
        "character_set_parent_switch_keyframe",
        &json!({
            "clip_name": "WeaponDrop",
            "duration_secs": 1.0,
            "node_id": rifle_id,
            "time_secs": 0.0,
            "bone_id": right_arm
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_parent_switch_keyframe",
        &json!({
            "clip_name": "WeaponDrop",
            "node_id": rifle_id,
            "time_secs": 0.5,
            "bone_id": null,
            "position": [0.5, 0.8, 0.3],
            "rotation_deg": [0.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_parent_switch_keyframe",
        &json!({
            "clip_name": "WeaponDrop",
            "node_id": rifle_id,
            "time_secs": 1.0,
            "bone_id": null,
            "position": [0.8, 0.05, 0.6],
            "rotation_deg": [0.0, 45.0, 90.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // At t=0.25 rifle is still attached to RightArm
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "WeaponDrop", "time_secs": 0.25 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let ov_hold = scene
        .character_rig
        .as_ref()
        .unwrap()
        .node_parent_overrides
        .get(&NodeId(rifle_id))
        .copied()
        .unwrap();
    assert_eq!(ov_hold.bone_id, Some(BoneId(right_arm as u32)));

    // At t=0.75 rifle is detached and interpolated halfway along drop arc
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "WeaponDrop", "time_secs": 0.75 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let ov_drop = scene
        .character_rig
        .as_ref()
        .unwrap()
        .node_parent_overrides
        .get(&NodeId(rifle_id))
        .copied()
        .unwrap();
    assert_eq!(ov_drop.bone_id, None);
    assert!((ov_drop.position.x - 0.65).abs() < 1e-3);
    assert!((ov_drop.position.y - 0.425).abs() < 1e-3);

    // Export .glb includes WeaponDrop animation with translation + rotation channels
    let (glb, _) = tessel_io::export_glb_bytes(&scene, tessel_io::ExportPreset::Godot4).unwrap();
    assert!(glb.starts_with(b"glTF"));
    let json_len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
    let glb_json = std::str::from_utf8(&glb[20..20 + json_len]).unwrap();
    assert!(glb_json.contains("\"WeaponDrop\""));
    assert!(glb_json.contains("\"translation\""));
    assert!(glb_json.contains("\"rotation\""));
}

#[test]
fn floor_clamp_uses_lowest_skinned_mesh_vertex_below_foot_joint() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // Create a boot mesh whose sole sits at y = -0.06 (below humanoid foot joint).
    let boot = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "LeftBoot", "kind": "cube", "size": [0.18, 0.14, 0.28] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let boot_id = boot["node_id"].as_u64().unwrap();
    execute_tool_call(
        "scene_set_node_transform",
        &json!({ "node_id": boot_id, "position": [0.11, -0.06, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. Live pose floor clamp lifts Root by +0.06 so boot sole sits at y = 0.0.
    let clamp = execute_tool_call(
        "character_clamp_to_floor",
        &json!({ "floor_y": 0.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(clamp["ok"], true);
    let min_y_before = clamp["min_y_before"].as_f64().unwrap() as f32;
    assert!(
        (min_y_before - (-0.06)).abs() < 1e-3,
        "expected skinned boot sole min_y_before = -0.06, got {min_y_before}"
    );
    let cache =
        tessel_core::SkinnedBoundsCache::from_scene(&scene, scene.character_rig.as_ref().unwrap())
            .unwrap();
    let min_y_after = cache
        .sub_skeleton_min_y(scene.character_rig.as_ref().unwrap(), "")
        .unwrap();
    assert!(
        min_y_after.abs() < 1e-3,
        "expected skinned boot sole min_y_after ~ 0.0, got {min_y_after}"
    );

    // 2. Clip floor clamp keeps skinned boot sole flush on y = 0.0 across Walk frames.
    let clip_clamp = execute_tool_call(
        "character_clamp_clip_to_floor",
        &json!({ "clip_name": "Walk", "floor_y": 0.0, "fps": 12 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(clip_clamp["ok"], true);
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "Walk", "time_secs": 0.25 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let walk_min_y = cache
        .sub_skeleton_min_y(scene.character_rig.as_ref().unwrap(), "")
        .unwrap();
    assert!(
        walk_min_y.abs() < 0.02,
        "expected clamped Walk skinned boot sole min_y ~ 0.0, got {walk_min_y}"
    );
}

#[test]
fn mcp_quick_wins_batch_schema_double_sided_duplicate_bulk_keyframes_and_playing() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. scene_batch schema maxItems is synchronized to 512
    let batch_def = crate::tools::legacy_tool_definitions()
        .into_iter()
        .find(|t| t["name"] == "scene_batch")
        .unwrap();
    assert_eq!(
        batch_def["inputSchema"]["properties"]["calls"]["maxItems"],
        512
    );

    // 2. mesh_set_material supports double_sided and exports glTF doubleSided: true
    let grass = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "GrassBlade", "kind": "plane", "size": 0.4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let grass_id = grass["node_id"].as_u64().unwrap();
    let mat_res = execute_tool_call(
        "mesh_set_material",
        &json!({ "node_id": grass_id, "double_sided": true, "roughness": 0.9 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mat_res["double_sided"], true);
    assert!(
        scene.lowpoly_meshes[&NodeId(grass_id)]
            .material
            .double_sided
    );

    // 3. scene_duplicate_node accepts position, rotation_deg, scale directly
    let dup = execute_tool_call(
        "scene_duplicate_node",
        &json!({
            "node_id": grass_id,
            "name": "GrassBlade_2",
            "position": [1.5, 0.0, -2.0],
            "rotation_deg": [0.0, 45.0, 0.0],
            "scale": [1.2, 1.5, 1.2]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let dup_id = NodeId(dup["node_id"].as_u64().unwrap());
    let dup_tr = scene.nodes[&dup_id].transform;
    assert!((dup_tr.translation - glam::Vec3::new(1.5, 0.0, -2.0)).length() < 1e-4);
    assert!((dup_tr.scale - glam::Vec3::new(1.2, 1.5, 1.2)).length() < 1e-4);

    // 4. character_set_keyframe supports bulk keyframes in 1 atomic call
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let bulk = execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "WindSway",
            "duration_secs": 2.0,
            "keyframes": [
                { "bone_id": 1, "time_secs": 0.0, "rotation_deg": [0.0, 0.0, 0.0] },
                { "bone_id": 1, "time_secs": 1.0, "rotation_deg": [0.0, 0.0, 12.0] },
                { "bone_id": 2, "time_secs": 0.0, "rotation_deg": [0.0, 0.0, 0.0] },
                { "bone_id": 2, "time_secs": 1.0, "rotation_deg": [0.0, 0.0, -8.0] }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bulk["ok"], true);
    assert_eq!(bulk["count"], 4);

    // 5. character_set_playback_time supports playing: true/false even while in Low-Poly mode
    execute_tool_call(
        "scene_set_mode",
        &json!({ "mode": "lowpoly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let play_res = execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "WindSway", "time_secs": 1.0, "playing": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(play_res["playing"], true);
    assert!(scene.character_rig.as_ref().unwrap().playing);
    let pause_res = execute_tool_call(
        "character_set_playback_time",
        &json!({ "playing": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pause_res["playing"], false);
    assert!(!scene.character_rig.as_ref().unwrap().playing);
}

#[test]
fn scene_group_and_per_node_transform_animation_without_bones_exports_valid_glb() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. Create an empty Group folder "Trees" at [2, 0, 0]
    let grp = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "Trees", "position": [2.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let grp_id = grp["node_id"].as_u64().unwrap();
    assert_eq!(
        scene.nodes[&NodeId(grp_id)].kind,
        tessel_core::NodeKind::Group
    );

    // 2. Create a Pine mesh under "Trees" and a static Rock at origin
    let pine = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Pine_1", "kind": "cone", "size": 1.0, "position": [0.5, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pine_id = pine["node_id"].as_u64().unwrap();
    execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": pine_id, "parent_node_id": grp_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rock = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Rock_Static", "kind": "cube", "size": 0.6 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rock_id = rock["node_id"].as_u64().unwrap();

    // 3. Animate the Group and Pine directly via scene_set_node_keyframe (0 bones!)
    let kf_res = execute_tool_call(
        "scene_set_node_keyframe",
        &json!({
            "clip_name": "WindBreeze",
            "duration_secs": 2.0,
            "keyframes": [
                { "node_id": grp_id, "time_secs": 0.0, "translation": [0.0, 0.0, 0.0] },
                { "node_id": grp_id, "time_secs": 1.0, "translation": [0.0, 0.5, 0.0] },
                { "node_id": pine_id, "time_secs": 0.0, "rotation_deg": [0.0, 0.0, 0.0] },
                { "node_id": pine_id, "time_secs": 1.0, "rotation_deg": [0.0, 0.0, 15.0] }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(kf_res["ok"], true);
    assert_eq!(kf_res["count"], 4);
    assert!(scene.character_rig.is_none());
    assert_eq!(scene.scene_animation.clips.len(), 1);

    // 4. Scrub to t=1.0: Pine world Y lifts by +0.5 from parent Group; Rock stays at Y=0
    execute_tool_call(
        "character_set_playback_time",
        &json!({ "clip_name": "WindBreeze", "time_secs": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pine_world = scene
        .node_world_matrix(NodeId(pine_id))
        .transform_point3(glam::Vec3::ZERO);
    assert!((pine_world.x - 2.5).abs() < 1e-3);
    assert!((pine_world.y - 0.5).abs() < 1e-3);
    let rock_world = scene
        .node_world_matrix(NodeId(rock_id))
        .transform_point3(glam::Vec3::ZERO);
    assert!(rock_world.length() < 1e-4);

    // 5. Export .glb and validate Group hierarchy + WindBreeze animation channels
    let (glb, _) = tessel_io::export_glb_bytes(&scene, tessel_io::ExportPreset::Godot4).unwrap();
    assert!(glb.starts_with(b"glTF"));
    let json_len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
    let glb_json: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let nodes = glb_json["nodes"].as_array().unwrap();
    let trees_node = nodes.iter().find(|n| n["name"] == "Trees").unwrap();
    let pine_idx = nodes.iter().position(|n| n["name"] == "Pine_1").unwrap();
    let trees_children = trees_node["children"].as_array().unwrap();
    assert!(
        trees_children
            .iter()
            .any(|c| c.as_u64() == Some(pine_idx as u64)),
        "Trees group must parent Pine_1 in glTF"
    );
    let anims = glb_json["animations"].as_array().unwrap();
    let wind = anims.iter().find(|a| a["name"] == "WindBreeze").unwrap();
    assert!(wind["channels"].as_array().unwrap().len() >= 6);
}

#[test]
fn v41_terrain_generator_and_surface_raycast_grounding_with_foot_ik() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // 1. Procedural fBm terrain with palette bands
    let island = execute_tool_call(
        "mesh_create_terrain",
        &json!({
            "name": "IslandDiorama",
            "width": 8.0,
            "depth": 8.0,
            "subdiv_x": 8,
            "subdiv_z": 8,
            "height_scale": 2.0,
            "seed": 7,
            "island_falloff": 0.6,
            "palette_bands": [2, 3, 4]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(island["ok"], true);
    assert_eq!(island["vertices"], 81);
    assert_eq!(island["triangles"], 128);

    // 2. Explicit sloped ramp terrain: y rises linearly from 0.5 at x=-2 to 2.5 at x=+2
    // (subdiv_x=2, subdiv_z=2 -> 3x3 grid; at x=0 y=1.5, at x=+0.11 y=1.555, at x=-0.11 y=1.445)
    let ramp = execute_tool_call(
        "mesh_create_terrain",
        &json!({
            "name": "SlopedRamp",
            "width": 4.0,
            "depth": 4.0,
            "subdiv_x": 2,
            "subdiv_z": 2,
            "height_scale": 1.0,
            "heights": [
                0.5, 1.5, 2.5,
                0.5, 1.5, 2.5,
                0.5, 1.5, 2.5
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let ramp_id = ramp["node_id"].as_u64().unwrap();

    // 3. Apply humanoid rig at origin and ground onto SlopedRamp with solve_foot_ik=true
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let grounded = execute_tool_call(
        "character_clamp_to_floor",
        &json!({
            "surface_node_id": ramp_id,
            "solve_foot_ik": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(grounded["ok"], true);
    let floor_y = grounded["floor_y"].as_f64().unwrap() as f32;
    assert!(
        floor_y > 1.3 && floor_y < 1.6,
        "expected character grounded onto sloped ramp near y ~ 1.445, got {floor_y}"
    );

    // Verify uphill LeftFoot (+X) was raised higher than downhill RightFoot (-X) by leg IK
    let rig = scene.character_rig.as_ref().unwrap();
    let mats = rig.world_pose_matrices();
    let lf = rig.bones.iter().find(|b| b.name == "LeftFoot").unwrap().id;
    let rf = rig.bones.iter().find(|b| b.name == "RightFoot").unwrap().id;
    let ly = mats[&lf].transform_point3(glam::Vec3::ZERO).y;
    let ry = mats[&rf].transform_point3(glam::Vec3::ZERO).y;
    assert!(
        ly > ry + 0.05,
        "expected uphill LeftFoot ({ly}) higher than downhill RightFoot ({ry}) via leg IK"
    );
}

#[test]
fn mesh_bake_maps_bakes_attaches_ao_and_exports_pngs() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_v42_bake_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Crate", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = NodeId(created["node_id"].as_u64().unwrap());

    let res = execute_tool_call(
        "mesh_bake_maps",
        &json!({
            "node_id": node_id.0,
            "maps": ["ao", "curvature", "thickness"],
            "resolution": 32,
            "samples": 8,
            "dilation_px": 2,
            "output_prefix": "crate_baked",
            "attach_ao": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["ao_attached"], true);
    assert!(res["covered_texels"].as_u64().unwrap() > 0);
    assert!(scene.lowpoly_meshes[&node_id].ao_map.is_some());
    assert!(dir.join("crate_baked_ao.png").exists());
    assert!(dir.join("crate_baked_curvature.png").exists());
    assert!(dir.join("crate_baked_thickness.png").exists());

    // Undo detaches the AO map cleanly.
    history.undo(&mut scene).unwrap();
    assert!(scene.lowpoly_meshes[&node_id].ao_map.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mesh_paint_spot_across_seams_with_camera_culling_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_v43_paint_seams_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "SeamCube", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = NodeId(created["node_id"].as_u64().unwrap());

    // Paint right on the +X (x=0.5) / +Y (y=1.0) seam edge with camera visibility culling enabled.
    let res = execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": node_id.0,
            "point": [0.5, 1.0, 0.0],
            "radius_world": 0.25,
            "across_seams": true,
            "camera_pos": [3.0, 3.0, 0.0],
            "palette_index": 5
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["across_seams"], true);
    assert_eq!(res["camera_culled"], true);

    let mesh = &scene.lowpoly_meshes[&node_id];
    let tex = mesh.texture.as_ref().expect("texture created by 3D paint");
    let (min_b, max_b) = mesh.bounds();
    let expected_color = scene
        .palette
        .get(PaletteIndex::new(5).unwrap())
        .unwrap()
        .color;
    let expected_px = [
        expected_color.r,
        expected_color.g,
        expected_color.b,
        expected_color.a,
    ];
    let sample = |uv: [f32; 2]| -> [u8; 4] {
        let px = ((uv[0].clamp(0.0, 1.0) * (tex.width - 1) as f32).round() as usize)
            .min(tex.width as usize - 1);
        let py = ((uv[1].clamp(0.0, 1.0) * (tex.height - 1) as f32).round() as usize)
            .min(tex.height as usize - 1);
        let off = (py * tex.width as usize + px) * 4;
        [
            tex.rgba[off],
            tex.rgba[off + 1],
            tex.rgba[off + 2],
            tex.rgba[off + 3],
        ]
    };
    let uv_x =
        tessel_core::box_atlas_uv(glam::Vec3::new(0.5, 0.92, 0.0), glam::Vec3::X, min_b, max_b);
    let uv_y =
        tessel_core::box_atlas_uv(glam::Vec3::new(0.42, 1.0, 0.0), glam::Vec3::Y, min_b, max_b);
    let uv_back = tessel_core::box_atlas_uv(
        glam::Vec3::new(-0.5, 0.92, 0.0),
        -glam::Vec3::X,
        min_b,
        max_b,
    );
    assert_eq!(sample(uv_x), expected_px);
    assert_eq!(sample(uv_y), expected_px);
    assert_ne!(sample(uv_back), expected_px);

    // Undo removes the newly created texture cleanly.
    history.undo(&mut scene).unwrap();
    assert!(scene.lowpoly_meshes[&node_id].texture.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mesh_fill_smart_material_generates_texture_attaches_ao_and_undoes() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_v44_smart_mat_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "WornCrate", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = NodeId(created["node_id"].as_u64().unwrap());

    let res = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({
            "node_id": node_id.0,
            "base_palette_index": 3,
            "edge_strength": 0.7,
            "cavity_strength": 0.6,
            "resolution": 32,
            "samples": 8,
            "attach_ao": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["width"], 32);
    assert_eq!(res["ao_attached"], true);
    assert!(res["covered_texels"].as_u64().unwrap() > 0);
    assert!(scene.lowpoly_meshes[&node_id].texture.is_some());
    assert!(scene.lowpoly_meshes[&node_id].ao_map.is_some());

    // Single undo reverts both texture and ao_map atomically.
    history.undo(&mut scene).unwrap();
    assert!(scene.lowpoly_meshes[&node_id].texture.is_none());
    assert!(scene.lowpoly_meshes[&node_id].ao_map.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mesh_paint_layers_non_destructive_workflow_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_v45_paint_layers_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "LayeredCube", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = NodeId(created["node_id"].as_u64().unwrap());

    // Base solid fill (palette 3), then add transparent Decal layer at 50% opacity.
    execute_tool_call(
        "mesh_fill_texture",
        &json!({ "node_id": node_id.0, "palette_index": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let added = execute_tool_call(
        "mesh_layer_add",
        &json!({ "node_id": node_id.0, "name": "Decal", "opacity": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(added["layer_count"], 2);
    let decal_id = added["layer_id"].as_u64().unwrap();

    // Paint palette 5 on the Decal layer at uv [0.5, 0.5].
    execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": node_id.0,
            "uv": [0.5, 0.5],
            "radius_px": 12.0,
            "palette_index": 5
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let base_c = scene
        .palette
        .get(PaletteIndex::new(3).unwrap())
        .unwrap()
        .color;
    let decal_c = scene
        .palette
        .get(PaletteIndex::new(5).unwrap())
        .unwrap()
        .color;
    let sample_center = |s: &SceneState| -> [u8; 4] {
        let tex = s.lowpoly_meshes[&node_id].texture.as_ref().unwrap();
        let px = (tex.width as usize) / 2;
        let py = (tex.height as usize) / 2;
        let off = (py * tex.width as usize + px) * 4;
        [
            tex.rgba[off],
            tex.rgba[off + 1],
            tex.rgba[off + 2],
            tex.rgba[off + 3],
        ]
    };

    // At 50% opacity, composited pixel is blended between base_c and decal_c.
    let blended = sample_center(&scene);
    assert_ne!(blended, [base_c.r, base_c.g, base_c.b, base_c.a]);
    assert_ne!(blended, [decal_c.r, decal_c.g, decal_c.b, decal_c.a]);

    // Hide Decal layer -> composited pixel reverts cleanly to base_c.
    execute_tool_call(
        "mesh_layer_set",
        &json!({ "node_id": node_id.0, "layer_id": decal_id, "visible": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        sample_center(&scene),
        [base_c.r, base_c.g, base_c.b, base_c.a]
    );

    // List reports both layers.
    let listed = execute_tool_call(
        "mesh_layer_list",
        &json!({ "node_id": node_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(listed["layers"].as_array().unwrap().len(), 2);

    // Delete Decal layer, then undo restores it.
    let del = execute_tool_call(
        "mesh_layer_delete",
        &json!({ "node_id": node_id.0, "layer_id": decal_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(del["layer_count"], 1);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&node_id].paint_layers.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v49_grounding_v2_multi_surface_overhang_and_foot_normal() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_v49_grounding_v2_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Sloped ramp at y ~ 0.0..1.0 + overhead bridge at y = 3.0
    let ramp = execute_tool_call(
        "mesh_create_terrain",
        &json!({
            "name": "Slope",
            "width": 4.0,
            "depth": 4.0,
            "subdiv_x": 2,
            "subdiv_z": 2,
            "heights": [0.0, 0.5, 1.0, 0.0, 0.5, 1.0, 0.0, 0.5, 1.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let ramp_id = ramp["node_id"].as_u64().unwrap();

    let bridge = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Bridge", "kind": "plane", "size": 6.0, "position": [0.0, 3.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let bridge_id = bridge["node_id"].as_u64().unwrap();

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let res = execute_tool_call(
        "character_clamp_to_floor",
        &json!({
            "surface_node_ids": [ramp_id, bridge_id],
            "solve_foot_ik": true,
            "align_foot_normal": true,
            "pelvis_tilt": true,
            "step_up_clearance": 1.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["align_foot_normal"], true);
    let floor_y = res["floor_y"].as_f64().unwrap() as f32;
    // Must land on the lower sloped ramp (~0.45), NOT snap onto the y=3.0 bridge!
    assert!(
        floor_y < 1.2,
        "character under y=3.0 bridge must stay on lower ramp, got {floor_y}"
    );
    // LeftFoot rotation should be tilted to align with the sloped normal.
    let rig = scene.character_rig.as_ref().unwrap();
    let lf = rig.bones.iter().find(|b| b.name == "LeftFoot").unwrap();
    assert!(
        lf.pose_local.rotation.angle_between(glam::Quat::IDENTITY) > 0.05,
        "expected LeftFoot tilted to match slope normal"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v5_1_to_v5_3_mcp_tools_chain_ik_stepped_npr_and_shading_mode() {
    let dir = std::env::temp_dir().join("tessel_v5_1_to_5_3_mcp_test");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // v5.2: vertex colors, crease edges, topology validator, alpha_mode + unlit
    let cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "InkCube", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = cube["node_id"].as_u64().unwrap();

    let vc = execute_tool_call(
        "mesh_set_vertex_colors",
        &json!({ "node_id": node_id, "fill": [0.7, 0.5, 0.9, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(vc["ok"], true);
    assert!(vc["updated_vertices"].as_u64().unwrap() >= 8);

    let ce = execute_tool_call(
        "mesh_set_crease_edges",
        &json!({ "node_id": node_id, "edges": [[0, 1], [1, 2]] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ce["crease_edge_count"], 2);

    let mat = execute_tool_call(
        "mesh_set_material",
        &json!({
            "node_id": node_id,
            "alpha_mode": "mask",
            "alpha_cutoff": 0.4,
            "unlit": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mat["unlit"], true);

    let topo = execute_tool_call(
        "mesh_validate_topology",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(topo["report"]["is_clean"], true);

    // v5.3: viewport_set_shading_mode
    let mode = execute_tool_call(
        "viewport_set_shading_mode",
        &json!({ "mode": "npr_sumie" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mode["ok"], true);
    assert_eq!(
        scene.shading_mode,
        tessel_core::ViewportShadingMode::NprSumie
    );

    // v5.1: chain IK + stepped FPS
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let chain = execute_tool_call(
        "character_solve_chain_ik",
        &json!({
            "bone_ids": [0, 1, 2, 3],
            "target": [0.2, 1.5, 0.3],
            "max_iterations": 16
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(chain["ok"], true);

    let stepped = execute_tool_call(
        "character_set_clip_stepped_fps",
        &json!({ "clip_name": "Idle", "stepped_fps": 12.0, "bake_stepped": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(stepped["ok"], true);
    assert_eq!(stepped["baked"], true);

    // Audit regressions:
    // 1. mesh_set_material updates alpha_cutoff without resending alpha_mode
    let mat2 = execute_tool_call(
        "mesh_set_material",
        &json!({ "node_id": node_id, "alpha_cutoff": 0.72 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mat2["alpha_mode"]["mask"]["cutoff"], 0.72_f32 as f64);

    // 2. SetMeshVertexColors is atomic on error (no partial mutation)
    let before_vc = scene.lowpoly_meshes[&tessel_core::NodeId(node_id)]
        .vertex_colors
        .clone();
    assert!(execute_tool_call(
        "mesh_set_vertex_colors",
        &json!({
            "node_id": node_id,
            "updates": [
                { "vertex_id": 0, "rgba": [0.1, 0.2, 0.3, 1.0] },
                { "vertex_id": 9999, "rgba": [1.0, 1.0, 1.0, 1.0] }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert_eq!(
        scene.lowpoly_meshes[&tessel_core::NodeId(node_id)].vertex_colors,
        before_vc
    );

    // 3. cubic_bezier rejects malformed bezier array
    assert!(execute_tool_call(
        "character_set_keyframe",
        &json!({
            "clip_name": "Idle",
            "bone_id": 1,
            "time_secs": 0.5,
            "rotation_deg": [10.0, 0.0, 0.0],
            "interpolation": "cubic_bezier",
            "bezier": [0.25, 0.1]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pixel_tools_create_layer_draw_animate_and_export() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_pixel_tools_test");
    let _ = std::fs::create_dir_all(&dir);

    // 1. Create a 32x32 canvas with one transparent layer.
    let created = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "Ronin Fox", "width": 32, "height": 32 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();
    assert_eq!(created["width"].as_u64().unwrap(), 32);
    assert_eq!(created["layers"].as_array().unwrap().len(), 1);

    // 2. Oversized canvas is rejected before allocation.
    assert!(execute_tool_call(
        "pixel_create_canvas",
        &json!({ "width": tessel_core::MAX_PIXEL_CANVAS_DIM + 1, "height": 32 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 3. Add two layers (ground + scarf) on top of the base layer.
    let ground = execute_tool_call(
        "pixel_add_layer",
        &json!({ "node_id": node_id, "name": "Ground & Glow" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let scarf = execute_tool_call(
        "pixel_add_layer",
        &json!({ "node_id": node_id, "name": "Scarf & Katana" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_ne!(
        ground["layer_id"].as_u64().unwrap(),
        scarf["layer_id"].as_u64().unwrap()
    );

    // 4. Set palette + paint one pixel per layer, erase with null.
    execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 5, "hex": "#C8102E" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let drawn = execute_tool_call(
        "pixel_draw",
        &json!({
            "node_id": node_id,
            "layer_id": scarf["layer_id"],
            "pixels": [{ "x": 16, "y": 16, "palette_index": 5 }]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(drawn["pixels_painted"].as_u64().unwrap(), 1);

    // 5. Out-of-bounds pixels are rejected, nothing is painted.
    assert!(execute_tool_call(
        "pixel_draw",
        &json!({
            "node_id": node_id,
            "pixels": [{ "x": 32, "y": 0, "palette_index": 5 }]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 6. Append a frame, switch active frame, set fps, inspect.
    let framed = execute_tool_call(
        "pixel_add_frame",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(framed["frame"].as_u64().unwrap(), 1);
    execute_tool_call(
        "pixel_set_active_frame",
        &json!({ "node_id": node_id, "frame": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "pixel_set_fps",
        &json!({ "node_id": node_id, "fps": 12 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let inspected = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inspected["frame_count"].as_u64().unwrap(), 2);
    assert_eq!(inspected["fps"].as_u64().unwrap(), 12);
    assert_eq!(inspected["active_frame"].as_u64().unwrap(), 0);

    // 7. Undo restores default fps, redo reapplies it (single command bus).
    history.undo(&mut scene).unwrap();
    let after_undo = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(after_undo["fps"].as_u64().unwrap(), 8);
    history.redo(&mut scene).unwrap();
    execute_tool_call(
        "pixel_set_fps",
        &json!({ "node_id": node_id, "fps": 8 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 8. Export animated GIF + sprite sheet through the export dir.
    let gif = execute_tool_call(
        "project_export",
        &json!({ "filename": "ronin_fox.gif", "format": "gif" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(gif["file_size_bytes"].as_u64().unwrap() > 0);
    let sheet = execute_tool_call(
        "pixel_export_sprite_sheet",
        &json!({ "node_id": node_id, "filename": "ronin_fox_sheet.png" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sheet["sheet_width"].as_u64().unwrap(), 64);
    assert_eq!(sheet["sheet_height"].as_u64().unwrap(), 32);
    assert!(dir.join("ronin_fox.gif").exists());
    assert!(dir.join("ronin_fox_sheet.png").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pixel_and_voxel_mcp_parity_tools_and_non_mutating_inspect() {
    let dir = std::env::temp_dir().join("tessel_pixel_voxel_mcp_parity_test");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Empty scene: read-only inspect & convert MUST error without mutating scene!
    let rev_before = scene.revision;
    assert!(
        execute_tool_call("pixel_inspect", &json!({}), &mut scene, &mut history, &dir).is_err()
    );
    assert!(
        execute_tool_call("voxel_inspect", &json!({}), &mut scene, &mut history, &dir).is_err()
    );
    assert_eq!(scene.revision, rev_before);

    // Pixel full workflow: create, draw_line + mirror_x, draw_rect, flood_fill, set_layer, onion_skin, convert_to_voxel
    let pc = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "HeroSprite", "width": 16, "height": 16 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pid = pc["node_id"].as_u64().unwrap();
    execute_tool_call(
        "pixel_draw_line",
        &json!({ "node_id": pid, "start": [2, 2], "end": [2, 10], "palette_index": 3, "mirror_x": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "pixel_draw_rect",
        &json!({ "node_id": pid, "min": [4, 4], "max": [11, 11], "palette_index": 4, "filled": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let ff = execute_tool_call(
        "pixel_flood_fill",
        &json!({ "node_id": pid, "x": 6, "y": 6, "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(ff["pixels_filled"].as_u64().unwrap() > 0);

    execute_tool_call(
        "pixel_set_layer",
        &json!({ "node_id": pid, "layer_id": 1, "visible": true, "opacity": 0.75 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "pixel_set_onion_skin",
        &json!({ "node_id": pid, "enabled": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pinsp = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": pid }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pinsp["onion_skin"], true);
    assert_eq!(pinsp["frames"][0]["layers"][0]["opacity"], 0.75);

    let pvox = execute_tool_call(
        "pixel_convert_to_voxel",
        &json!({ "node_id": pid, "depth": 3, "name": "SpriteVoxel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(pvox["new_node_id"].as_u64().is_some());

    // Voxel full workflow: create_volume, set_voxels + mirror_x, fill_box carve (null), inspect, export+import .vox
    let vv = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "CarvedBlock" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let vid = vv["node_id"].as_u64().unwrap();
    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": vid, "min": [0, 0, 0], "max": [2, 2, 2], "palette_index": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": vid, "min": [1, 1, 1], "max": [1, 1, 1], "palette_index": null }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let sv = execute_tool_call(
        "voxel_set_voxels",
        &json!({ "node_id": vid, "voxels": [{ "x": 4, "y": 0, "z": 0, "palette_index": 6 }], "mirror_x": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sv["voxels_modified"], 2);
    let vinsp = execute_tool_call(
        "voxel_inspect",
        &json!({ "node_id": vid }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(vinsp["voxel_count"], 28); // 27 - 1 carved + 2 mirrored

    // Project/Low-Poly/Animation new MCP tools
    execute_tool_call(
        "scene_select_node",
        &json!({ "node_id": vid }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(scene.selected_node, Some(NodeId(vid)));

    let pal = execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 9, "hex": "#FF4422CC", "roughness": 0.4, "metallic": 0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pal["alpha"], 204);

    let cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "ProxyCube", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let cid = cube["node_id"].as_u64().unwrap();
    let pn = execute_tool_call(
        "mesh_set_proxy_normals",
        &json!({ "node_id": cid, "normals": [{ "vertex_id": 0, "normal": [0.0, 1.0, 0.0] }] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pn["updated_normals"], 1);

    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let cc = execute_tool_call(
        "character_create_clip",
        &json!({ "name": "Slash", "duration_secs": 1.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let cidx = cc["clip_index"].as_u64().unwrap();
    let uc = execute_tool_call(
        "character_update_clip",
        &json!({ "clip_index": cidx, "name": "HeavySlash", "duration_secs": 0.9 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(uc["name"], "HeavySlash");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b2_pin_primitive_bottom_anchor_bone_rotation_sign_and_png_export_mode() {
    let dir = std::env::temp_dir().join("tessel_b2_quirk_pin_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Primitive bottom-anchoring: y in [0, size_y], centered in X/Z (all 7 primitives).
    for kind in [
        "cube", "plane", "cylinder", "cone", "sphere", "torus", "capsule",
    ] {
        let res = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": format!("Pin_{kind}"), "kind": kind, "size": [0.4, 1.2, 0.6] }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let nid = NodeId(res["node_id"].as_u64().unwrap());
        let (bmin, bmax) = scene.lowpoly_meshes[&nid].bounds();
        assert!(
            bmin.y.abs() < 1e-4,
            "{kind} min.y must be 0.0, got {}",
            bmin.y
        );
        if kind == "plane" {
            assert!(
                bmax.y.abs() < 1e-4,
                "plane max.y must be 0.0, got {}",
                bmax.y
            );
        } else if kind == "torus" {
            assert!(
                bmax.y > 0.0,
                "torus max.y must be > 0.0 when bottom-anchored, got {}",
                bmax.y
            );
        } else {
            assert!(
                (bmax.y - 1.2).abs() < 1e-4,
                "{kind} max.y must be 1.2, got {}",
                bmax.y
            );
        }
        assert!((bmin.x + bmax.x).abs() < 1e-4, "{kind} X must be centered");
        assert!((bmin.z + bmax.z).abs() < 1e-4, "{kind} Z must be centered");
    }

    // 2. Bone rotation sign: Right-Handed +Y Up, +Z Front, +X Left.
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_bone_pose",
        &json!({ "bone_id": 2, "rotation_deg": [45.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pitch_rot = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bone(BoneId(2))
        .unwrap()
        .pose_local
        .rotation;
    assert!(
        (pitch_rot * glam::Vec3::Y).z > 0.5,
        "+X pitch must tilt +Y forward (+Z)"
    );

    execute_tool_call(
        "character_set_bone_pose",
        &json!({ "bone_id": 2, "rotation_deg": [0.0, 45.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let yaw_rot = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bone(BoneId(2))
        .unwrap()
        .pose_local
        .rotation;
    assert!(
        (yaw_rot * glam::Vec3::Z).x > 0.5,
        "+Y yaw must turn +Z toward +X (Left)"
    );

    execute_tool_call(
        "character_set_bone_pose",
        &json!({ "bone_id": 2, "rotation_deg": [0.0, 0.0, 45.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let roll_rot = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bone(BoneId(2))
        .unwrap()
        .pose_local
        .rotation;
    assert!(
        (roll_rot * glam::Vec3::X).y > 0.5,
        "+Z roll must tilt +X toward +Y"
    );

    // 3. Mode-dependent PNG/GIF export: LowPoly mode rejects PNG & GIF (requires PixelCanvas), allows GLB.
    let png_err = execute_tool_call(
        "project_export",
        &json!({ "filename": "should_fail.png", "format": "png" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(png_err.is_err(), "PNG export in LowPoly mode must error");
    let gif_err = execute_tool_call(
        "project_export",
        &json!({ "filename": "should_fail.gif", "format": "gif" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(gif_err.is_err(), "GIF export in LowPoly mode must error");

    execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "PinSprite", "width": 8, "height": 8 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "pixel_draw",
        &json!({ "pixels": [{ "x": 0, "y": 0, "palette_index": 4 }] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let png_ok = execute_tool_call(
        "project_export",
        &json!({ "filename": "pixel_ok.png", "format": "png" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(png_ok.is_object());
    let bytes = std::fs::read(dir.join("pixel_ok.png")).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b3_explicit_primitive_anchor_and_dry_run_previews() {
    let dir = std::env::temp_dir().join("tessel_b3_anchor_dry_run_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Explicit anchor='center' and 'top' on scalar and non-uniform primitives.
    let center = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "CenteredCube", "kind": "cube", "size": 2.0, "anchor": "center" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(center["anchor"], "center");
    let cid = NodeId(center["node_id"].as_u64().unwrap());
    let (clo, chi) = scene.lowpoly_meshes[&cid].bounds();
    assert!((clo.y + 1.0).abs() < 1e-4 && (chi.y - 1.0).abs() < 1e-4);

    let top = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "HangingCyl", "kind": "cylinder", "size": [0.4, 1.5, 0.4], "anchor": "top" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(top["anchor"], "top");
    let tid = NodeId(top["node_id"].as_u64().unwrap());
    let (tlo, thi) = scene.lowpoly_meshes[&tid].bounds();
    assert!((tlo.y + 1.5).abs() < 1e-4 && thi.y.abs() < 1e-4);

    let bad_anchor = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Bad", "kind": "cube", "anchor": "middle" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(bad_anchor.is_err());
    let non_str_anchor = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "BadType", "kind": "cube", "anchor": 123 }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(non_str_anchor.is_err());

    // Non-boolean dry_run must fail closed without mutating scene
    let rev_guard = scene.revision;
    let bad_dry = execute_tool_call(
        "scene_set_node_transform",
        &json!({ "node_id": cid.0, "position": [9.0, 9.0, 9.0], "dry_run": "true" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(bad_dry.is_err());
    assert_eq!(scene.revision, rev_guard);

    // 2. scene_set_node_transform dry_run previews world position/bounds without mutating state.
    let rev_before = scene.revision;
    let transform_before = scene.nodes[&cid].transform;
    let tx_preview = execute_tool_call(
        "scene_set_node_transform",
        &json!({
            "node_id": cid.0,
            "position": [1.0, 2.0, 3.0],
            "rotation_deg": [0.0, 90.0, 0.0],
            "dry_run": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tx_preview["dry_run"], true);
    assert_eq!(tx_preview["world_position"], json!([1.0, 2.0, 3.0]));
    assert!(tx_preview["world_forward_dir"][0].as_f64().unwrap() > 0.99);
    assert!(
        (tx_preview["world_bounds"]["min"][1].as_f64().unwrap() - 1.0).abs() < 1e-4
            && (tx_preview["world_bounds"]["max"][1].as_f64().unwrap() - 3.0).abs() < 1e-4
    );
    assert_eq!(scene.revision, rev_before);
    assert_eq!(scene.nodes[&cid].transform, transform_before);

    // 3. character_set_bone_pose dry_run previews bone direction without mutating rig or undo stack.
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rig_rev_before = scene.revision;
    let pose_before = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bone(BoneId(2))
        .unwrap()
        .pose_local;
    let bone_preview = execute_tool_call(
        "character_set_bone_pose",
        &json!({ "bone_id": 2, "rotation_deg": [45.0, 0.0, 0.0], "dry_run": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bone_preview["dry_run"], true);
    assert!(bone_preview["local_up_dir"][2].as_f64().unwrap() > 0.5);
    assert_eq!(scene.revision, rig_rev_before);
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(BoneId(2))
            .unwrap()
            .pose_local,
        pose_before
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn character_apply_biped_rig_respects_include_default_clips_false_without_append() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_test_rig_no_default_clips");
    let _ = std::fs::create_dir_all(&dir);

    // Starter preset with include_default_clips: false -> 7 bones, 0 clips
    let res = execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter", "include_default_clips": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["bones"], 7);
    assert_eq!(res["clips"], 0);
    assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 0);

    // Single undo restores no-rig state cleanly
    history.undo(&mut scene).unwrap();
    assert!(scene.character_rig.is_none());

    // Humanoid preset with include_default_clips: false -> 19 bones, 0 clips
    let res2 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid", "include_default_clips": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res2["bones"], 19);
    assert_eq!(res2["clips"], 0);
    assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 0);

    // Default (omitted) still includes Idle & Walk
    let res3 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res3["clips"], 2);
    assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 2);

    // Non-boolean include_default_clips is rejected fail-closed
    let bad = execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter", "include_default_clips": "false" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(bad.is_err());

    // append=true + include_default_clips=false on an empty scene is atomic and leaves 0 clips
    let mut empty_scene = SceneState::new();
    let mut empty_history = HistoryStack::new();
    let res4 = execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "starter", "append": true, "include_default_clips": false }),
        &mut empty_scene,
        &mut empty_history,
        &dir,
    )
    .unwrap();
    assert_eq!(res4["ok"], true);
    assert_eq!(
        empty_scene.character_rig.as_ref().unwrap().animations.len(),
        0
    );
    empty_history.undo(&mut empty_scene).unwrap();
    assert!(empty_scene.character_rig.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_h_strict_validation_and_animation_ergonomics() {
    let dir = std::env::temp_dir().join("tessel_phase_h_tests");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // H2: i64 -> i32 overflow rejected in voxel_set_voxels
    let err = execute_tool_call(
        "voxel_set_voxels",
        &json!({ "voxels": [{ "x": 4294967297_i64, "y": 0, "z": 0, "palette_index": 1 }] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(matches!(err, AiError::OutOfBounds));

    // H2: invalid project_export format maps to InvalidArguments (not InternalError)
    let err = execute_tool_call(
        "project_export",
        &json!({ "filename": "out.glb", "format": "invalid_fmt" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(matches!(err, AiError::InvalidArguments(_)));

    // H2: wrong argument type in mesh_create_terrain rejected
    let err = execute_tool_call(
        "mesh_create_terrain",
        &json!({ "width": "wide" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(matches!(err, AiError::InvalidArguments(_)));

    // H4: scene_create_clip & character_create_clip work without a prior rig
    let res = execute_tool_call(
        "scene_create_clip",
        &json!({ "name": "WindmillSpin", "duration_secs": 3.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["name"], "WindmillSpin");

    // H4: character_add_bone supports space="world"
    let root = execute_tool_call(
        "character_add_bone",
        &json!({ "name": "Root", "position": [1.0, 0.5, 2.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let root_id = root["bone_id"].as_u64().unwrap();
    let child = execute_tool_call(
        "character_add_bone",
        &json!({ "name": "Head", "parent_bone_id": root_id, "position": [1.0, 1.5, 2.0], "space": "world" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(child["local_rest_position"], json!([0.0, 1.0, 0.0]));
    assert_eq!(child["world_rest_position"], json!([1.0, 1.5, 2.0]));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_i3_v55_to_v59_mcp_tools_roundtrip_and_undo() {
    let dir = std::env::temp_dir().join("tessel_phase_i3_tests");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Create mesh + humanoid rig
    let cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Hero", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let nid = cube["node_id"].as_u64().unwrap();
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // v5.5: bone scale + rotation limits + deform flag + spring
    execute_tool_call(
        "character_set_bone_scale",
        &json!({ "bone_id": 0, "scale": [1.0, 1.2, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_bone_properties",
        &json!({ "bone_id": 4, "min_deg": [-30.0, -45.0, -20.0], "max_deg": [30.0, 45.0, 20.0], "inherit_rotation": false, "spring_stiffness": 15.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // v5.6: constraint + socket
    execute_tool_call(
        "character_set_constraint",
        &json!({ "name": "HeadLook", "kind": "look_at", "bone_id": 4, "target": [0.0, 1.8, 2.0], "weight": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_set_socket",
        &json!({ "name": "Hand_R_Socket", "bone_id": 12, "position": [0.0, -0.05, 0.08] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // v5.7: pose preset + spring bake + event + foot roll
    execute_tool_call(
        "character_pose_preset",
        &json!({ "action": "save", "name": "HeroIdle" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_bake_spring_bones",
        &json!({ "clip_index": 0, "fps": 12.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_add_event",
        &json!({ "clip_index": 0, "time_secs": 0.25, "name": "footstep_l", "payload": "wood" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // v5.8 & v5.9: cleanup, modifier stack, metadata, lookdev, preflight
    execute_tool_call(
        "mesh_cleanup",
        &json!({ "node_id": nid, "weld_epsilon": 0.001 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_add_modifier",
        &json!({ "node_id": nid, "kind": "solidify", "thickness": 0.04 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_set_node_metadata",
        &json!({ "node_id": nid, "extras": { "surface": "wood" }, "collision_shape": "box", "half_extents": [0.5, 0.5, 0.5] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_set_lookdev",
        &json!({ "preset": "sunset", "bookmark_name": "HeroFront", "bloom_strength": 0.4, "msaa_samples": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let preflight = execute_tool_call(
        "mesh_preflight",
        &json!({ "max_triangles": 10000 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(preflight["status"], "pass");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pixel_canvas_4k_and_resize_mcp_tools_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_pixel_4k_resize_mcp_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Creating a 4097-wide canvas must be rejected.
    let err = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "TooBig", "width": 4097, "height": 16 }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(err.is_err());

    // Creating up to 4096 succeeds.
    let wide = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "Banner4K", "width": 4096, "height": 8 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(wide["width"], 4096);
    assert_eq!(wide["height"], 8);

    // Paint a pixel, resize down/up via pixel_resize_canvas, verify undo/redo.
    let small = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "Sprite", "width": 16, "height": 16 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = small["node_id"].as_u64().unwrap();
    execute_tool_call(
        "pixel_draw",
        &json!({
            "node_id": node_id,
            "pixels": [
                { "x": 2, "y": 3, "palette_index": 4 },
                { "x": 12, "y": 14, "palette_index": 5 }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let resized = execute_tool_call(
        "pixel_resize_canvas",
        &json!({ "node_id": node_id, "width": 64, "height": 32 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(resized["ok"], true);
    assert_eq!(resized["width"], 64);
    assert_eq!(resized["height"], 32);
    assert_eq!(resized["previous_width"], 16);
    assert_eq!(resized["previous_height"], 16);

    let inspected = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inspected["width"], 64);
    assert_eq!(inspected["height"], 32);

    // Out-of-bounds resize rejected.
    assert!(execute_tool_call(
        "pixel_resize_canvas",
        &json!({ "node_id": node_id, "width": 4097, "height": 32 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // Undo restores 16x16.
    execute_tool_call("history_undo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    let after_undo = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(after_undo["width"], 16);
    assert_eq!(after_undo["height"], 16);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b1_scene_select_node_schema_and_null_deselect() {
    let tools = crate::tools::legacy_tool_definitions();
    let select_schema = tools
        .iter()
        .find(|t| t["name"] == "scene_select_node")
        .expect("scene_select_node tool schema");
    assert_eq!(
        select_schema["inputSchema"]["properties"]["node_id"]["type"],
        json!(["integer", "null"])
    );

    let dir = std::env::temp_dir().join("tessel_b1_select_node");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Cube", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let id = created["node_id"].as_u64().unwrap();
    assert_eq!(scene.selected_node, Some(NodeId(id)));

    let deselected = execute_tool_call(
        "scene_select_node",
        &json!({ "node_id": null }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(deselected["ok"], true);
    assert!(deselected["selected_node_id"].is_null());
    assert_eq!(scene.selected_node, None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b1_scene_delete_node_recursive_atomic_undo_redo() {
    let dir = std::env::temp_dir().join("tessel_b1_delete_recursive");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    let g1 = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "TitanGroup" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let g2 = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "HeadGroup", "parent_node_id": g1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let mesh_id = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Skull", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": mesh_id, "parent_node_id": g2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let keep_id = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Wall", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();

    let res = execute_tool_call(
        "scene_delete_node",
        &json!({ "node_id": g1, "recursive": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["recursive"], true);
    assert_eq!(res["deleted_count"], 3);
    assert_eq!(scene.nodes.len(), 1);
    assert!(scene.nodes.contains_key(&NodeId(keep_id)));

    // Single Undo restores entire subtree with parent links intact.
    execute_tool_call("history_undo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert_eq!(scene.nodes.len(), 4);
    assert_eq!(scene.nodes[&NodeId(g2)].parent, Some(NodeId(g1)));
    assert_eq!(scene.nodes[&NodeId(mesh_id)].parent, Some(NodeId(g2)));

    // Redo removes all 3 again cleanly.
    execute_tool_call("history_redo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert_eq!(scene.nodes.len(), 1);
    assert!(scene.nodes.contains_key(&NodeId(keep_id)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b1_scene_inspect_filters_and_world_bounds() {
    let dir = std::env::temp_dir().join("tessel_b1_inspect_filters");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    let grp = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "Tower", "position": [10.0, 0.0, 0.0], "scale": [2.0, 2.0, 2.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let child = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Roof", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": child, "parent_node_id": grp }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let _other = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Ground", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Filter by parent_id + include_palette: false + summary_only: true
    let filtered = execute_tool_call(
        "scene_inspect",
        &json!({ "parent_id": grp, "summary_only": true, "include_palette": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(filtered.get("palette").is_none());
    assert!(filtered["scene"].get("environment").is_none());
    assert_eq!(filtered["scene"]["total_nodes"], 3);
    assert_eq!(filtered["scene"]["filtered_nodes"], 1);
    let nodes = filtered["scene"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["id"], child);
    let wb_min = nodes[0]["world_bounds"]["min"].as_array().unwrap();
    let wb_max = nodes[0]["world_bounds"]["max"].as_array().unwrap();
    // Cube [-0.5..0.5] scaled by 2 and translated by +10 -> [9.0..11.0] on X.
    assert!((wb_min[0].as_f64().unwrap() - 9.0).abs() < 1e-4);
    assert!((wb_max[0].as_f64().unwrap() - 11.0).abs() < 1e-4);

    // parent_id: null returns only root-level nodes (Tower + Ground).
    let roots = execute_tool_call(
        "scene_inspect",
        &json!({ "parent_id": null, "include_palette": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(roots["scene"]["nodes"].as_array().unwrap().len(), 2);

    // Invalid filter types are rejected.
    assert!(execute_tool_call(
        "scene_inspect",
        &json!({ "parent_id": "bad" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b1_scene_batch_continue_on_error_compact_dry_run_and_warnings() {
    let dir = std::env::temp_dir().join("tessel_b1_batch_enhancements");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. dry_run: true validates refs, estimates triangle delta, skips disk writes, does not mutate scene.
    let dry = execute_tool_call(
        "scene_batch",
        &json!({
            "dry_run": true,
            "compact": true,
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "PreviewBox", "kind": "cube", "size": 1.0 } },
                { "name": "scene_set_node_transform", "arguments": { "node_id": "$0.node_id", "position": [0.0, 2.0, 0.0] } },
                { "name": "project_save", "arguments": { "filename": "should_not_exist.tessel" } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(dry["ok"], true);
    assert_eq!(dry["dry_run"], true);
    assert!(dry.get("results").is_none(), "compact mode omits results");
    assert_eq!(dry["nodes_before"], 0);
    assert_eq!(dry["nodes_after"], 1);
    assert!(dry["estimated_triangle_delta"].as_i64().unwrap() > 0);
    assert_eq!(scene.nodes.len(), 0, "dry_run must not mutate real scene");
    assert_eq!(scene.revision, 0, "dry_run must not bump revision");
    assert!(
        !dir.join("should_not_exist.tessel").exists(),
        "dry_run must not write files to disk"
    );

    // 2. continue_on_error: true preserves partial commit + compact mode returns created_node_ids.
    let partial = execute_tool_call(
        "scene_batch",
        &json!({
            "continue_on_error": true,
            "compact": true,
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "BoxA", "kind": "cube", "size": 1.0 } },
                { "name": "scene_delete_node", "arguments": { "node_id": 999999 } },
                { "name": "mesh_create_primitive", "arguments": { "name": "BoxB", "kind": "cube", "size": 1.0 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(partial["ok"], false);
    assert_eq!(partial["partial"], true);
    assert_eq!(partial["succeeded"], 2);
    assert_eq!(partial["failed"], 1);
    assert_eq!(partial["errors"].as_array().unwrap().len(), 1);
    assert_eq!(partial["created_node_ids"].as_array().unwrap().len(), 2);
    assert_eq!(scene.nodes.len(), 2);
    // BoxA and BoxB are both at origin with identical bounds -> z_fighting warning emitted!
    let warn_codes: Vec<&str> = partial["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    assert!(
        warn_codes.contains(&"z_fighting"),
        "expected z_fighting warning, got {warn_codes:?}"
    );

    // 3. Negative scale & out_of_bounds warnings.
    let hazard = execute_tool_call(
        "scene_batch",
        &json!({
            "compact": true,
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "FarNeg", "kind": "cube", "size": 1.0 } },
                { "name": "scene_set_node_transform", "arguments": { "node_id": "$0.node_id", "position": [800.0, 0.0, 0.0], "scale": [-1.0, 1.0, 1.0] } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let hazard_codes: Vec<&str> = hazard["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    assert!(hazard_codes.contains(&"negative_scale"));
    assert!(hazard_codes.contains(&"out_of_bounds"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b1_mesh_fill_smart_material_subdivided_sculpted_and_error_includes_node_id() {
    let dir = std::env::temp_dir().join("tessel_b1_smart_material");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Subdivided + sculpted mesh succeeds cleanly.
    let head = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "TitanHead", "kind": "sphere", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": head, "iterations": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": head, "brush": "inflate", "center": [0.0, 1.0, 0.0], "radius": 0.8, "strength": 0.4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let baked = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({ "node_id": head, "resolution": 32, "samples": 8 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(baked["ok"], true);

    // Empty mesh error includes node_id and root cause.
    let empty_id = scene.allocate_node_id();
    scene.nodes.insert(
        empty_id,
        tessel_core::SceneNode {
            id: empty_id,
            name: "EmptyMesh".into(),
            kind: tessel_core::NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: tessel_core::Transform::default(),
        },
    );
    scene
        .lowpoly_meshes
        .insert(empty_id, std::sync::Arc::new(tessel_core::PolyMesh::new()));
    let err = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({ "node_id": empty_id.0, "resolution": 32, "samples": 8 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains(&format!("node {}", empty_id.0)) && msg.contains("zero triangles"),
        "expected descriptive error with node_id and cause, got: {msg}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b1_audit_batch_edge_cases_non_object_args_failed_ref_and_hidden_group_zfighting() {
    let dir = std::env::temp_dir().join("tessel_b1_audit_edges");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Non-object 'arguments' is rejected in atomic mode.
    let bad_args = execute_tool_call(
        "scene_batch",
        &json!({
            "calls": [
                { "name": "scene_inspect", "arguments": "not-an-object" }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(bad_args.is_err());

    // 2. Under continue_on_error, referencing a failed call's $0.ok or $0.node_id fails cleanly.
    let ref_fail = execute_tool_call(
        "scene_batch",
        &json!({
            "continue_on_error": true,
            "calls": [
                { "name": "scene_delete_node", "arguments": { "node_id": 999999 } },
                { "name": "scene_select_node", "arguments": { "node_id": "$0.node_id" } },
                { "name": "mesh_create_primitive", "arguments": { "name": "SurvivingBox", "kind": "cube", "size": 1.0 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ref_fail["ok"], false);
    assert_eq!(ref_fail["succeeded"], 1);
    assert_eq!(ref_fail["failed"], 2);
    let err1 = ref_fail["errors"][1]["error"].as_str().unwrap();
    assert!(
        err1.contains("targets failed call #0"),
        "expected clear failed-call ref error, got: {err1}"
    );

    // 3. A child cube inside a hidden parent group does NOT trigger false-positive z_fighting
    //    against the visible cube at the same position.
    let hidden_batch = execute_tool_call(
        "scene_batch",
        &json!({
            "compact": true,
            "calls": [
                { "name": "scene_create_group", "arguments": { "name": "HiddenGrp" } },
                { "name": "scene_set_node_visibility", "arguments": { "node_id": "$0.node_id", "visible": false } },
                { "name": "mesh_create_primitive", "arguments": { "name": "HiddenCube", "kind": "cube", "size": 1.0 } },
                { "name": "scene_set_parent", "arguments": { "node_id": "$2.node_id", "parent_node_id": "$0.node_id" } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let codes: Vec<&str> = hidden_batch["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    assert!(
        !codes.contains(&"z_fighting"),
        "hidden parent group must not produce z_fighting warning, got: {codes:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_b2_spatial_tools_node_name_glob_and_local_delta_transform() {
    let dir = std::env::temp_dir().join("tessel_phase_b2_spatial_test");
    let _ = std::fs::remove_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Build ground slab and two houses
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "GroundSlab", "kind": "cube", "size": [20.0, 1.0, 20.0], "position": [0.0, -1.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "House_01", "kind": "cube", "size": [2.0, 2.0, 2.0], "position": [0.0, 5.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "House_02", "kind": "cube", "size": [2.0, 2.0, 2.0], "position": [4.0, 8.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. scene_inspect with name_glob filters to House_*
    let insp = execute_tool_call(
        "scene_inspect",
        &json!({ "name_glob": "House_*", "summary_only": true, "include_palette": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(insp["scene"]["filtered_nodes"], 2);

    // 2. scene_raycast downward hits GroundSlab top at y = 0.0
    let hit = execute_tool_call(
        "scene_raycast",
        &json!({ "origin": [6.0, 10.0, 0.0], "direction": [0.0, -1.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(hit["hit"], true);
    assert_eq!(hit["node_name"], "GroundSlab");
    assert!((hit["point"][1].as_f64().unwrap() - 0.0).abs() < 1e-3);

    // 3. scene_ground_node with glob drops BOTH House_* onto GroundSlab atomically
    let grounded = execute_tool_call(
        "scene_ground_node",
        &json!({ "node_name": "House_*", "surface_node_name": "GroundSlab" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(grounded["grounded_count"], 2);
    for n in scene.nodes.values() {
        if n.name.starts_with("House_") {
            let (wmin, _) = scene.node_world_bounds(n.id).unwrap();
            assert!((wmin.y - 0.0).abs() < 1e-3, "{} min.y = {}", n.name, wmin.y);
        }
    }

    // 4. scene_snap_to_surface snaps a prop onto House_01 top (y = 2.0)
    let prop = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Chimney", "kind": "cube", "size": [0.5, 1.0, 0.5], "position": [0.0, 10.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let prop_id = NodeId(prop["node_id"].as_u64().unwrap());
    let snap = execute_tool_call(
        "scene_snap_to_surface",
        &json!({ "node_name": "Chimney", "target_node_name": "House_01", "direction": [0.0, -1.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(snap["hit_node_name"], "House_01");
    let (pmin, _) = scene.node_world_bounds(prop_id).unwrap();
    assert!((pmin.y - 2.0).abs() < 1e-3);

    // 5. scene_align_to_node aligns House_02 flush to +X side of House_01 with 0.5 margin
    execute_tool_call(
        "scene_align_to_node",
        &json!({
            "node_name": "House_02",
            "reference_node_name": "House_01",
            "side": "+x",
            "margin": 0.5,
            "align_axes": ["y", "z"]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let h1_id = scene
        .nodes
        .values()
        .find(|n| n.name == "House_01")
        .unwrap()
        .id;
    let h2_id = scene
        .nodes
        .values()
        .find(|n| n.name == "House_02")
        .unwrap()
        .id;
    let (_, h1_max) = scene.node_world_bounds(h1_id).unwrap();
    let (h2_min, _) = scene.node_world_bounds(h2_id).unwrap();
    assert!((h2_min.x - (h1_max.x + 0.5)).abs() < 1e-3);

    // 6. scene_check_overlaps reports 0 when separated, 1 when pushed inside
    let no_ov = execute_tool_call(
        "scene_check_overlaps",
        &json!({ "node_name": "House_*" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(no_ov["overlap_count"], 0);

    // 7. space="local" + delta_rotation_deg + delta_position moves along rotated local axis
    execute_tool_call(
        "scene_set_node_transform",
        &json!({
            "node_name": "House_02",
            "space": "local",
            "rotation_deg": [0.0, 90.0, 0.0],
            "delta_position": [0.0, 0.0, -2.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    // +90 deg yaw rotates local +Z to +X, so local -2Z shifts world -2X -> now overlaps House_01
    let ov = execute_tool_call(
        "scene_check_overlaps",
        &json!({ "node_name": "House_*" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ov["overlap_count"], 1);

    // 8. Central node_name works on mesh_* tools too (e.g. mesh_inspect by node_name)
    let minsp = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_name": "Chimney" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(minsp["node_id"], prop_id.0);

    // 9. Bulk glob visibility & delete
    let vis = execute_tool_call(
        "scene_set_node_visibility",
        &json!({ "node_name": "House_*", "visible": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(vis["updated_count"], 2);
    let del = execute_tool_call(
        "scene_delete_node",
        &json!({ "node_name": "House_*" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(del["deleted_count"], 2);
    // Single undo restores both deleted nodes!
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.contains_key(&h1_id));
    assert!(scene.nodes.contains_key(&h2_id));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_b2_checkpoints_scene_diff_bookmarks_and_mode_scoped_toolsets() {
    let dir = std::env::temp_dir().join("tessel_phase_b2_checkpoints_test");
    let _ = std::fs::remove_dir_all(&dir);
    let mut server = crate::McpServer::with_tool_modes(
        dir.clone(),
        crate::parse_tool_modes("lowpoly,scene,camera").unwrap(),
    );

    // 1. Mode-scoped tools/list exposes ONLY lowpoly + scene + camera tools (no pixel_/voxel_/character_)
    let list = server
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert!(tools.len() < crate::tool_definitions().len());
    for t in tools {
        let name = t["name"].as_str().unwrap();
        assert!(!name.starts_with("pixel_"), "unexpected pixel tool: {name}");
        assert!(!name.starts_with("voxel_"), "unexpected voxel tool: {name}");
        assert!(
            !name.starts_with("character_"),
            "unexpected character tool: {name}"
        );
    }

    // 2. Build baseline, save checkpoint, mutate, inspect scene_diff, restore checkpoint, undo restore!
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Tower", "kind": "cube", "size": 2.0 }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    let rev_v1 = server.scene.revision;
    let cp = execute_tool_call(
        "project_checkpoint",
        &json!({ "name": "v1_tower" }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    assert_eq!(cp["checkpoint"]["name"], "v1_tower");

    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "ExtraRoof", "kind": "cone", "size": 2.0, "position": [0.0, 2.0, 0.0] }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_set_node_transform",
        &json!({ "node_name": "Tower", "position": [1.0, 0.0, 0.0] }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();

    // scene_diff by revision AND by checkpoint
    let diff_rev = execute_tool_call(
        "scene_diff",
        &json!({ "since_revision": rev_v1 }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    assert_eq!(diff_rev["diff"]["added"].as_array().unwrap().len(), 1);
    assert_eq!(diff_rev["diff"]["added"][0]["name"], "ExtraRoof");
    assert_eq!(diff_rev["diff"]["modified"].as_array().unwrap().len(), 1);
    assert_eq!(diff_rev["diff"]["modified"][0]["name"], "Tower");

    let diff_cp = execute_tool_call(
        "scene_diff",
        &json!({ "since_checkpoint": "v1_tower" }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    assert_eq!(diff_cp["diff"]["added"].as_array().unwrap().len(), 1);

    // Restore checkpoint -> ExtraRoof disappears, Tower returns to origin
    let restored = execute_tool_call(
        "project_restore",
        &json!({ "name": "v1_tower" }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    assert_eq!(restored["restored_checkpoint"], "v1_tower");
    assert_eq!(server.scene.nodes.len(), 1);

    // Undo restore -> ExtraRoof comes back!
    server.history.undo(&mut server.scene).unwrap();
    assert_eq!(server.scene.nodes.len(), 2);

    // 3. Camera bookmarks list
    execute_tool_call(
        "scene_set_lookdev",
        &json!({ "bookmark_name": "hero_shot", "target": [0.0, 1.0, 0.0], "yaw": 0.5, "pitch": 0.3, "distance": 5.0 }),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    let bms = execute_tool_call(
        "camera_list_bookmarks",
        &json!({}),
        &mut server.scene,
        &mut server.history,
        &dir,
    )
    .unwrap();
    assert_eq!(bms["count"], 1);
    assert_eq!(bms["bookmarks"][0]["name"], "hero_shot");

    // 4. B3 screenshot argument parsing (format, quality, render_scale, draft_mode, chunked)
    assert!(crate::headless::validate_screenshot_args_headless(
        &server.scene,
        &json!({
            "width": 800,
            "height": 600,
            "format": "jpeg",
            "quality": 70,
            "render_scale": 0.5,
            "draft_mode": true,
            "chunked": true,
            "chunk_size_bytes": 16384
        })
    )
    .is_ok());
    assert!(crate::headless::validate_screenshot_args_headless(
        &server.scene,
        &json!({ "format": "bmp" })
    )
    .is_err());
    assert!(crate::headless::validate_screenshot_args_headless(
        &server.scene,
        &json!({ "quality": 0 })
    )
    .is_err());
    assert!(crate::headless::validate_screenshot_args_headless(
        &server.scene,
        &json!({ "quality": 101 })
    )
    .is_err());
    assert!(crate::headless::validate_screenshot_args_headless(
        &server.scene,
        &json!({ "render_scale": 0.1 })
    )
    .is_err());
    assert!(crate::headless::validate_screenshot_args_headless(
        &server.scene,
        &json!({ "render_scale": 2.0 })
    )
    .is_err());
    #[cfg(feature = "gpu-render")]
    {
        let parsed = crate::headless::parse_screenshot_args(&json!({
            "width": 800,
            "height": 600,
            "format": "jpeg",
            "quality": 70,
            "render_scale": 0.5,
            "draft_mode": true,
            "chunked": true,
            "chunk_size_bytes": 16384
        }))
        .unwrap();
        assert_eq!(parsed.scaled_dimensions(), (400, 300));
        assert_eq!(parsed.format, tessel_render::ImageOutputFormat::Jpeg);
        assert_eq!(parsed.quality, 70);
        assert!(parsed.draft_mode);
        assert!(parsed.chunked);
        assert_eq!(parsed.chunk_size_bytes, 16384);

        // Invalid format / quality / render_scale rejected cleanly
        assert!(crate::headless::parse_screenshot_args(&json!({ "format": "bmp" })).is_err());
        assert!(crate::headless::parse_screenshot_args(&json!({ "quality": 0 })).is_err());
        assert!(crate::headless::parse_screenshot_args(&json!({ "quality": 101 })).is_err());
        assert!(crate::headless::parse_screenshot_args(&json!({ "render_scale": 0.1 })).is_err());
        assert!(crate::headless::parse_screenshot_args(&json!({ "render_scale": 2.0 })).is_err());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_b2_b3_audit_regressions() {
    let dir = std::env::temp_dir().join("tessel_phase_b2_b3_audit_regressions");
    let _ = std::fs::remove_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. project_new seeds baseline diff snapshot and scene_diff rejects invalid combinations
    execute_tool_call(
        "project_new",
        &json!({ "mode": "lowpoly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rev0 = scene.revision;
    let same_diff = execute_tool_call(
        "scene_diff",
        &json!({ "since_revision": rev0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(same_diff["exact_match"], true);
    assert!(execute_tool_call(
        "scene_diff",
        &json!({ "since_revision": rev0 + 99 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "scene_diff",
        &json!({ "since_revision": rev0, "since_checkpoint": "cp" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 2. Large scene_batch (>64 calls) collapses diff snapshots so rev0 baseline is NOT evicted
    let mut calls = Vec::new();
    for i in 0..70 {
        calls.push(json!({
            "name": "mesh_create_primitive",
            "arguments": { "name": format!("Prop_{i:02}"), "kind": "cube", "size": 0.5, "position": [i as f32 * 2.0, 0.0, 0.0] }
        }));
    }
    execute_tool_call(
        "scene_batch",
        &json!({ "calls": calls, "compact": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let batch_diff = execute_tool_call(
        "scene_diff",
        &json!({ "since_revision": rev0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(batch_diff["exact_match"], true);
    assert_eq!(batch_diff["diff"]["added"].as_array().unwrap().len(), 70);

    // 3. Singular near-zero scale rejected on scene_set_node_transform
    assert!(execute_tool_call(
        "scene_set_node_transform",
        &json!({ "node_name": "Prop_00", "scale": [0.0, 1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 4. Bulk world delta_position skips descendant whose parent is also matched (no double-shift)
    let parent_id = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "House_Root", "position": [0.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let child_id = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "House_Wall", "kind": "cube", "size": 1.0, "position": [0.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": child_id, "parent_node_id": parent_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_set_node_transform",
        &json!({ "node_name": "House_*", "delta_position": [5.0, 0.0, 0.0], "space": "world" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let child_world_x = scene
        .node_world_matrix(tessel_core::NodeId(child_id))
        .transform_point3(glam::Vec3::ZERO)
        .x;
    assert!(
        (child_world_x - 5.0).abs() < 1e-4,
        "child must shift once with parent to x=5, got {child_world_x}"
    );

    // 5. Spatial tools: strict surface_node_id, empty glob fail-closed, align dry_run bounds, check_overlaps single-node & strict max_pairs
    assert!(execute_tool_call(
        "scene_ground_node",
        &json!({ "node_id": child_id, "surface_node_id": 999999 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "scene_ground_node",
        &json!({ "node_id": child_id, "surface_node_name": "NoSuchSurface_*" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    let align_dry = execute_tool_call(
        "scene_align_to_node",
        &json!({ "node_name": "Prop_00", "reference_node_name": "Prop_01", "side": "+x", "dry_run": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(align_dry["world_bounds"].is_object());
    assert!(execute_tool_call(
        "scene_check_overlaps",
        &json!({ "node_name": "NoSuchNode_*" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "scene_check_overlaps",
        &json!({ "max_pairs": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 6. project_restore preserves SceneUid so Live GUI does not reset transient viewport state
    let uid_before = scene.scene_uid();
    execute_tool_call(
        "project_checkpoint",
        &json!({ "name": "keep_uid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "project_restore",
        &json!({ "name": "keep_uid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(scene.scene_uid(), uid_before);

    // 7. tool_definitions_for_modes with duplicated modes does not falsely return all tools
    let dup_modes = vec![crate::ToolMode::Pixel; crate::ToolMode::ALL.len()];
    let filtered = crate::tool_definitions_for_modes(&dup_modes);
    assert!(filtered.len() < crate::tool_definitions().len());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phases_c2a_c3b_d1a_d3a_end_to_end_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join(format!(
        "tessel_phases_c2a_c3b_d1a_d3a_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);

    // 0. B1 & C2a legacy EnvironmentSettings serde backward-compat
    let legacy_env_json = r#"{
        "background_color": [0.0431, 0.0549, 0.0784],
        "sky_horizon_color": [0.05, 0.08, 0.13],
        "sky_zenith_color": [0.45, 0.60, 0.85],
        "show_grid": true,
        "grid_spacing": 1.0,
        "grid_opacity": 1.0,
        "grid_color": [0.24, 0.26, 0.31],
        "show_ground_shadow": true,
        "ground_shadow_opacity": 0.88,
        "pedestal_color": [0.065, 0.075, 0.095]
    }"#;
    let parsed_env: tessel_core::EnvironmentSettings =
        serde_json::from_str(legacy_env_json).unwrap();
    assert_eq!(
        parsed_env.background_mode,
        tessel_core::ViewportBackgroundMode::Solid
    );
    assert_eq!(parsed_env.sky_preset, tessel_core::SkyPreset::Daylight);
    assert!((parsed_env.shadow_softness - 1.0).abs() < 1e-6);

    // 1. C2a: scene_set_environment shadow_softness / shadow_bias / shadow_normal_bias + undo
    let env_res = execute_tool_call(
        "scene_set_environment",
        &json!({
            "shadow_softness": 2.5,
            "shadow_bias": 0.002,
            "shadow_normal_bias": 1.75
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(env_res["ok"], true);
    assert!((scene.environment.shadow_softness - 2.5).abs() < 1e-5);
    assert!((scene.environment.shadow_bias - 0.002).abs() < 1e-5);
    assert!((scene.environment.shadow_normal_bias - 1.75).abs() < 1e-5);
    history.undo(&mut scene).unwrap();
    assert!((scene.environment.shadow_softness - 1.0).abs() < 1e-5);

    // 2. D1a: tapered curve_tube (radii + radius_start/radius_end) & mesh_create_sweep
    let tube_res = execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "name": "TaperFinger",
            "points": [[0.0, 0.0, 0.0], [0.0, 0.5, 0.1], [0.0, 1.0, 0.0]],
            "radii": [0.15, 0.10, 0.04],
            "flatness": 1.0,
            "palette_index": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tube_res["ok"], true);
    let tube_id = tessel_core::NodeId(tube_res["node_id"].as_u64().unwrap());
    assert!(scene.lowpoly_meshes.get(&tube_id).unwrap().faces.len() > 16);

    // Mismatched radii length must be rejected
    assert!(execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "points": [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            "radii": [0.1, 0.2, 0.3]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    let sweep_res = execute_tool_call(
        "mesh_create_sweep",
        &json!({
            "name": "ArchMolding",
            "profile": [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]],
            "path": [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 2.0, 0.0]],
            "closed_profile": true,
            "cap_ends": true,
            "smooth_path": true,
            "scale_end": 0.5,
            "palette_index": 4
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sweep_res["ok"], true);
    let sweep_id = tessel_core::NodeId(sweep_res["node_id"].as_u64().unwrap());
    assert!(scene.lowpoly_meshes.get(&sweep_id).unwrap().faces.len() >= 10);

    // 3. C3b: mesh_paint_gradient, scene_set_node_tint, palette_remap, palette_prune + undo
    let grad_res = execute_tool_call(
        "mesh_paint_gradient",
        &json!({
            "node_id": sweep_id.0,
            "axis": [0.0, 1.0, 0.0],
            "start_color": [0.2, 0.2, 0.2, 1.0],
            "end_color": [1.0, 0.9, 0.8, 1.0],
            "blend_mode": "replace"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(grad_res["ok"], true);
    assert!(!scene
        .lowpoly_meshes
        .get(&sweep_id)
        .unwrap()
        .vertex_colors
        .is_empty());

    let tint_res = execute_tool_call(
        "scene_set_node_tint",
        &json!({
            "node_id": sweep_id.0,
            "color_tint": [1.2, 0.85, 0.7],
            "roughness_offset": -0.25
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tint_res["ok"], true);
    let ov = scene.node_material_overrides.get(&sweep_id).unwrap();
    assert!((ov.color_tint[0] - 1.2).abs() < 1e-5);
    assert!((ov.roughness_offset - (-0.25)).abs() < 1e-5);

    // Remap palette slot 4 -> 3 and remove source slot 4, then undo
    let remap_res = execute_tool_call(
        "palette_remap",
        &json!({ "from": 4, "to": 3, "remove_source": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(remap_res["ok"], true);
    assert!(scene
        .lowpoly_meshes
        .get(&sweep_id)
        .unwrap()
        .faces
        .iter()
        .all(|f| f.material.get() == 3));
    assert!(scene
        .palette
        .get(tessel_core::PaletteIndex::new(4).unwrap())
        .is_none());
    history.undo(&mut scene).unwrap();
    assert!(scene
        .lowpoly_meshes
        .get(&sweep_id)
        .unwrap()
        .faces
        .iter()
        .all(|f| f.material.get() == 4));
    assert!(scene
        .palette
        .get(tessel_core::PaletteIndex::new(4).unwrap())
        .is_some());

    // Prune unused palette slots (studio_default has 8 slots; only active_color, 3, 4 are used)
    let before_pal = scene.palette.len();
    let prune_res =
        execute_tool_call("palette_prune", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert_eq!(prune_res["ok"], true);
    assert!(scene.palette.len() < before_pal);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.palette.len(), before_pal);

    // 4. D3a: mesh_import normalization (auto_up_axis + target_height + center_pivot)
    // Write a simple Z-up tall OBJ box (Z from 0..4, X from 10..11, Y from 10..11)
    let obj_path = dir.join("zup_pillar.obj");
    std::fs::write(
        &obj_path,
        "v 10 10 0\nv 11 10 0\nv 11 11 0\nv 10 11 0\nv 10 10 4\nv 11 10 4\nv 11 11 4\nv 10 11 4\n\
         f 1 2 3 4\nf 5 8 7 6\nf 1 5 6 2\nf 2 6 7 3\nf 3 7 8 4\nf 4 8 5 1\n",
    )
    .unwrap();
    let imp_res = execute_tool_call(
        "mesh_import",
        &json!({
            "filename": "zup_pillar.obj",
            "name": "NormalizedPillar",
            "auto_up_axis": true,
            "target_height": 2.0,
            "center_pivot": "bottom"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_res["ok"], true);
    assert_eq!(imp_res["normalized"]["rotated_z_to_y"], true);
    let imp_id = tessel_core::NodeId(imp_res["node_id"].as_u64().unwrap());
    let (mn, mx) = scene.lowpoly_meshes.get(&imp_id).unwrap().bounds();
    assert!((mn.y - 0.0).abs() < 1e-4, "bottom pivot min_y = {}", mn.y);
    assert!((mx.y - 2.0).abs() < 1e-4, "target_height max_y = {}", mx.y);
    assert!(((mn.x + mx.x) * 0.5).abs() < 1e-4);
    assert!(((mn.z + mx.z) * 0.5).abs() < 1e-4);

    // 5. D3a: Local Prefab save / list / load + path traversal rejection + undo
    let grp_res = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "WallSegment" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let grp_id = tessel_core::NodeId(grp_res["node_id"].as_u64().unwrap());
    execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": sweep_id.0, "parent_node_id": grp_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Path traversal in prefab name must fail
    assert!(execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "../escape", "node_id": grp_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    let save_res = execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "wall_seg", "node_id": grp_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(save_res["ok"], true);
    assert_eq!(save_res["node_count"], 2);

    let list_res = execute_tool_call(
        "project_prefab_list",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(list_res["count"], 1);
    assert_eq!(list_res["prefabs"][0], "wall_seg");

    let count_before_load = scene.nodes.len();
    let load_res = execute_tool_call(
        "project_prefab_load",
        &json!({ "name": "wall_seg", "position": [5.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(load_res["ok"], true);
    assert_eq!(load_res["node_count"], 2);
    assert_eq!(scene.nodes.len(), count_before_load + 2);
    let loaded_root = tessel_core::NodeId(load_res["root_node_id"].as_u64().unwrap());
    assert!(
        (scene
            .nodes
            .get(&loaded_root)
            .unwrap()
            .transform
            .translation
            .x
            - 5.0)
            .abs()
            < 1e-4
    );

    // Undo prefab load removes all inserted nodes cleanly
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes.len(), count_before_load);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn x1_node_name_parity_for_prefab_save_and_node_tint() {
    let mut scene = SceneState::default();
    let mut history = HistoryStack::default();
    let dir =
        std::env::temp_dir().join(format!("tessel_x1_node_name_parity_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created_a = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "name": "TowerAlpha", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let id_a = tessel_core::NodeId(created_a["node_id"].as_u64().unwrap());

    let created_b = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "name": "TowerBeta", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let id_b = tessel_core::NodeId(created_b["node_id"].as_u64().unwrap());
    // Select TowerBeta to verify node_name targets TowerAlpha (not selected_node).
    scene.selected_node = Some(id_b);

    // 1. scene_set_node_tint via exact node_name targets TowerAlpha
    let tint_res = execute_tool_call(
        "scene_set_node_tint",
        &json!({ "node_name": "TowerAlpha", "color_tint": [1.2, 0.8, 0.5], "roughness_offset": 0.25 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tint_res["node_id"], id_a.0);
    assert!(scene.node_material_overrides.contains_key(&id_a));
    assert!(!scene.node_material_overrides.contains_key(&id_b));

    // 2. scene_set_node_tint via unique glob pattern works
    let tint_glob = execute_tool_call(
        "scene_set_node_tint",
        &json!({ "node_name": "*Alpha", "roughness_offset": -0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tint_glob["node_id"], id_a.0);

    // 3. scene_set_node_tint rejects ambiguous glob, invalid node_id, and conflicting id+name
    assert!(execute_tool_call(
        "scene_set_node_tint",
        &json!({ "node_name": "Tower*", "color_tint": [1.0, 1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "scene_set_node_tint",
        &json!({ "node_id": 0, "color_tint": [1.0, 1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "scene_set_node_tint",
        &json!({ "node_id": "invalid", "color_tint": [1.0, 1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "scene_set_node_tint",
        &json!({ "node_id": id_b.0, "node_name": "TowerAlpha", "color_tint": [1.0, 1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 4. project_prefab_save via node_name targets TowerAlpha (not selected TowerBeta)
    let save_res = execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "alpha_prefab", "node_name": "TowerAlpha" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(save_res["ok"], true);
    let saved =
        tessel_io::load_prefab(&dir.join("prefabs/alpha_prefab.tesselprefab.json")).unwrap();
    assert_eq!(saved.nodes.len(), 1);
    assert_eq!(saved.nodes[0].name, "TowerAlpha");

    // 5. project_prefab_save rejects invalid node_id (even with selected_node set) and ambiguous glob
    assert!(execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "bad_id", "node_id": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "ambiguous", "node_name": "Tower*" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "conflict", "node_id": id_b.0, "node_name": "TowerAlpha" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mf6_tessel_change_pagination_dry_run_gpu_budget_and_delta_rollback() {
    use tessel_core::{GroupPath, GroupTypeFile};

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_mf6_tessel_change_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Register 3 distinct studio MainGroup -> ChildGroup pairs in `studio/ref`.
    for gname in ["zone_a", "zone_b", "zone_c"] {
        let main_gp = GroupPath::studio_group(gname).unwrap();
        let child_gp = main_gp.join("items").unwrap();
        tessel_core::Command::CreateStudioGroup {
            group_path: main_gp.clone(),
            name: gname.to_string(),
            type_file: GroupTypeFile::LowPoly,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        tessel_core::Command::CreateStudioGroup {
            group_path: child_gp.clone(),
            name: "items".to_string(),
            type_file: GroupTypeFile::LowPoly,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        let entry = scene.render_refs.get_mut(&child_gp).unwrap();
        entry.zone_id = gname.to_string();
        entry.dirty = false;
        scene.render_refs.get_mut(&main_gp).unwrap().dirty = false;
    }
    let anchor_nodes = scene.nodes.len(); // 3 Main + 3 Child = 6

    let targets = json!([
        { "group_path": "group-scenes/zone_a/items", "name": "mesh_create_primitive", "arguments": { "name": "BoxA1", "kind": "cube", "size": 1.0 } },
        { "group_path": "group-scenes/zone_a/items", "name": "mesh_create_primitive", "arguments": { "name": "BoxA2", "kind": "cube", "size": 1.0 } },
        { "group_path": "group-scenes/zone_b/items", "name": "mesh_create_primitive", "arguments": { "name": "BoxB1", "kind": "cube", "size": 1.0 } },
        { "group_path": "group-scenes/zone_c/items", "name": "mesh_create_primitive", "arguments": { "name": "BoxC1", "kind": "cube", "size": 1.0 } },
        { "group_path": "group-scenes/zone_c/items", "name": "mesh_create_primitive", "arguments": { "name": "BoxC2", "kind": "cube", "size": 1.0 } }
    ]);

    // 1. Dry-run previews affected groups without mutating scene or history.
    let dry = execute_tool_call(
        "tessel_change",
        &json!({ "targets": targets, "max_targets": 2, "dry_run": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(dry["ok"], true);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["planned_count"], 2);
    assert_eq!(dry["next_cursor"], 2);
    assert_eq!(dry["affected_groups"], json!(["group-scenes/zone_a/items"]));
    assert_eq!(scene.nodes.len(), anchor_nodes);
    assert_eq!(history.undo_len(), 0);

    // 2. Paginated execution with `gpu_rebuild_budget: 2` stops before touching 3rd distinct group (`zone_c/items`).
    let page1 = execute_tool_call(
        "tessel_change",
        &json!({ "targets": targets, "cursor": 0, "max_targets": 5, "gpu_rebuild_budget": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(page1["ok"], true);
    assert_eq!(page1["applied_count"], 3);
    assert_eq!(page1["gpu_budget_reached"], true);
    assert_eq!(page1["next_cursor"], 3);
    assert_eq!(scene.nodes.len(), anchor_nodes + 3);
    assert!(scene.render_refs[&GroupPath::new("group-scenes/zone_a/items").unwrap()].dirty);
    assert!(scene.render_refs[&GroupPath::new("group-scenes/zone_b/items").unwrap()].dirty);
    assert!(!scene.render_refs[&GroupPath::new("group-scenes/zone_c/items").unwrap()].dirty);

    // 3. Resume from `next_cursor: 3` to finish remaining 2 targets.
    let page2 = execute_tool_call(
        "tessel_change",
        &json!({ "targets": targets, "cursor": 3, "max_targets": 2, "compact": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(page2["ok"], true);
    assert_eq!(page2["applied_count"], 2);
    assert!(page2["next_cursor"].is_null());
    assert!(page2.get("results").is_none());
    assert_eq!(scene.nodes.len(), anchor_nodes + 5);
    assert!(scene.render_refs[&GroupPath::new("group-scenes/zone_c/items").unwrap()].dirty);
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 4. Atomic Delta-Journal rollback reverts entire page on error without leaving partial nodes.
    let nodes_before = scene.nodes.len();
    let undo_before = history.undo_len();
    let fail = execute_tool_call(
        "tessel_change",
        &json!({
            "targets": [
                { "group_path": "group-scenes/zone_a/items", "name": "mesh_create_primitive", "arguments": { "name": "TempOk", "kind": "cube", "size": 1.0 } },
                { "group_path": "group-scenes/zone_a/items", "name": "scene_delete_node", "arguments": { "node_id": 999999 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(fail.is_err());
    assert_eq!(scene.nodes.len(), nodes_before);
    assert_eq!(history.undo_len(), undo_before);

    // 5. Validation bounds: reject max_targets=0, max_targets=501, gpu_rebuild_budget=33, nested tessel_change.
    for bad in [
        json!({ "targets": [{ "name": "scene_inspect" }], "max_targets": 0 }),
        json!({ "targets": [{ "name": "scene_inspect" }], "max_targets": 501 }),
        json!({ "targets": [{ "name": "scene_inspect" }], "gpu_rebuild_budget": 33 }),
        json!({ "targets": [{ "name": "tessel_change", "arguments": { "targets": [] } }] }),
    ] {
        assert!(execute_tool_call("tessel_change", &bad, &mut scene, &mut history, &dir).is_err());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mf6_scene_inspect_paginated_group_scoped_and_studio_ref_bounds() {
    use tessel_core::{GroupPath, GroupTypeFile};

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let gp_showroom_main = GroupPath::studio_group("zona_f_showroom").unwrap();
    let gp_showroom = gp_showroom_main.join("pillars").unwrap();
    let gp_signage_main = GroupPath::studio_group("papan_menu_digital").unwrap();
    let gp_signage = gp_signage_main.join("screens").unwrap();
    for (main_gp, child_gp, tf, zone) in [
        (
            &gp_showroom_main,
            &gp_showroom,
            GroupTypeFile::LowPoly,
            "floor_1",
        ),
        (
            &gp_signage_main,
            &gp_signage,
            GroupTypeFile::Pixel,
            "floor_2",
        ),
    ] {
        tessel_core::Command::CreateStudioGroup {
            group_path: main_gp.clone(),
            name: main_gp.leaf().to_string(),
            type_file: tf,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        tessel_core::Command::CreateStudioGroup {
            group_path: child_gp.clone(),
            name: child_gp.leaf().to_string(),
            type_file: tf,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        scene.render_refs.get_mut(child_gp).unwrap().zone_id = zone.to_string();
    }

    // Populate 5 meshes in zona_f_showroom/pillars and 1 pixel canvas in papan_menu_digital/screens via tessel_change.
    let mut targets = Vec::new();
    for i in 0..5 {
        targets.push(json!({
            "group_path": "group-scenes/zona_f_showroom/pillars",
            "name": "mesh_create_primitive",
            "arguments": { "name": format!("Pillar_{i}"), "kind": "cube", "size": 1.0, "position": [i as f32 * 2.0, 0.0, 0.0] }
        }));
    }
    targets.push(json!({
        "group_path": "group-scenes/papan_menu_digital/screens",
        "name": "pixel_create_canvas",
        "arguments": { "name": "MenuBoard", "width": 16, "height": 16 }
    }));
    execute_tool_call(
        "tessel_change",
        &json!({ "targets": targets }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // Scoped + paginated inspect with `include_bounds: false`, `summary_only: true`, `include_palette: false`.
    let page1 = execute_tool_call(
        "scene_inspect",
        &json!({
            "group_path": "group-scenes/zona_f_showroom/pillars",
            "limit": 2,
            "offset": 0,
            "include_bounds": false,
            "summary_only": true,
            "include_palette": false
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(page1["ok"], true);
    assert!(page1.get("palette").is_none());
    let sc = &page1["scene"];
    assert_eq!(sc["total_nodes"], 10); // 4 group anchors + 5 pillars + 1 canvas
    assert_eq!(sc["filtered_nodes"], 6); // pillars child group anchor + 5 pillars
    assert_eq!(sc["returned_nodes"], 2);
    assert_eq!(sc["has_more"], true);
    assert_eq!(sc["next_offset"], 2);
    let nodes = sc["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    // `include_bounds: false` omits per-node world_bounds while `groups` carries O(1) studio/ref world_aabb.
    assert!(nodes[0].get("world_bounds").is_none());
    let groups = sc["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0]["group_path"],
        "group-scenes/zona_f_showroom/pillars"
    );
    assert_eq!(groups[0]["type_file"], "low-poly");
    assert_eq!(groups[0]["zone_id"], "floor_1");
    assert_eq!(groups[0]["member_count"], 6);
    assert!(groups[0]["world_aabb"]["max"][0].as_f64().unwrap() > 7.0);

    // Fetch final page (offset 4, limit 2 -> 2 nodes, has_more=false, next_offset=null).
    let page3 = execute_tool_call(
        "scene_inspect",
        &json!({
            "group_path": "group-scenes/zona_f_showroom/pillars",
            "limit": 2,
            "offset": 4,
            "include_bounds": false,
            "summary_only": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(page3["scene"]["returned_nodes"], 2);
    assert_eq!(page3["scene"]["has_more"], false);
    assert!(page3["scene"]["next_offset"].is_null());

    // Invalid & nonexistent group_path errors map to structured codes.
    let err_missing = execute_tool_call(
        "scene_inspect",
        &json!({ "group_path": "group-scenes/nonexistent" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err_missing.structured_code(), "RENDER_REF_NOT_FOUND");

    let err_bad = execute_tool_call(
        "scene_inspect",
        &json!({ "group_path": "../escape" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err_bad.structured_code(), "INVALID_GROUP_PATH");
}

#[test]
fn mf6_project_import_module_and_reject_nested_tesselstudio() {
    use tessel_core::{GroupPath, GroupTypeFile};
    use tessel_io::{save_asset_bundle, save_studio_bundle, SaveBundleOptions};

    let dir = std::env::temp_dir().join("tessel_mf6_import_module_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Build a standalone `.tessel` v3 asset bundle inside sandbox.
    let mut asset_scene = SceneState::new();
    let mut asset_hist = HistoryStack::new();
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "CarBody", "kind": "cube", "size": 1.0 }),
        &mut asset_scene,
        &mut asset_hist,
        &dir,
    )
    .unwrap();
    let asset_bundle_path = dir.join("sports_coupe.tessel");
    save_asset_bundle(
        &asset_bundle_path,
        &asset_scene,
        &SaveBundleOptions::default().with_asset_type_file(GroupTypeFile::MidPoly),
    )
    .unwrap();

    // Build a valid `.tesselstudio` bundle inside sandbox (must be rejected when imported into studio).
    let mut studio_src = SceneState::new();
    let gp = GroupPath::studio_group("hall").unwrap();
    tessel_core::Command::CreateStudioGroup {
        group_path: gp,
        name: "hall".to_string(),
        type_file: GroupTypeFile::LowPoly,
        transform: tessel_core::Transform::default(),
    }
    .apply(&mut studio_src)
    .unwrap();
    let studio_bundle_path = dir.join("nested.tesselstudio");
    save_studio_bundle(
        &studio_bundle_path,
        &studio_src,
        &SaveBundleOptions::default(),
    )
    .unwrap();

    // Target studio workspace.
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Import `.tessel` as main group (SO1 Opsi 1: creates MainGroup + ChildGroup).
    let imp_main = execute_tool_call(
        "project_import_module",
        &json!({
            "filename": "sports_coupe.tessel",
            "target": "studio",
            "placement": "main_group",
            "position": [2.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_main["ok"], true);
    assert_eq!(imp_main["source_kind"], "tessel_asset");
    assert_eq!(imp_main["main_group_path"], "group-scenes/sports_coupe");
    assert_eq!(imp_main["created_main_group"], true);
    assert_eq!(
        imp_main["group_path"],
        "group-scenes/sports_coupe/sports_coupe"
    );
    assert_eq!(imp_main["type_file"], "mid-poly");
    assert_eq!(imp_main["is_child_group"], true);
    let main_gp = GroupPath::studio_group("sports_coupe").unwrap();
    let child_gp = main_gp.join("sports_coupe").unwrap();
    assert!(scene.render_refs.contains_key(&main_gp));
    assert!(scene.render_refs.contains_key(&child_gp));
    let main_nid = tessel_core::NodeId(imp_main["main_group_node_id"].as_u64().unwrap());
    let child_nid = tessel_core::NodeId(imp_main["root_node_id"].as_u64().unwrap());
    assert_eq!(scene.nodes[&main_nid].kind, tessel_core::NodeKind::Group);
    assert_eq!(scene.nodes[&main_nid].parent, None);
    assert_eq!(scene.nodes[&child_nid].kind, tessel_core::NodeKind::Group);
    assert_eq!(scene.nodes[&child_nid].parent, Some(main_nid));

    // 2. Import `.tessel` as child-group beneath `group-scenes/sports_coupe` (SO1 Opsi 2).
    let imp_child = execute_tool_call(
        "project_import_module",
        &json!({
            "filename": "sports_coupe.tessel",
            "target": "studio",
            "placement": "child_of",
            "parent_group_path": "group-scenes/sports_coupe",
            "group_name": "spoiler"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_child["ok"], true);
    assert_eq!(imp_child["main_group_path"], "group-scenes/sports_coupe");
    assert_eq!(imp_child["created_main_group"], false);
    assert_eq!(imp_child["is_child_group"], true);
    assert_eq!(imp_child["group_path"], "group-scenes/sports_coupe/spoiler");

    // 2b. Explicitly targeting a ChildGroup as `parent_group_path` must fail (strict 3-level hierarchy).
    let bad_parent = execute_tool_call(
        "project_import_module",
        &json!({
            "filename": "sports_coupe.tessel",
            "target": "studio",
            "placement": "child_of",
            "parent_group_path": "group-scenes/sports_coupe/spoiler"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(bad_parent.structured_code(), "INVALID_BUNDLE_LAYOUT");

    // 2c. Explicit `group_name` + `child_group_name` on `main_group` creates custom Main & Child names.
    let imp_custom = execute_tool_call(
        "project_import_module",
        &json!({
            "filename": "sports_coupe.tessel",
            "target": "studio",
            "placement": "main_group",
            "group_name": "fleet",
            "child_group_name": "coupe_alpha"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_custom["main_group_path"], "group-scenes/fleet");
    assert_eq!(imp_custom["created_main_group"], true);
    assert_eq!(imp_custom["group_path"], "group-scenes/fleet/coupe_alpha");
    assert_eq!(imp_custom["is_child_group"], true);
    history.undo(&mut scene).unwrap();
    assert!(!scene
        .render_refs
        .contains_key(&GroupPath::studio_group("fleet").unwrap()));

    // Undo cleanly removes the child-group import.
    history.undo(&mut scene).unwrap();
    assert!(!scene
        .render_refs
        .contains_key(&GroupPath::new("group-scenes/sports_coupe/spoiler").unwrap()));

    // 3. Reject nested `.tesselstudio` import with UNSUPPORTED_NESTED_STUDIO_IMPORT.
    let nested_err = execute_tool_call(
        "project_import_module",
        &json!({ "filename": "nested.tesselstudio", "target": "studio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(
        nested_err.structured_code(),
        "UNSUPPORTED_NESTED_STUDIO_IMPORT"
    );

    // 4. Reject path traversal & high-poly type_file.
    let trav_err = execute_tool_call(
        "project_import_module",
        &json!({ "filename": "../outside.tessel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(trav_err.structured_code(), "EXPORT_PATH_DENIED");

    let hp_err = execute_tool_call(
        "project_import_module",
        &json!({ "filename": "sports_coupe.tessel", "type_file": "high-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(hp_err.structured_code(), "INVALID_GROUP_TYPE_FILE");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mf6_project_convert_legacy_with_backup_and_open_after() {
    let dir = std::env::temp_dir().join("tessel_mf6_convert_legacy_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Write a legacy v1/v2 ZIP+JSON `.tessel` file directly via `encode_tessel_project`
    // (`project_save` now writes Schema v3 modular directory bundles).
    let mut legacy_scene = SceneState::new();
    let mut legacy_hist = HistoryStack::new();
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "LegacyCrate", "kind": "cube", "size": 1.0 }),
        &mut legacy_scene,
        &mut legacy_hist,
        &dir,
    )
    .unwrap();
    let legacy_bytes = tessel_io::encode_tessel_project(&legacy_scene).unwrap();
    std::fs::write(dir.join("legacy_crate.tessel"), &legacy_bytes).unwrap();
    assert!(dir.join("legacy_crate.tessel").is_file());

    // Convert legacy archive into v3 bundle + .bak backup and open it into a fresh scene.
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let res = execute_tool_call(
        "project_convert_legacy",
        &json!({
            "filename": "legacy_crate.tessel",
            "create_backup": true,
            "cleanup_palette": true,
            "type_file": "low-poly",
            "open_after": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["target_kind"], "asset");
    assert_eq!(res["opened"], true);
    assert!(res["backup_path"].as_str().is_some());
    assert!(dir.join("legacy_crate.tessel.bak").is_file());
    assert!(dir.join("legacy_crate.tessel").is_dir());
    assert_eq!(scene.nodes.len(), 1);
    assert_eq!(
        scene.standalone_asset_type_file_lock(),
        Some(tessel_core::GroupTypeFile::LowPoly)
    );

    // Path traversal rejected.
    let trav = execute_tool_call(
        "project_convert_legacy",
        &json!({ "filename": "../escape.tessel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(trav.structured_code(), "EXPORT_PATH_DENIED");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mf6_viewport_set_view_renderer_locks_all_mutating_mcp_tools() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Floor", "kind": "cube", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let floor_id = created["node_id"].as_u64().unwrap();

    // Enable strict read-only View Renderer mode with Spawn Character Helper.
    let on = execute_tool_call(
        "viewport_set_view_renderer",
        &json!({ "active": true, "helper": "spawn_character_helper" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(on["ok"], true);
    assert_eq!(on["active"], true);
    assert_eq!(on["read_only"], true);
    assert_eq!(on["active_helper"], "spawn_character_helper");

    // Read-only tools remain accessible while locked.
    assert!(execute_tool_call("scene_inspect", &json!({}), &mut scene, &mut history, &dir).is_ok());
    assert!(execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": floor_id }),
        &mut scene,
        &mut history,
        &dir
    )
    .is_ok());
    assert!(execute_tool_call(
        "camera_list_bookmarks",
        &json!({}),
        &mut scene,
        &mut history,
        &dir
    )
    .is_ok());
    assert!(execute_tool_call(
        "project_checkpoint",
        &json!({ "action": "list" }),
        &mut scene,
        &mut history,
        &dir
    )
    .is_ok());

    // Mutating MCP tools are ALL strictly blocked with VIEW_RENDERER_READ_ONLY.
    let blocked_calls = [
        (
            "mesh_create_primitive",
            json!({ "name": "Blocked", "kind": "cube" }),
        ),
        (
            "scene_set_node_transform",
            json!({ "node_id": floor_id, "position": [1.0, 0.0, 0.0] }),
        ),
        ("scene_delete_node", json!({ "node_id": floor_id })),
        (
            "palette_set_color",
            json!({ "palette_index": 5, "hex": "#FF0000" }),
        ),
        ("history_undo", json!({})),
        ("project_new", json!({ "mode": "voxel" })),
        (
            "project_checkpoint",
            json!({ "action": "save", "name": "blocked" }),
        ),
        (
            "project_import_module",
            json!({ "filename": "missing.glb" }),
        ),
        (
            "project_convert_legacy",
            json!({ "filename": "missing.tessel", "open_after": true }),
        ),
        (
            "tessel_change",
            json!({ "targets": [{ "name": "mesh_create_primitive", "arguments": { "name": "X" } }], "dry_run": true }),
        ),
        (
            "tessel_change",
            json!({ "targets": [{ "name": "mesh_create_primitive", "arguments": { "name": "X" } }] }),
        ),
        (
            "scene_batch",
            json!({ "calls": [{ "name": "mesh_create_primitive", "arguments": { "name": "X" } }] }),
        ),
    ];
    for (tool, args) in blocked_calls {
        let err = execute_tool_call(tool, &args, &mut scene, &mut history, &dir).unwrap_err();
        assert_eq!(
            err.structured_code(),
            "VIEW_RENDERER_READ_ONLY",
            "expected VIEW_RENDERER_READ_ONLY for tool '{tool}'"
        );
    }

    // character_sample_pose is read-only and allowed while View Renderer is active (RA-10).
    assert!(super::guards::is_allowed_in_view_renderer(
        "character_sample_pose",
        &json!({ "clip_name": "Idle", "time_secs": 0.0 })
    ));

    // Switch helper while still active, then disable View Renderer.
    let switched = execute_tool_call(
        "viewport_set_view_renderer",
        &json!({ "helper": "camera_walk_noclip" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(switched["active"], true);
    assert_eq!(switched["active_helper"], "camera_walk_noclip");

    let off = execute_tool_call(
        "viewport_set_view_renderer",
        &json!({ "active": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(off["active"], false);
    assert_eq!(off["read_only"], false);

    // Mutations succeed again after exiting View Renderer.
    assert!(execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "AfterUnlock", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
}

#[test]
fn mf6_type_file_guard_enforces_medium_and_poly_tier_limits_across_mcp_tools() {
    use tessel_core::{GroupPath, GroupTypeFile, RenderRefEntry};

    let dir = std::env::temp_dir();

    // 1. Standalone `.tessel` locked to `pixel` (`group-scene`).
    let mut pixel_scene = SceneState::new();
    let mut pixel_hist = HistoryStack::new();
    pixel_scene.render_refs.insert(
        GroupPath::single_asset_root(),
        RenderRefEntry::new(GroupPath::single_asset_root(), GroupTypeFile::Pixel),
    );
    let px = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "Sprite", "width": 16, "height": 16 }),
        &mut pixel_scene,
        &mut pixel_hist,
        &dir,
    )
    .unwrap();
    let px_id = px["node_id"].as_u64().unwrap();
    assert!(pixel_scene.render_refs[&GroupPath::single_asset_root()]
        .member_node_ids
        .contains(&NodeId(px_id)));

    // Cross-medium creation & conversion rejected in standalone pixel `.tessel`.
    for (tool, args) in [
        (
            "mesh_create_primitive",
            json!({ "name": "BadCube", "kind": "cube" }),
        ),
        ("voxel_create_volume", json!({ "name": "BadVoxel" })),
        (
            "pixel_convert_to_voxel",
            json!({ "node_id": px_id, "depth": 1, "name": "BadConv" }),
        ),
    ] {
        let err =
            execute_tool_call(tool, &args, &mut pixel_scene, &mut pixel_hist, &dir).unwrap_err();
        assert_eq!(
            err.structured_code(),
            "GROUP_TYPE_MISMATCH",
            "expected GROUP_TYPE_MISMATCH for '{tool}' inside standalone pixel asset"
        );
    }

    // 2. `.tesselstudio` with `low-poly` vs `mid-poly` vs `voxel` groups.
    let mut studio = SceneState::new();
    let mut hist = HistoryStack::new();
    for (mname, cname, tf) in [
        ("arch_low", "walls", GroupTypeFile::LowPoly),
        ("hero_mid", "heroes", GroupTypeFile::MidPoly),
        ("props_vox", "crates", GroupTypeFile::Voxel),
    ] {
        let mgp = GroupPath::studio_group(mname).unwrap();
        let cgp = mgp.join(cname).unwrap();
        tessel_core::Command::CreateStudioGroup {
            group_path: mgp,
            name: mname.to_string(),
            type_file: tf,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut studio)
        .unwrap();
        tessel_core::Command::CreateStudioGroup {
            group_path: cgp,
            name: cname.to_string(),
            type_file: tf,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut studio)
        .unwrap();
    }

    let res = execute_tool_call(
        "tessel_change",
        &json!({
            "targets": [
                { "group_path": "group-scenes/arch_low/walls", "name": "mesh_create_primitive", "arguments": { "name": "LowWall", "kind": "cube", "size": 1.0 } },
                { "group_path": "group-scenes/hero_mid/heroes", "name": "mesh_create_primitive", "arguments": { "name": "MidHero", "kind": "cube", "size": 1.0 } },
                { "group_path": "group-scenes/props_vox/crates", "name": "voxel_create_volume", "arguments": { "name": "VoxCrate" } }
            ]
        }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .unwrap();
    let low_id = res["results"][0]["node_id"].as_u64().unwrap();
    let mid_id = res["results"][1]["node_id"].as_u64().unwrap();
    let vox_id = res["results"][2]["node_id"].as_u64().unwrap();

    // Pure `low-poly` group blocks dense sculpt & smooth subdivide.
    let sculpt_low = execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": low_id, "brush": "inflate", "center": [0.0, 0.5, 0.0], "radius": 0.5, "strength": 0.3 }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .unwrap_err();
    assert_eq!(sculpt_low.structured_code(), "GROUP_TYPE_MISMATCH");

    let subdiv_low = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": low_id, "levels": 1 }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .unwrap_err();
    assert_eq!(subdiv_low.structured_code(), "GROUP_TYPE_MISMATCH");

    // Reparenting a VoxelVolume under a LowPoly group node is rejected.
    let reparent_err = execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": vox_id, "parent_node_id": low_id }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .unwrap_err();
    assert_eq!(reparent_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // `mid-poly` group allows sculpt & smooth_subdivide up to 2 levels, rejects level 3.
    assert!(execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": mid_id, "brush": "inflate", "center": [0.0, 0.5, 0.0], "radius": 0.5, "strength": 0.3 }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .is_ok());
    assert!(execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": mid_id, "levels": 1 }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .is_ok());
    let subdiv_mid_3 = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": mid_id, "levels": 3 }),
        &mut studio,
        &mut hist,
        &dir,
    )
    .unwrap_err();

    assert_eq!(subdiv_mid_3.structured_code(), "GROUP_TYPE_MISMATCH");
}

#[test]
fn f3_mcp_mesh_import_mesh_create_and_batch_enforce_studio_3_level_hierarchy() {
    let dir = std::env::temp_dir().join("tessel_f3_studio_mcp_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Prepare a small .obj file inside sandbox.
    let obj_path = dir.join("crate_unit.obj");
    std::fs::write(&obj_path, "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n").unwrap();

    // 1. In a Studio workspace with no ChildGroup selected, mesh_create_primitive is rejected at root.
    let mut studio = SceneState::new();
    studio.studio_workspace = true;
    let mut history = HistoryStack::new();
    let create_err = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "LooseMesh", "kind": "cube", "size": 1.0 }),
        &mut studio,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(create_err.structured_code(), "STUDIO_HIERARCHY_VIOLATION");

    // 2. mesh_import in a Studio workspace automatically wraps into MainGroup -> ChildGroup -> Object!
    let imp = execute_tool_call(
        "mesh_import",
        &json!({ "filename": "crate_unit.obj", "name": "CrateUnit" }),
        &mut studio,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp["ok"], true);
    assert_eq!(imp["main_group_path"], "group-scenes/crateunit");
    assert_eq!(imp["group_path"], "group-scenes/crateunit/crateunit");
    assert!(tessel_core::validate_studio_hierarchy(&studio).is_ok());

    // 3. With the newly imported mesh/ChildGroup selected, mesh_create_primitive places the new mesh
    //    inside the active ChildGroup (maintaining strict 3-level invariant) and Undo/Redo works!
    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "SubProp", "kind": "cube", "size": 0.5 }),
        &mut studio,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(created["ok"], true);
    assert!(tessel_core::validate_studio_hierarchy(&studio).is_ok());
    history.undo(&mut studio).unwrap();
    assert!(tessel_core::validate_studio_hierarchy(&studio).is_ok());
    history.redo(&mut studio).unwrap();
    assert!(tessel_core::validate_studio_hierarchy(&studio).is_ok());

    // 4. Batch runner saving to `.tesselstudio` wraps loose assets into valid 3-level hierarchy on disk.
    let batch_out = dir.join("batch_scene.tesselstudio");
    let cfg = crate::batch::BatchConfig {
        open_path: None,
        operations: vec![crate::batch::BatchOperation {
            tool: "mesh_create_primitive".into(),
            args: json!({ "name": "BatchCube", "kind": "cube", "size": 1.0 }),
        }],
        save_path: Some(batch_out.clone()),
        save_format: crate::batch::BatchSaveFormat::Auto,
        export_dir: dir.clone(),
        export_filename: None,
        export_preset: tessel_io::ExportPreset::Godot4,
    };
    let report = crate::batch::run_batch(&cfg).unwrap();
    assert_eq!(report.operations_executed, 1);
    let loaded = tessel_io::load_studio_bundle(&batch_out).unwrap();
    assert!(tessel_core::validate_studio_hierarchy(&loaded.scene).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c3a_smart_material_noise_patterns_triplanar_and_pbr_presets_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_c3a_mcp_test");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. palette_list_presets exposes all 5 built-in PBR presets (and works under View Renderer lock).
    let list_res = execute_tool_call(
        "palette_list_presets",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("palette_list_presets");
    assert_eq!(list_res["count"], json!(5));
    let preset_names: Vec<&str> = list_res["presets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["preset"].as_str())
        .collect();
    assert_eq!(
        preset_names,
        vec![
            "stone_weathered",
            "terracotta",
            "dark_iron",
            "organic_matte",
            "water"
        ]
    );

    // 2. palette_set_color & palette_set_material support built-in PBR presets + explicit overrides.
    let iron_pal = execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 30, "preset": "dark_iron" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("palette_set_color dark_iron");
    assert!(iron_pal["metallic"].as_f64().unwrap() >= 0.85);
    assert!(iron_pal["roughness"].as_f64().unwrap() <= 0.45);

    let water_pal = execute_tool_call(
        "palette_set_material",
        &json!({ "palette_index": 30, "preset": "water", "roughness": 0.12 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("palette_set_material water with override");
    assert!(water_pal["transmission"].as_f64().unwrap() >= 0.8);
    assert!((water_pal["roughness"].as_f64().unwrap() - 0.12).abs() < 1e-4);

    // Reject unknown preset strictly.
    assert!(execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 31, "preset": "unobtanium" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 3. Create target cube & test mesh_fill_smart_material with noise + auto-normal + triplanar + preset.
    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "WallMaria", "kind": "cube", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create cube");
    let wall_id = created["node_id"].as_u64().unwrap();

    let sm_res = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({
            "node_id": wall_id,
            "preset": "stone_weathered",
            "noise_kind": "stone_grain",
            "noise_scale": 6.0,
            "noise_strength": 0.5,
            "bump_strength": 1.3,
            "triplanar": true,
            "enable_gpu_triplanar": true,
            "triplanar_scale": 2.0,
            "resolution": 64,
            "samples": 8
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("mesh_fill_smart_material with noise & triplanar");
    assert_eq!(sm_res["ok"], json!(true));
    assert_eq!(sm_res["normal_attached"], json!(true));
    assert_eq!(sm_res["ao_attached"], json!(true));
    assert_eq!(sm_res["noise_kind"], json!("stone_grain"));
    assert_eq!(sm_res["triplanar"], json!(true));
    assert_eq!(sm_res["gpu_triplanar"], json!(true));
    {
        let m = &scene.lowpoly_meshes[&NodeId(wall_id)];
        assert!(m.texture.is_some());
        assert!(m.normal_map.is_some());
        assert!(m.ao_map.is_some());
        assert!(m.material.triplanar_mapping);
        assert!((m.material.triplanar_scale - 2.0).abs() < 1e-4);
        assert!((m.material.roughness - 0.90).abs() < 1e-4);
    }

    // Single undo reverts albedo, normal, AO, and material atomically.
    history.undo(&mut scene).expect("undo smart material");
    {
        let m = &scene.lowpoly_meshes[&NodeId(wall_id)];
        assert!(m.texture.is_none());
        assert!(m.normal_map.is_none());
        assert!(m.ao_map.is_none());
        assert!(!m.material.triplanar_mapping);
    }

    // 4. Test mesh_fill_pattern across all 4 patterns + GPU triplanar + atomic undo.
    for pat in ["brick", "shingles", "cobblestone", "stripes"] {
        let pat_res = execute_tool_call(
            "mesh_fill_pattern",
            &json!({
                "node_id": wall_id,
                "pattern": pat,
                "primary_hex": "#B25C3E",
                "secondary_hex": "#8F4830",
                "mortar_hex": "#332E2C",
                "repeat_x": 4.0,
                "repeat_y": 4.0,
                "bump_strength": 1.4,
                "resolution": 64,
                "gpu_triplanar": true,
                "triplanar_scale": 1.5
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap_or_else(|e| panic!("mesh_fill_pattern '{pat}' failed: {e}"));
        assert_eq!(pat_res["ok"], json!(true));
        assert_eq!(pat_res["pattern"], json!(pat));
        assert_eq!(pat_res["normal_attached"], json!(true));
        assert_eq!(pat_res["gpu_triplanar"], json!(true));
    }
    assert!(scene.lowpoly_meshes[&NodeId(wall_id)].texture.is_some());
    assert!(scene.lowpoly_meshes[&NodeId(wall_id)].normal_map.is_some());
    assert!(
        scene.lowpoly_meshes[&NodeId(wall_id)]
            .material
            .triplanar_mapping
    );

    // Reject invalid pattern / invalid noise_kind.
    assert!(execute_tool_call(
        "mesh_fill_pattern",
        &json!({ "node_id": wall_id, "pattern": "polka_dots" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());
    assert!(execute_tool_call(
        "mesh_fill_smart_material",
        &json!({ "node_id": wall_id, "noise_kind": "lava" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // 5. mesh_set_material preset + triplanar params.
    let mat_res = execute_tool_call(
        "mesh_set_material",
        &json!({
            "node_id": wall_id,
            "preset": "organic_matte",
            "triplanar_mapping": true,
            "triplanar_scale": 3.5,
            "triplanar_sharpness": 6.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("mesh_set_material organic_matte + triplanar");
    assert_eq!(mat_res["preset"], json!("organic_matte"));
    assert_eq!(mat_res["triplanar_mapping"], json!(true));
    assert!((mat_res["wrap_sss_strength"].as_f64().unwrap() - 0.35).abs() < 1e-4);
    assert!((mat_res["triplanar_scale"].as_f64().unwrap() - 3.5).abs() < 1e-4);

    // 6. View Renderer read-only guard: palette_list_presets allowed, mesh_fill_pattern blocked.
    scene.view_renderer.active = true;
    assert!(execute_tool_call(
        "palette_list_presets",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
    let vr_err = execute_tool_call(
        "mesh_fill_pattern",
        &json!({ "node_id": wall_id, "pattern": "brick" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(vr_err.structured_code(), "VIEW_RENDERER_READ_ONLY");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_d1b_array_linear_radial_and_scene_scatter_mcp_roundtrip_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_d1b_array_scatter_mcp_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. mesh_array_linear in instances, nodes, and merge modes + Undo
    let p1 = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Pillar", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pillar_id = p1["node_id"].as_u64().unwrap();

    let lin_inst = execute_tool_call(
        "mesh_array_linear",
        &json!({ "node_id": pillar_id, "count": 5, "offset": [2.0, 0.0, 0.0], "mode": "instances" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lin_inst["ok"], json!(true));
    assert_eq!(lin_inst["extra_instances"], json!(4));
    assert_eq!(scene.mesh_instances[&NodeId(pillar_id)].len(), 4);
    history.undo(&mut scene).unwrap();
    assert!(!scene.mesh_instances.contains_key(&NodeId(pillar_id)));

    let lin_nodes = execute_tool_call(
        "mesh_array_linear",
        &json!({ "node_id": pillar_id, "count": 3, "offset": [0.0, 0.0, 3.0], "mode": "nodes" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lin_nodes["created_node_ids"].as_array().unwrap().len(), 2);
    assert_eq!(scene.nodes.len(), 3);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes.len(), 1);

    let orig_faces = scene.lowpoly_meshes[&NodeId(pillar_id)].faces.len();
    let lin_merge = execute_tool_call(
        "mesh_array_linear",
        &json!({ "node_id": pillar_id, "count": 3, "offset": [1.5, 0.0, 0.0], "mode": "merge" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lin_merge["faces"], json!(orig_faces * 3));
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(pillar_id)].faces.len(),
        orig_faces
    );

    // 2. mesh_array_radial (12 pillars on 10m arc, aligned to arc) + Undo
    let rad = execute_tool_call(
        "mesh_array_radial",
        &json!({
            "node_id": pillar_id,
            "count": 12,
            "radius": 10.0,
            "center": [0.0, 0.0, 0.0],
            "start_angle_deg": 0.0,
            "angle_deg": 180.0,
            "axis": "y",
            "align_to_arc": true,
            "mode": "instances"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(rad["ok"], json!(true));
    assert_eq!(rad["extra_instances"], json!(11));
    assert_eq!(scene.mesh_instances[&NodeId(pillar_id)].len(), 11);
    assert!((scene.nodes[&NodeId(pillar_id)].transform.translation.x - 10.0).abs() < 1e-4);
    history.undo(&mut scene).unwrap();
    assert!(!scene.mesh_instances.contains_key(&NodeId(pillar_id)));

    // 3. scene_scatter in disc & along curve with min_spacing, random_rotation, scale_jitter + Undo
    let template_tr_before = scene.nodes[&NodeId(pillar_id)].transform;
    let scat_disc = execute_tool_call(
        "scene_scatter",
        &json!({
            "node_id": pillar_id,
            "count": 10,
            "center": [0.0, 0.0, 0.0],
            "radius": 8.0,
            "min_spacing": 1.2,
            "random_rotation": true,
            "scale_jitter": 0.2,
            "seed": 99,
            "mode": "instances"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(scat_disc["ok"], json!(true));
    assert_eq!(scat_disc["placed_count"], json!(10));
    assert_eq!(scat_disc["keep_template_transform"], json!(true));
    assert_eq!(scene.mesh_instances[&NodeId(pillar_id)].len(), 10);
    assert_eq!(
        scene.nodes[&NodeId(pillar_id)].transform,
        template_tr_before,
        "scatter instances mode must preserve source template node transform by default (#15)"
    );
    history.undo(&mut scene).unwrap();

    let scat_curve = execute_tool_call(
        "scene_scatter",
        &json!({
            "node_id": pillar_id,
            "count": 4,
            "curve_points": [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            "curve_width": 0.4,
            "min_spacing": 0.8,
            "seed": 7,
            "mode": "nodes",
            "name_prefix": "Debris"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(scat_curve["placed_count"], json!(4));
    assert_eq!(scat_curve["created_node_ids"].as_array().unwrap().len(), 4);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes.len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_d1c_and_d1d_loop_cut_noise_autosmooth_modifiers_spatial_filter_and_proportional_mcp() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_d1c_d1d_mcp_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Tower", "kind": "cube", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();

    // 1. D1c: mesh_loop_cut (2 horizontal cuts along Y) + Undo/Redo
    let lc = execute_tool_call(
        "mesh_loop_cut",
        &json!({ "node_id": node_id, "axis": "y", "cuts": 2, "factor": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lc["ok"], json!(true));
    assert_eq!(lc["split_faces"], json!(4));
    assert_eq!(lc["faces"], json!(14));
    assert_eq!(lc["closed_loop"], json!(true));
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&NodeId(node_id)].faces.len(), 6);
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&NodeId(node_id)].faces.len(), 14);

    // 2. D1c: mesh_displace_noise (simplex, normal, filtered by y_range) + Undo
    let verts_before = scene.lowpoly_meshes[&NodeId(node_id)].vertices.clone();
    let disp = execute_tool_call(
        "mesh_displace_noise",
        &json!({
            "node_id": node_id,
            "noise_type": "simplex",
            "direction": "normal",
            "strength": 0.2,
            "scale": 1.8,
            "octaves": 3,
            "seed": 11,
            "y_range": [0.5, 2.5]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(disp["ok"], json!(true));
    assert_eq!(disp["noise_type"], json!("simplex"));
    assert_ne!(
        scene.lowpoly_meshes[&NodeId(node_id)].vertices,
        verts_before
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(node_id)].vertices,
        verts_before
    );

    // 3. D1c: mesh_set_shading with auto_smooth_angle_deg + null clear + Undo
    let sh = execute_tool_call(
        "mesh_set_shading",
        &json!({ "node_id": node_id, "auto_smooth_angle_deg": 42.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sh["smooth"], json!(true));
    assert!((sh["auto_smooth_angle_deg"].as_f64().unwrap() - 42.0).abs() < 1e-4);
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(node_id)].auto_smooth_angle_deg,
        Some(42.0)
    );
    history.undo(&mut scene).unwrap();
    assert!(!scene.lowpoly_meshes[&NodeId(node_id)].smooth_shading);
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(node_id)].auto_smooth_angle_deg,
        None
    );

    // 4. D1d: Modifier stack MCP (add, list, remove, apply + Undo + View Renderer guard)
    execute_tool_call(
        "mesh_add_modifier",
        &json!({ "node_id": node_id, "kind": "bevel", "width": 0.1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_add_modifier",
        &json!({ "node_id": node_id, "kind": "solidify", "thickness": 0.05 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // View Renderer allows mesh_list_modifiers (read-only) but blocks mesh_remove_modifier
    scene.view_renderer.active = true;
    let listed = execute_tool_call(
        "mesh_list_modifiers",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(listed["modifier_count"], json!(2));
    assert_eq!(listed["modifiers"][0]["kind"], json!("bevel"));
    assert_eq!(listed["modifiers"][1]["kind"], json!("solidify"));
    let vr_rem = execute_tool_call(
        "mesh_remove_modifier",
        &json!({ "node_id": node_id, "index": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(vr_rem.structured_code(), "VIEW_RENDERER_READ_ONLY");
    scene.view_renderer.active = false;

    let rem = execute_tool_call(
        "mesh_remove_modifier",
        &json!({ "node_id": node_id, "index": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(rem["modifier_count"], json!(1));

    let faces_before_apply = scene.lowpoly_meshes[&NodeId(node_id)].faces.len();
    let app = execute_tool_call(
        "mesh_apply_modifiers",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(app["applied_count"], json!(1));
    assert_eq!(app["faces"], json!(faces_before_apply * 2));
    assert!(scene.lowpoly_meshes[&NodeId(node_id)].modifiers.is_empty());
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&NodeId(node_id)].modifiers.len(), 1);
    // Remove remaining modifier cleanly before testing spatial filters
    execute_tool_call(
        "mesh_remove_modifier",
        &json!({ "node_id": node_id, "index": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 5. D1d: Spatial Face/Vertex Filter across inspect, set_face_material, extrude_face, list_vertices
    let insp = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": node_id, "facing": "+y" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(insp["matched_face_count"], json!(1));

    let mat_top = execute_tool_call(
        "mesh_set_face_material",
        &json!({ "node_id": node_id, "normal_dir": [0.0, 1.0, 0.0], "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mat_top["faces_updated"], json!(1));

    let ext_top = execute_tool_call(
        "mesh_extrude_face",
        &json!({ "node_id": node_id, "facing": "+y", "distance": 0.5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ext_top["extruded_count"], json!(1));

    let top_verts = execute_tool_call(
        "mesh_list_vertices",
        &json!({ "node_id": node_id, "y_range": [2.4, 2.6] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(top_verts["matched_vertex_count"], json!(4));

    // 6. D1d: Proportional Editing on mesh_move_vertices (falloff_radius + falloff_type) + Undo
    let mv = execute_tool_call(
        "mesh_move_vertices",
        &json!({
            "node_id": node_id,
            "y_range": [2.4, 2.6],
            "delta": [0.0, 0.4, 0.0],
            "falloff_radius": 1.2,
            "falloff_type": "smooth"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mv["ok"], json!(true));
    assert_eq!(mv["falloff_type"], json!("smooth"));
    // Top 4 vertices + neighboring ring within 1.2m must both be affected (> 4)
    assert!(mv["affected_vertices"].as_u64().unwrap() > 4);
    history.undo(&mut scene).unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_d2a_csg_boolean_bridge_stitch_and_live_symmetry_mirror_x_mcp_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_d2a_csg_bridge_mirror_mcp_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. CSG Boolean Difference (Wall minus Gate cutter) + Undo/Redo + output_name Union/Intersection
    let wall = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Wall", "kind": "cube", "size": [4.0, 4.0, 1.0], "palette_index": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let wall_id = wall["node_id"].as_u64().unwrap();

    let gate = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "GateCutter", "kind": "cube", "size": [1.5, 2.5, 2.0], "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let gate_id = gate["node_id"].as_u64().unwrap();

    // Create a non-destructive Intersection copy first via output_name
    let inter = execute_tool_call(
        "mesh_boolean",
        &json!({
            "operation": "intersection",
            "target_node_name": "Wall",
            "operand_node_name": "GateCutter",
            "output_name": "GateIntersection"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inter["ok"], json!(true));
    assert_eq!(inter["operation"], json!("intersection"));
    assert_eq!(inter["deleted_operand"], json!(false));
    assert_eq!(inter["non_manifold_edges"], json!(0));
    assert_eq!(inter["is_watertight"], json!(true));
    assert_eq!(scene.nodes.len(), 3);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes.len(), 2);

    // Cut doorway in-place on Wall (deletes GateCutter by default) + Undo restores GateCutter & Wall
    let diff = execute_tool_call(
        "mesh_boolean",
        &json!({
            "operation": "difference",
            "target_node_id": wall_id,
            "operand_node_id": gate_id
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(diff["ok"], json!(true));
    assert_eq!(diff["deleted_operand"], json!(true));
    assert_eq!(diff["non_manifold_edges"], json!(0));
    assert_eq!(diff["boundary_edges"], json!(0));
    assert_eq!(diff["is_watertight"], json!(true));
    assert!(!scene.nodes.contains_key(&NodeId(gate_id)));
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.contains_key(&NodeId(gate_id)));
    assert_eq!(scene.lowpoly_meshes[&NodeId(wall_id)].faces.len(), 6);

    // Union Wall + GateCutter
    let uni = execute_tool_call(
        "mesh_boolean",
        &json!({
            "operation": "union",
            "target_node_id": wall_id,
            "operand_node_id": gate_id,
            "delete_operand": false
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(uni["ok"], json!(true));
    assert_eq!(uni["non_manifold_edges"], json!(0));
    assert_eq!(uni["is_watertight"], json!(true));
    assert!(scene.nodes.contains_key(&NodeId(gate_id)));
    history.undo(&mut scene).unwrap();

    // View Renderer read-only guard blocks mesh_boolean and mesh_bridge
    scene.view_renderer.active = true;
    let vr_bool = execute_tool_call(
        "mesh_boolean",
        &json!({
            "operation": "union",
            "target_node_id": wall_id,
            "operand_node_id": gate_id
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(vr_bool.structured_code(), "VIEW_RENDERER_READ_ONLY");
    let vr_bridge = execute_tool_call(
        "mesh_bridge",
        &json!({
            "mode": "edge_loop",
            "target_node_id": wall_id,
            "other_node_id": gate_id
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(vr_bridge.structured_code(), "VIEW_RENDERER_READ_ONLY");
    scene.view_renderer.active = false;

    // 2. mesh_bridge: Edge-Loop bridge & Voxel-Remesh organic smooth union (Neck + Head) + Undo
    let neck = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Neck", "kind": "cylinder", "size": 1.0, "palette_index": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let neck_id = neck["node_id"].as_u64().unwrap();
    let head = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Head", "kind": "sphere", "size": 1.2, "position": [0.0, 1.3, 0.0], "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let head_id = head["node_id"].as_u64().unwrap();

    let edge_bridge = execute_tool_call(
        "mesh_bridge",
        &json!({
            "mode": "edge_loop",
            "target_node_name": "Neck",
            "other_node_name": "Head",
            "segments": 3,
            "smoothness": 0.4,
            "smooth_iterations": 1,
            "output_name": "BridgedHeadNeck"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(edge_bridge["ok"], json!(true));
    assert_eq!(edge_bridge["mode"], json!("edge_loop"));
    assert_eq!(edge_bridge["non_manifold_edges"], json!(0));
    assert_eq!(edge_bridge["is_watertight"], json!(true));
    history.undo(&mut scene).unwrap();

    let voxel_bridge = execute_tool_call(
        "mesh_bridge",
        &json!({
            "mode": "voxel_remesh",
            "target_node_id": neck_id,
            "other_node_id": head_id,
            "resolution": 18,
            "blend_radius": 0.12,
            "smooth_iterations": 2,
            "delete_other": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(voxel_bridge["ok"], json!(true));
    assert_eq!(voxel_bridge["mode"], json!("voxel_remesh"));
    assert_eq!(voxel_bridge["deleted_other"], json!(true));
    assert_eq!(voxel_bridge["non_manifold_edges"], json!(0));
    assert_eq!(voxel_bridge["boundary_edges"], json!(0));
    assert_eq!(voxel_bridge["is_watertight"], json!(true));
    assert!(!scene.nodes.contains_key(&NodeId(head_id)));
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.contains_key(&NodeId(head_id)));

    // 3. Live Symmetry `mirror_x: true` on mesh_extrude_face, mesh_inset_face, and mesh_move_vertices
    let sym = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "SymCube", "kind": "cube", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let sym_id = sym["node_id"].as_u64().unwrap();

    // Extrude +X face with mirror_x: true -> expands both +X and -X symmetrically
    let ext = execute_tool_call(
        "mesh_extrude_face",
        &json!({ "node_id": sym_id, "facing": "+x", "distance": 0.5, "mirror_x": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ext["ok"], json!(true));
    assert_eq!(ext["mirror_x"], json!(true));
    assert_eq!(ext["extruded_count"], json!(2));
    let (mn, mx) = scene.lowpoly_meshes[&NodeId(sym_id)].bounds();
    assert!((mx.x - 1.5).abs() < 1e-4);
    assert!((mn.x - (-1.5)).abs() < 1e-4);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&NodeId(sym_id)].faces.len(), 6);

    // Inset +X face with mirror_x: true -> insets both +X and -X faces
    let ins = execute_tool_call(
        "mesh_inset_face",
        &json!({ "node_id": sym_id, "facing": "+x", "factor": 0.3, "mirror_x": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ins["ok"], json!(true));
    assert_eq!(ins["mirror_x"], json!(true));
    assert_eq!(ins["inset_count"], json!(2));
    assert_eq!(scene.lowpoly_meshes[&NodeId(sym_id)].faces.len(), 14);
    history.undo(&mut scene).unwrap();

    // Move one +X vertex with mirror_x: true + proportional falloff -> symmetric left/right deformation
    let pos_v = scene.lowpoly_meshes[&NodeId(sym_id)]
        .vertices
        .iter()
        .position(|v| v.x > 0.9 && v.y > 1.9 && v.z > 0.9)
        .unwrap();
    let mv_sym = execute_tool_call(
        "mesh_move_vertices",
        &json!({
            "node_id": sym_id,
            "vertex_ids": [pos_v],
            "delta": [0.3, 0.2, 0.0],
            "mirror_x": true,
            "falloff_radius": 1.2,
            "falloff_type": "smooth"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mv_sym["ok"], json!(true));
    assert_eq!(mv_sym["mirror_x"], json!(true));
    assert_eq!(mv_sym["vertex_ids"].as_array().unwrap().len(), 2);
    let (mn2, mx2) = scene.lowpoly_meshes[&NodeId(sym_id)].bounds();
    assert!((mx2.x - 1.3).abs() < 1e-4);
    assert!((mn2.x - (-1.3)).abs() < 1e-4);
    history.undo(&mut scene).unwrap();
    let (mn3, mx3) = scene.lowpoly_meshes[&NodeId(sym_id)].bounds();
    assert!((mx3.x - 1.0).abs() < 1e-4);
    assert!((mn3.x - (-1.0)).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn d2b_sculpt_brushes_soft_paint_organic_voxel_remesh_and_billboard_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_d2b_roundtrip_test");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    scene.active_mode = tessel_core::AppMode::Poly;

    // 1. New sculpt brushes: flatten, pinch, draw_sharp (+ undo)
    let sph = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "TitanHead", "kind": "sphere", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let head_id = sph["node_id"].as_u64().unwrap();
    let orig_verts = scene.lowpoly_meshes[&NodeId(head_id)].vertices.clone();

    for brush in ["flatten", "pinch", "draw_sharp"] {
        let res = execute_tool_call(
            "mesh_sculpt_stroke",
            &json!({
                "node_id": head_id,
                "brush": brush,
                "center": [0.4, 1.5, 0.4],
                "normal": [0.0, 1.0, 0.0],
                "radius": 0.9,
                "strength": 0.65,
                "mirror_x": true,
                "falloff": "smooth"
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(res["ok"], json!(true), "brush {brush} failed");
        assert_eq!(res["brush"], json!(brush));
        assert_ne!(
            scene.lowpoly_meshes[&NodeId(head_id)].vertices,
            orig_verts,
            "brush {brush} must deform vertices"
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.lowpoly_meshes[&NodeId(head_id)].vertices,
            orig_verts,
            "undo for brush {brush} must restore exact vertices"
        );
    }

    // 2. Soft falloff on mesh_paint_spot (both 3D seam-aware and 2D UV + undo)
    let _ = execute_tool_call(
        "mesh_fill_texture",
        &json!({ "node_id": head_id, "palette_index": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let paint_3d = execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": head_id,
            "point": [0.0, 2.0, 0.0],
            "normal": [0.0, 1.0, 0.0],
            "radius_world": 0.8,
            "across_seams": true,
            "palette_index": 4,
            "falloff": "smooth",
            "hardness": 0.2,
            "opacity": 0.75
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(paint_3d["ok"], json!(true));
    assert_eq!(paint_3d["falloff"], json!("smooth"));
    assert!((paint_3d["hardness"].as_f64().unwrap() - 0.2).abs() < 1e-5);
    assert!((paint_3d["opacity"].as_f64().unwrap() - 0.75).abs() < 1e-5);
    let tex_after_3d = scene.lowpoly_meshes[&NodeId(head_id)]
        .texture
        .as_ref()
        .unwrap()
        .rgba
        .clone();
    history.undo(&mut scene).unwrap();
    assert_ne!(
        scene.lowpoly_meshes[&NodeId(head_id)]
            .texture
            .as_ref()
            .unwrap()
            .rgba,
        tex_after_3d
    );

    let paint_2d = execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": head_id,
            "uv": [0.5, 0.5],
            "radius_px": 24.0,
            "palette_index": 5,
            "falloff": "linear",
            "opacity": 0.6
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(paint_2d["ok"], json!(true));
    assert_eq!(paint_2d["falloff"], json!("linear"));
    assert_eq!(paint_2d["hardness"], json!(0.0));
    history.undo(&mut scene).unwrap();

    // 3. Organic voxel smooth remesh (dual_contouring & laplacian) on voxel_convert_to_lowpoly
    let vox = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "OrganicRock" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let vox_id = vox["node_id"].as_u64().unwrap();
    execute_tool_call(
        "voxel_fill_ellipsoid",
        &json!({
            "node_id": vox_id,
            "center": [0, 0, 0],
            "radii": [3, 3, 3],
            "palette_index": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let dc = execute_tool_call(
        "voxel_convert_to_lowpoly",
        &json!({
            "node_id": vox_id,
            "name": "OrganicRockDC",
            "mode": "dual_contouring",
            "smooth_iterations": 2,
            "auto_smooth_angle_deg": 45.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(dc["ok"], json!(true));
    assert_eq!(dc["mode"], json!("dual_contouring"));
    assert_eq!(dc["smooth_shading"], json!(true));
    let dc_id = NodeId(dc["new_node_id"].as_u64().unwrap());
    let dc_mesh = &scene.lowpoly_meshes[&dc_id];
    assert!(dc_mesh.smooth_shading);
    assert_eq!(dc_mesh.auto_smooth_angle_deg, Some(45.0));
    assert_eq!(
        tessel_core::validate_mesh_topology(dc_mesh).non_manifold_edges,
        0
    );
    history.undo(&mut scene).unwrap();
    assert!(!scene.lowpoly_meshes.contains_key(&dc_id));

    let lap = execute_tool_call(
        "voxel_convert_to_lowpoly",
        &json!({
            "node_id": vox_id,
            "name": "OrganicRockLap",
            "mode": "laplacian",
            "smooth_iterations": 3,
            "preserve_volume": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lap["ok"], json!(true));
    assert_eq!(lap["mode"], json!("laplacian"));
    assert!(lap["faces"].as_u64().unwrap() > 0);
    history.undo(&mut scene).unwrap();

    // 4. mesh_create_billboard (crossed foliage & camera_spherical steam + mesh_set_material billboard_mode + View Renderer guard)
    let bb_foliage = execute_tool_call(
        "mesh_create_billboard",
        &json!({
            "name": "BushCard",
            "width": 1.6,
            "height": 1.8,
            "style": "crossed",
            "planes": 3,
            "preset": "foliage",
            "palette_index": 5,
            "texture_size": 64,
            "position": [2.0, 0.0, -1.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bb_foliage["ok"], json!(true));
    assert_eq!(bb_foliage["style"], json!("crossed"));
    assert_eq!(bb_foliage["billboard_mode"], json!("none"));
    assert_eq!(bb_foliage["faces"], json!(3));
    assert_eq!(bb_foliage["has_texture"], json!(true));

    let bb_steam = execute_tool_call(
        "mesh_create_billboard",
        &json!({
            "name": "TitanSteam",
            "width": 3.0,
            "height": 3.0,
            "style": "camera_spherical",
            "preset": "soft_puff",
            "palette_index": 2,
            "opacity": 0.8,
            "texture_size": 64
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bb_steam["ok"], json!(true));
    assert_eq!(bb_steam["billboard_mode"], json!("spherical"));
    let steam_id = bb_steam["node_id"].as_u64().unwrap();
    let mat_upd = execute_tool_call(
        "mesh_set_material",
        &json!({ "node_id": steam_id, "billboard_mode": "cylindrical" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(mat_upd["billboard_mode"], json!("cylindrical"));
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(steam_id)]
            .material
            .billboard_mode,
        tessel_core::BillboardMode::Cylindrical
    );

    // View Renderer read-only lock blocks mesh_create_billboard
    scene.view_renderer.active = true;
    let blocked = execute_tool_call(
        "mesh_create_billboard",
        &json!({ "name": "BlockedCard" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(matches!(
        blocked,
        Err(AiError::Core(tessel_core::CoreError::ViewRendererReadOnly))
    ));
    scene.view_renderer.active = false;

    history.undo(&mut scene).unwrap(); // undo set_material
    history.undo(&mut scene).unwrap(); // undo create billboard
    assert!(!scene.nodes.contains_key(&NodeId(steam_id)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_d2c_auto_unwrap_and_polyguard_mcp_roundtrip_warnings_and_blocks() {
    let dir = std::env::temp_dir().join("tessel_phase_d2c_tests");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. mesh_unwrap_auto on sculpted sphere -> 0 overlapping triangles, write_seams, undo/redo, Smart Material + 3D paint
    let sphere = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "OrganicHead", "kind": "sphere", "size": 1.4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let sphere_id = sphere["node_id"].as_u64().unwrap();

    execute_tool_call(
        "mesh_displace_noise",
        &json!({ "node_id": sphere_id, "strength": 0.18, "scale": 2.2, "octaves": 2, "seed": 11 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let unwrap = execute_tool_call(
        "mesh_unwrap_auto",
        &json!({
            "node_id": sphere_id,
            "angle_limit_deg": 66.0,
            "island_margin": 0.015,
            "conformal": true,
            "normalize_texel_density": true,
            "write_seams": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(unwrap["ok"], json!(true));
    assert!(unwrap["island_count"].as_u64().unwrap() >= 2);
    assert_eq!(unwrap["overlapping_triangles"], json!(0));
    assert!(unwrap["uv_coverage"].as_f64().unwrap() > 0.2);
    assert!(!scene.lowpoly_meshes[&NodeId(sphere_id)].uv_seams.is_empty());

    // Smart Material bake after auto-unwrap succeeds with polyguard metadata and zero warnings at 64px
    let sm = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({ "node_id": sphere_id, "resolution": 64, "samples": 8 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sm["ok"], json!(true));
    assert!(sm["covered_texels"].as_u64().unwrap() > 500);
    assert_eq!(sm["polyguard"]["status"], json!("ok"));

    // Undo Smart Material and Undo AutoUnwrap restores original empty seams
    history.undo(&mut scene).unwrap();
    history.undo(&mut scene).unwrap();
    assert!(scene.lowpoly_meshes[&NodeId(sphere_id)].uv_seams.is_empty());

    // View Renderer read-only lock blocks mesh_unwrap_auto
    scene.view_renderer.active = true;
    let locked = execute_tool_call(
        "mesh_unwrap_auto",
        &json!({ "node_id": sphere_id }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(matches!(
        locked,
        Err(AiError::Core(tessel_core::CoreError::ViewRendererReadOnly))
    ));
    scene.view_renderer.active = false;

    // 2. Polycount Guard on mesh_smooth_subdivide: warning + hard block with structured POLYCOUNT_LIMIT_EXCEEDED
    let cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "GuardCube", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let cube_id = cube["node_id"].as_u64().unwrap();

    // 1 iteration: 12 -> 48 triangles; requesting max_triangles=30 must block before mutating mesh!
    let sub_blocked = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": cube_id, "iterations": 1, "max_triangles": 30 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(sub_blocked.structured_code(), "POLYCOUNT_LIMIT_EXCEEDED");
    let err_json = sub_blocked.to_structured_json();
    assert_eq!(err_json["code"], json!("POLYCOUNT_LIMIT_EXCEEDED"));
    assert_eq!(err_json["polyguard"]["blocked"], json!(true));
    assert_eq!(err_json["polyguard"]["estimated"], json!(48));
    assert_eq!(err_json["polyguard"]["limit"], json!(30));
    assert_eq!(scene.lowpoly_meshes[&NodeId(cube_id)].triangle_count(), 12);

    // Subdivide 3x -> 12 * 64 = 768 tris succeeds cleanly with polyguard status "ok"
    let sub_ok = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": cube_id, "iterations": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sub_ok["ok"], json!(true));
    assert_eq!(sub_ok["triangles"], json!(768));
    assert_eq!(sub_ok["polyguard"]["status"], json!("ok"));

    // Next 3x would be 768 * 64 = 49,152 tris (>= 16,000 soft warn, <= 65,536 hard cap) -> emits structured warning!
    // Use 2 iterations first (768 * 16 = 12,288 tris), then 1 iteration (12,288 * 4 = 49,152 tris -> warning!)
    // And verify 3 iterations from 12,288 tris (= 786,432 tris) is blocked by default 65,536 cap!
    let sub2 = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": cube_id, "iterations": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sub2["triangles"], json!(12_288));

    let explode_blocked = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": cube_id, "iterations": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(
        explode_blocked.structured_code(),
        "POLYCOUNT_LIMIT_EXCEEDED"
    );

    let sub_warn = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": cube_id, "iterations": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sub_warn["triangles"], json!(49_152));
    assert_eq!(sub_warn["polyguard"]["status"], json!("warn"));
    assert!(!sub_warn["warnings"].as_array().unwrap().is_empty());

    // 3. Polycount Guard on texture bakers (mesh_bake_maps & mesh_fill_pattern)
    let bake_blocked = execute_tool_call(
        "mesh_bake_maps",
        &json!({ "node_id": cube_id, "maps": ["ao", "thickness"], "resolution": 4096, "samples": 64 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(bake_blocked.structured_code(), "POLYCOUNT_LIMIT_EXCEEDED");

    let bake_tri_blocked = execute_tool_call(
        "mesh_bake_maps",
        &json!({ "node_id": cube_id, "maps": ["curvature"], "resolution": 64, "max_triangles": 1000 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(
        bake_tri_blocked.structured_code(),
        "POLYCOUNT_LIMIT_EXCEEDED"
    );

    let pattern_warn = execute_tool_call(
        "mesh_fill_pattern",
        &json!({ "node_id": sphere_id, "pattern": "brick", "resolution": 2048 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pattern_warn["ok"], json!(true));
    assert_eq!(pattern_warn["polyguard"]["status"], json!("warn"));
    assert!(pattern_warn["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["code"] == json!("polyguard_bake_high_resolution")));

    // 4. Polycount Guard on voxel_convert_to_lowpoly remesh & mesh_bridge voxel_remesh
    let vox = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "RemeshBox" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let vox_id = vox["node_id"].as_u64().unwrap();
    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": vox_id, "min": [0, 0, 0], "max": [3, 3, 3], "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let remesh_blocked = execute_tool_call(
        "voxel_convert_to_lowpoly",
        &json!({
            "node_id": vox_id,
            "mode": "dual_contouring",
            "max_triangles": 50
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(remesh_blocked.structured_code(), "POLYCOUNT_LIMIT_EXCEEDED");

    let remesh_ok = execute_tool_call(
        "voxel_convert_to_lowpoly",
        &json!({
            "node_id": vox_id,
            "mode": "dual_contouring",
            "smooth_iterations": 2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(remesh_ok["ok"], json!(true));
    assert_eq!(remesh_ok["polyguard"]["status"], json!("ok"));

    let b1 = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "BridgeA", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let b2 = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "BridgeB", "kind": "cube", "size": 1.0, "position": [0.8, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let bridge_blocked = execute_tool_call(
        "mesh_bridge",
        &json!({
            "mode": "voxel_remesh",
            "target_node_id": b1,
            "other_node_id": b2,
            "resolution": 48,
            "max_triangles": 1000
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(bridge_blocked.structured_code(), "POLYCOUNT_LIMIT_EXCEEDED");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_d2d_single_bounce_gi_lightmap_and_vertex_gi_mcp_roundtrip_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join(format!("tessel_d2d_gi_mcp_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    // Palette: white floor (20) & bright red wall (21)
    execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 20, "name": "WhiteFloor", "hex": "#F5F5F5" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 21, "name": "RedWall", "hex": "#F51414" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Create white floor mesh
    let floor_res = execute_tool_call(
        "mesh_create_raw",
        &json!({
            "name": "GiFloor",
            "vertices": [[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0]],
            "faces": [{
                "vertices": [0, 3, 2, 1],
                "palette_index": 20,
                "uvs": [[0.05, 0.05], [0.05, 0.95], [0.95, 0.95], [0.95, 0.05]]
            }]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let floor_id = floor_res["node_id"].as_u64().unwrap();

    // Create double-sided red bounce wall at +Z
    let wall_res = execute_tool_call(
        "mesh_create_raw",
        &json!({
            "name": "RedBounceWall",
            "vertices": [[-1.5, 0.0, 0.9], [1.5, 0.0, 0.9], [1.5, 2.5, 0.9], [-1.5, 2.5, 0.9]],
            "faces": [{ "vertices": [0, 1, 2, 3], "palette_index": 21 }]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let wall_id = wall_res["node_id"].as_u64().unwrap();
    execute_tool_call(
        "mesh_set_material",
        &json!({ "node_id": wall_id, "double_sided": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Add a point light illuminating the red wall & floor
    execute_tool_call(
        "scene_add_light",
        &json!({
            "name": "FillLamp",
            "kind": "point",
            "position": [0.0, 1.2, -0.4],
            "color": [1.0, 1.0, 1.0],
            "intensity": 3.0,
            "range": 10.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. Bake Single-Bounce GI lightmap + vertex_gi + PNG export + lightmap_intensity
    let bake_res = execute_tool_call(
        "mesh_bake_maps",
        &json!({
            "node_id": floor_id,
            "maps": ["lightmap", "vertex_gi"],
            "resolution": 32,
            "samples": 16,
            "direct_intensity": 0.8,
            "bounce_intensity": 2.2,
            "sky_intensity": 0.0,
            "include_scene_occluders": true,
            "lightmap_intensity": 1.35,
            "output_prefix": "d2d_floor"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bake_res["ok"], json!(true));
    assert_eq!(bake_res["lightmap_attached"], json!(true));
    assert_eq!(bake_res["vertex_gi_attached"], json!(true));
    assert_eq!(bake_res["vertex_gi_vertices"], json!(4));
    assert!(bake_res["gi_scene_triangles"].as_u64().unwrap() >= 4);
    assert_eq!(bake_res["gi_scene_lights"], json!(1));
    assert!(bake_res["files"]["lightmap"].is_string());
    assert!(dir.join("d2d_floor_lightmap.png").exists());

    let floor_mesh = &scene.lowpoly_meshes[&NodeId(floor_id)];
    assert!(floor_mesh.lightmap.is_some());
    assert_eq!(floor_mesh.vertex_colors.len(), 4);
    assert!((floor_mesh.material.lightmap_intensity - 1.35).abs() < 1e-4);
    // Warm red color bleed from red wall must lift vertex R above B
    let avg_r: f32 = floor_mesh.vertex_colors.values().map(|c| c[0]).sum::<f32>() / 4.0;
    let avg_b: f32 = floor_mesh.vertex_colors.values().map(|c| c[2]).sum::<f32>() / 4.0;
    assert!(
        avg_r > avg_b + 0.02,
        "expected MCP GI bake red bounce on floor (R={avg_r:.3} > B={avg_b:.3})"
    );

    // 2. Atomic Undo / Redo reverts and restores lightmap + vertex_gi + lightmap_intensity cleanly
    execute_tool_call("history_undo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert!(scene.lowpoly_meshes[&NodeId(floor_id)].lightmap.is_none());
    assert!(scene.lowpoly_meshes[&NodeId(floor_id)]
        .vertex_colors
        .is_empty());
    assert!(
        (scene.lowpoly_meshes[&NodeId(floor_id)]
            .material
            .lightmap_intensity
            - 1.0)
            .abs()
            < 1e-4
    );

    execute_tool_call("history_redo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert!(scene.lowpoly_meshes[&NodeId(floor_id)].lightmap.is_some());
    assert_eq!(
        scene.lowpoly_meshes[&NodeId(floor_id)].vertex_colors.len(),
        4
    );

    // 3. mesh_set_material adjusts lightmap_intensity & clear_lightmap removes lightmap
    let clear_res = execute_tool_call(
        "mesh_set_material",
        &json!({ "node_id": floor_id, "lightmap_intensity": 0.75, "clear_lightmap": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(clear_res["has_lightmap"], json!(false));
    assert!((clear_res["lightmap_intensity"].as_f64().unwrap() - 0.75).abs() < 1e-4);
    assert!(scene.lowpoly_meshes[&NodeId(floor_id)].lightmap.is_none());

    // 4. Polycount Guard still blocks extreme GI lightmap ray budgets
    let blocked = execute_tool_call(
        "mesh_bake_maps",
        &json!({
            "node_id": floor_id,
            "maps": ["lightmap"],
            "resolution": 4096,
            "samples": 64
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(blocked.structured_code(), "POLYCOUNT_LIMIT_EXCEEDED");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_d3b_instancing_palette_names_lods_atlas_and_budget_preflight_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_phase_d3b_mcp_roundtrip_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Named palette slots + instanced pillar via scene_instance_node (instance + linked_node + undo).
    execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 1, "name": "Wall Stone", "hex": "#8c8a84" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "palette_set_color",
        &json!({ "palette_index": 2, "name": "Roof Clay", "hex": "#b9583e" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pillar = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "PillarMaster", "kind": "sphere", "size": 1.0, "palette_index": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pillar_id = pillar["node_id"].as_u64().unwrap();
    execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": pillar_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let inst_res = execute_tool_call(
        "scene_instance_node",
        &json!({
            "node_id": pillar_id,
            "transforms": [
                { "position": [3.0, 0.0, 0.0] },
                { "position": [6.0, 0.0, 0.0] }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inst_res["extra_instances"], json!(2));
    assert_eq!(inst_res["total_instances"], json!(3));

    // Undo and redo scene_instance_node cleanly.
    execute_tool_call("history_undo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert!(!scene.mesh_instances.contains_key(&NodeId(pillar_id)));
    execute_tool_call("history_redo", &json!({}), &mut scene, &mut history, &dir).unwrap();
    assert_eq!(scene.mesh_instances[&NodeId(pillar_id)].len(), 2);

    // Linked node mode shares Arc<PolyMesh>.
    let linked = execute_tool_call(
        "scene_instance_node",
        &json!({
            "node_id": pillar_id,
            "mode": "linked_node",
            "name": "PillarLinked",
            "position": [9.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let linked_id = linked["node_id"].as_u64().unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &scene.lowpoly_meshes[&NodeId(pillar_id)],
        &scene.lowpoly_meshes[&NodeId(linked_id)]
    ));

    // 2. Add two textured cubes to verify Texture Atlas Merging + Preflight Budget Report.
    for (idx, pal) in [1u8, 2u8].into_iter().enumerate() {
        let cube = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": format!("Crate_{idx}"), "kind": "cube", "size": 1.0, "palette_index": pal }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let cid = cube["node_id"].as_u64().unwrap();
        execute_tool_call(
            "mesh_project_uvs",
            &json!({ "node_id": cid, "mode": "box" }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        execute_tool_call(
            "mesh_fill_texture",
            &json!({ "node_id": cid, "palette_index": pal }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
    }

    // 3. mesh_preflight returns rich Scene Budget & Performance Report.
    let preflight = execute_tool_call(
        "mesh_preflight",
        &json!({ "max_triangles": 50000, "top_n": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let budget = &preflight["budget"];
    assert_eq!(budget["visible_node_count"], json!(4));
    assert_eq!(budget["total_instance_count"], json!(6)); // 3 PillarMaster + 1 PillarLinked + 2 Crates
    assert!(budget["unique_draw_calls"].as_u64().unwrap() >= 3);
    assert!(budget["texture_memory_bytes"].as_u64().unwrap() > 0);
    let top_nodes = budget["top_heavy_nodes"].as_array().unwrap();
    assert_eq!(top_nodes.len(), 3);
    assert_eq!(top_nodes[0]["name"], json!("PillarMaster"));
    assert_eq!(top_nodes[0]["instance_count"], json!(3));

    // 4. project_export with generate_lods + merge_texture_atlas + preserve_instances + split_palette_materials.
    let export_res = execute_tool_call(
        "project_export",
        &json!({
            "filename": "fortress.glb",
            "format": "glb",
            "preset": "godot4",
            "generate_lods": [1.0, 0.5, 0.25],
            "merge_texture_atlas": true,
            "atlas_max_size": 1024,
            "atlas_padding": 2,
            "preserve_instances": true,
            "split_palette_materials": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(export_res["atlas_merged_textures"], json!(2));
    assert!(export_res["atlas_dimensions"].is_array());
    assert_eq!(export_res["instanced_nodes_exported"], json!(3));
    let lods = export_res["lod_outputs"].as_array().unwrap();
    assert_eq!(lods.len(), 3);
    let t0 = lods[0]["triangles"].as_u64().unwrap();
    let t1 = lods[1]["triangles"].as_u64().unwrap();
    let t2 = lods[2]["triangles"].as_u64().unwrap();
    assert!(
        t1 < t0 && t2 < t1,
        "expected strict LOD reduction: {t0} > {t1} > {t2}"
    );
    assert!(dir.join("fortress.glb").exists());
    assert!(dir.join("fortress_lod1.glb").exists());
    assert!(dir.join("fortress_lod2.glb").exists());

    // Verify exported GLB JSON chunk contains consistent Palette_001_Wall_Stone material name.
    let glb_bytes = std::fs::read(dir.join("fortress.glb")).unwrap();
    assert_eq!(&glb_bytes[0..4], b"glTF");
    let json_len = u32::from_le_bytes(glb_bytes[12..16].try_into().unwrap()) as usize;
    let gltf_json: Value = serde_json::from_slice(&glb_bytes[20..20 + json_len]).unwrap();
    let mat_names: Vec<&str> = gltf_json["materials"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["name"].as_str())
        .collect();
    assert!(
        mat_names.contains(&"Palette_001_Wall_Stone"),
        "expected Palette_001_Wall_Stone in {mat_names:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pt2_pt3_standalone_tessel_mid_poly_project_new_and_tier_upgrade_guard() {
    let dir = std::env::temp_dir();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. project_new in standalone `tessel` mode with explicit `mid-poly` tier.
    let init = execute_tool_call(
        "project_new",
        &json!({ "workspace_kind": "tessel", "mode": "poly", "type_file": "mid-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("project_new mid-poly");
    assert_eq!(init["ok"], true);
    assert_eq!(init["workspace_kind"], "tessel");
    assert_eq!(init["type_file"], "mid-poly");
    assert_eq!(init["group_path"], "group-scene");
    assert_eq!(init["max_triangles_per_mesh"], 100_000);
    assert!(!scene.is_studio_workspace());
    assert_eq!(
        scene.standalone_asset_type_file_lock(),
        Some(tessel_core::GroupTypeFile::MidPoly)
    );

    // 2. Rejects creating studio groups inside standalone `.tessel`.
    let studio_err = execute_tool_call(
        "scene_create_studio_group",
        &json!({ "main_group_name": "arch", "child_group_name": "walls", "type_file": "low-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(studio_err.structured_code(), "STUDIO_HIERARCHY_VIOLATION");

    // 3. Create a 32x32 quad terrain (2048 tris) and subdivide above 10k triangles (permitted in mid-poly, blocked in low-poly).
    let created = execute_tool_call(
        "mesh_create_terrain",
        &json!({ "name": "HeroTerrain", "width": 4.0, "depth": 4.0, "subdiv_x": 32, "subdiv_z": 32 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create terrain");
    let mesh_id = created["node_id"].as_u64().unwrap();

    // 2 levels on 1024-quad terrain -> 32,768 tris (> 10k low-poly ceiling, <= 100k mid-poly ceiling).
    let sub1 = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": mesh_id, "levels": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("mid-poly allows smooth_subdivide past 10k");
    assert_eq!(sub1["ok"], true);
    let tri_count = scene.lowpoly_meshes[&NodeId(mesh_id)].triangle_count();
    assert!(
        tri_count > 10_000 && tri_count <= 100_000,
        "expected tri_count in (10_000, 100_000], got {tri_count}"
    );

    // Sculpting is allowed in mid-poly.
    assert!(execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": mesh_id, "brush": "inflate", "center": [0.0, 0.5, 0.0], "radius": 0.5, "strength": 0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());

    // Another 2-level smooth_subdivide would exceed 100k ceiling -> rejected by tier guard.
    let exceed_err = execute_tool_call(
        "mesh_smooth_subdivide",
        &json!({ "node_id": mesh_id, "levels": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(exceed_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // 4. Downgrading to `low-poly` (10k ceiling) while mesh has >10k tris is rejected.
    let down_err = execute_tool_call(
        "scene_set_group_type_file",
        &json!({ "type_file": "low-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(down_err.structured_code(), "POLYCOUNT_LIMIT_EXCEEDED");

    // 5. Upgrading to `mid-high-poly` (250k ceiling) succeeds and supports Undo.
    let up = execute_tool_call(
        "scene_set_group_type_file",
        &json!({ "type_file": "mid-high-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("upgrade to mid-high-poly");
    assert_eq!(up["previous_type_file"], "mid-poly");
    assert_eq!(up["type_file"], "mid-high-poly");
    assert_eq!(up["max_triangles_per_mesh"], 250_000);
    assert_eq!(
        scene.standalone_asset_type_file_lock(),
        Some(tessel_core::GroupTypeFile::MidHighPoly)
    );

    history.undo(&mut scene).expect("undo tier upgrade");
    assert_eq!(
        scene.standalone_asset_type_file_lock(),
        Some(tessel_core::GroupTypeFile::MidPoly)
    );
}

#[test]
fn pt2_pt3_tesselstudio_project_new_and_multi_tier_group_isolation() {
    let dir = std::env::temp_dir();
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. project_new `tesselstudio` with initial `low-poly` group.
    let init = execute_tool_call(
        "project_new",
        &json!({
            "workspace_kind": "tesselstudio",
            "group_name": "arch",
            "child_group_name": "walls",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("project_new tesselstudio");
    assert_eq!(init["ok"], true);
    assert_eq!(init["workspace_kind"], "tesselstudio");
    assert_eq!(init["main_group_path"], "group-scenes/arch");
    assert_eq!(init["child_group_path"], "group-scenes/arch/walls");
    assert_eq!(init["type_file"], "low-poly");
    assert!(scene.is_studio_workspace());
    assert!(scene.studio_render_config.structural_clay_only);
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 2. Add a sibling `mid-poly` ChildGroup under the same MainGroup + a `voxel` group under a second MainGroup.
    let g_mid = execute_tool_call(
        "scene_create_studio_group",
        &json!({
            "main_group_name": "arch",
            "child_group_name": "hero",
            "type_file": "mid-poly",
            "zone_id": "atrium",
            "occluder_role": "occludee",
            "collision_profile": "convex_or_box"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create mid-poly studio group");
    assert_eq!(g_mid["created_main_group"], false);
    assert_eq!(g_mid["child_group_path"], "group-scenes/arch/hero");
    assert_eq!(g_mid["type_file"], "mid-poly");
    assert_eq!(g_mid["max_triangles_per_mesh"], 100_000);
    let hero_gp = tessel_core::GroupPath::new("group-scenes/arch/hero").unwrap();
    assert_eq!(scene.render_refs[&hero_gp].zone_id, "atrium");
    assert_eq!(
        scene.render_refs[&hero_gp].collision_profile,
        tessel_core::CollisionProfile::ConvexOrBox
    );

    let g_vox = execute_tool_call(
        "scene_create_studio_group",
        &json!({
            "main_group_name": "props",
            "child_group_name": "crates",
            "type_file": "voxel"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create voxel studio group");
    assert_eq!(g_vox["created_main_group"], true);
    assert_eq!(g_vox["child_group_path"], "group-scenes/props/crates");
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 3. Populate each group via `tessel_change` and verify tier & medium isolation.
    let batch = execute_tool_call(
        "tessel_change",
        &json!({
            "targets": [
                { "group_path": "group-scenes/arch/walls", "name": "mesh_create_primitive", "arguments": { "name": "LowWall", "kind": "cube", "size": 1.0 } },
                { "group_path": "group-scenes/arch/hero", "name": "mesh_create_primitive", "arguments": { "name": "MidHero", "kind": "cube", "size": 1.0 } },
                { "group_path": "group-scenes/props/crates", "name": "voxel_create_volume", "arguments": { "name": "VoxCrate" } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("populate studio groups");
    let low_id = batch["results"][0]["node_id"].as_u64().unwrap();
    let mid_id = batch["results"][1]["node_id"].as_u64().unwrap();
    let vox_id = batch["results"][2]["node_id"].as_u64().unwrap();

    // `low-poly` group blocks dense sculpt, while `mid-poly` group allows it.
    let low_sculpt_err = execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": low_id, "brush": "inflate", "center": [0.0, 0.5, 0.0], "radius": 0.5, "strength": 0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(low_sculpt_err.structured_code(), "GROUP_TYPE_MISMATCH");

    assert!(execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": mid_id, "brush": "inflate", "center": [0.0, 0.5, 0.0], "radius": 0.5, "strength": 0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());

    // Cross-medium reparenting (`voxel` -> `low-poly` group) is blocked.
    let mix_err = execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": vox_id, "parent_node_id": low_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(mix_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // 4. Upgrading `group-scenes/arch/walls` from `low-poly` to `low-mid-poly` unlocks sculpting on `low_id`.
    let up = execute_tool_call(
        "scene_set_group_type_file",
        &json!({ "group_path": "group-scenes/arch/walls", "type_file": "low-mid-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("upgrade walls to low-mid-poly");
    assert_eq!(up["type_file"], "low-mid-poly");
    assert_eq!(up["max_triangles_per_mesh"], 30_000);

    assert!(execute_tool_call(
        "mesh_sculpt_stroke",
        &json!({ "node_id": low_id, "brush": "inflate", "center": [0.0, 0.5, 0.0], "radius": 0.5, "strength": 0.2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());
}

#[test]
fn mg5_grouped_tools_enforce_view_renderer_type_file_node_name_and_undo_parity() {
    let dir = std::env::temp_dir().join("tessel_mg5_grouped_parity");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 0. Initialize a TesselStudio workspace via grouped `project` (`new`).
    execute_tool_call(
        "project",
        &json!({ "action": "new", "workspace_kind": "tesselstudio", "name": "mg5_studio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("grouped project new tesselstudio");

    // 1. Studio group via `scene_node` (`create_studio_group`) with `type_file: "low-poly"`.
    let g_low = execute_tool_call(
        "scene_node",
        &json!({
            "action": "create_studio_group",
            "main_group_name": "arch",
            "child_group_name": "walls",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("grouped create_studio_group");
    assert_eq!(g_low["type_file"], "low-poly");

    // 2. Populate via `tessel_change` using grouped tool names inside `targets`.
    let batch = execute_tool_call(
        "tessel_change",
        &json!({
            "targets": [
                {
                    "group_path": "group-scenes/arch/walls",
                    "name": "mesh_create",
                    "arguments": { "action": "primitive", "name": "GroupedWall", "kind": "cube", "size": 1.0 }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("grouped tessel_change");
    let wall_id = batch["results"][0]["node_id"].as_u64().unwrap();

    // 3. `type_file` poly-tier guard blocks sculpt on `low-poly` even when resolved via `node_name`.
    let sculpt_err = execute_tool_call(
        "mesh_edit",
        &json!({
            "action": "sculpt_stroke",
            "node_name": "GroupedWall",
            "brush": "inflate",
            "center": [0.0, 0.5, 0.0],
            "radius": 0.5,
            "strength": 0.2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(sculpt_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // Upgrade via `scene_node` (`set_group_type_file`), then sculpt succeeds via `node_name`.
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_type_file",
            "group_path": "group-scenes/arch/walls",
            "type_file": "low-mid-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("upgrade type_file");

    assert!(execute_tool_call(
        "mesh_edit",
        &json!({
            "action": "sculpt_stroke",
            "node_name": "GroupedWall",
            "brush": "inflate",
            "center": [0.0, 0.5, 0.0],
            "radius": 0.5,
            "strength": 0.2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());

    // 4. `View Renderer` read-only guard parity across grouped tools.
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("enable view renderer via grouped viewport");

    assert!(execute_tool_call(
        "camera",
        &json!({ "action": "list_bookmarks" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
    assert!(execute_tool_call(
        "scene_node",
        &json!({ "action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
    assert!(execute_tool_call(
        "mesh_material",
        &json!({ "action": "analyze_curvature_uv", "node_id": wall_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
    assert!(execute_tool_call(
        "scene_spatial",
        &json!({ "action": "check_overlaps" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());
    // GS3/GS5: read-only `action="describe"` remains allowed inside strict View Renderer mode.
    let vr_desc = execute_tool_call(
        "project",
        &json!({ "action": "describe", "target_action": "export" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("describe must be permitted in View Renderer read-only mode");
    assert_eq!(vr_desc["legacy_name"], json!("project_export"));

    let blocked_rig = execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "node_id": wall_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(matches!(
        blocked_rig,
        AiError::Core(tessel_core::CoreError::ViewRendererReadOnly)
    ));

    let blocked_create = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "BlockedBox", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(matches!(
        blocked_create,
        AiError::Core(tessel_core::CoreError::ViewRendererReadOnly)
    ));

    let blocked_delete = execute_tool_call(
        "scene_node",
        &json!({ "action": "delete_node", "node_id": wall_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(matches!(
        blocked_delete,
        AiError::Core(tessel_core::CoreError::ViewRendererReadOnly)
    ));

    // 5. Disable View Renderer and verify `project` `undo`/`redo` parity.
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("disable view renderer");

    let extra = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "UndoBox", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create UndoBox");
    let extra_id = extra["node_id"].as_u64().unwrap();
    assert!(scene.nodes.contains_key(&tessel_core::NodeId(extra_id)));

    execute_tool_call(
        "project",
        &json!({ "action": "undo" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("grouped undo");
    assert!(!scene.nodes.contains_key(&tessel_core::NodeId(extra_id)));

    execute_tool_call(
        "project",
        &json!({ "action": "redo" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("grouped redo");
    assert!(scene.nodes.contains_key(&tessel_core::NodeId(extra_id)));
}

#[test]
fn dp1_vx01_voxel_convert_accepts_method_alias_and_grouped_schema_complete() {
    let dir = std::env::temp_dir().join("tessel_dp1_vx01");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Verify Layer-2 `voxel` schemas expose all DP1 properties and integer `center`.
    let ellip_schema =
        crate::tools::schema_registry::describe_action("voxel", "fill_ellipsoid", None)
            .expect("voxel fill_ellipsoid schema");
    assert_eq!(
        ellip_schema["parameters"]["properties"]["center"]["items"]["type"],
        "integer"
    );
    let merged_voxel = crate::tools::schema_registry::auto_merged_group_schema("voxel", None)
        .expect("voxel merged schema");
    let props = merged_voxel["properties"]
        .as_object()
        .expect("voxel merged properties");
    for key in [
        "hollow",
        "method",
        "mode",
        "smooth_strength",
        "preserve_volume",
        "smooth_shading",
        "auto_smooth_angle_deg",
        "max_triangles",
        "sharp_features",
        "qef_threshold",
    ] {
        assert!(
            props.contains_key(key),
            "grouped voxel Layer-2 schema missing property '{key}'"
        );
    }

    // 2. Verify `method: "dual_contouring"` works via grouped `voxel` tool.
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "voxel",
        &json!({
            "action": "fill_box",
            "min": [0, 0, 0],
            "max": [2, 2, 2],
            "palette_index": 2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("fill voxel box");

    let converted = execute_tool_call(
        "voxel",
        &json!({
            "action": "convert_to_lowpoly",
            "name": "DcMesh",
            "method": "dual_contouring",
            "smooth_iterations": 1,
            "sharp_features": true,
            "qef_threshold": 0.15
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("convert_to_lowpoly with method alias");
    assert_eq!(converted["mode"], "dual_contouring");
}

#[test]
fn dp1_vx02_voxel_import_applies_palette_and_preserves_full_volume() {
    let dir = std::env::temp_dir().join("tessel_dp1_vx02");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut vol = tessel_core::VoxelVolume::new();
    let custom_idx = tessel_core::PaletteIndex::new(17).unwrap();
    vol.set(tessel_core::VoxelCoord::new(0, 0, 0), Some(custom_idx));
    vol.set(tessel_core::VoxelCoord::new(1, 0, 0), Some(custom_idx));
    vol.set(tessel_core::VoxelCoord::new(0, 1, 0), Some(custom_idx));

    let mut pal = tessel_core::Palette::default();
    let custom_rgba = tessel_core::Rgba8::rgba(12, 234, 98, 255);
    pal.set(
        custom_idx,
        tessel_core::PaletteEntry::matte("VoxEmerald", custom_rgba),
    );
    let vox_bytes = tessel_io::export_vox_bytes(&vol, &pal).expect("export vox");
    std::fs::write(dir.join("emerald.vox"), &vox_bytes).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let res = execute_tool_call(
        "voxel_import",
        &json!({ "filename": "emerald.vox", "name": "EmeraldVox" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel_import");
    assert_eq!(res["voxels_imported"], 3);
    assert_eq!(res["palette_entries_applied"], 1);
    let applied = scene.palette.get(custom_idx).expect("applied palette slot");
    assert_eq!(applied.color, custom_rgba);
}

#[test]
fn dp1_pl02_poly_tier_guards_enforce_max_triangles_across_mesh_tools() {
    let dir = std::env::temp_dir().join("tessel_dp1_pl02");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project_new",
        &json!({
            "workspace_kind": "tessel",
            "type_file": "low-poly",
            "name": "dp1_lowpoly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("new low-poly project");

    // Terrain 80x80 => 12,800 tris > 10,000 low-poly cap -> blocked.
    let terrain_err = execute_tool_call(
        "mesh_create_terrain",
        &json!({ "name": "TooDenseTerrain", "subdiv_x": 80, "subdiv_z": 80 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(terrain_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // Terrain 50x50 => 5,000 tris <= 10,000 -> allowed.
    let ok_terrain = execute_tool_call(
        "mesh_create_terrain",
        &json!({ "name": "ValidTerrain", "subdiv_x": 50, "subdiv_z": 50 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("valid low-poly terrain");
    let tid = ok_terrain["node_id"].as_u64().unwrap();

    // Array linear merge with count=3 => 15,000 tris > 10,000 -> blocked.
    let arr_err = execute_tool_call(
        "mesh_array_linear",
        &json!({ "node_id": tid, "count": 3, "offset": [12.0, 0.0, 0.0], "mode": "merge" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(arr_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // Bevel on 5,000-tri terrain => ~15,000+ tris > 10,000 -> blocked.
    let bevel_err = execute_tool_call(
        "mesh_bevel",
        &json!({ "node_id": tid, "amount": 0.15 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(bevel_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // Solidify shell on a 5,001+ tri mesh (>10,000 doubled) -> blocked.
    let ok_terrain2 = execute_tool_call(
        "mesh_create_terrain",
        &json!({ "name": "HalfCapTerrain", "subdiv_x": 51, "subdiv_z": 50 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("5100-tri terrain");
    let tid2 = ok_terrain2["node_id"].as_u64().unwrap();
    let solidify_err = execute_tool_call(
        "mesh_solidify_shell",
        &json!({ "node_id": tid2, "thickness": 0.1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(solidify_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // Boolean combining 5,000 + 5,100 = 10,100 tris > 10,000 -> blocked.
    let bool_err = execute_tool_call(
        "mesh_boolean",
        &json!({ "operation": "union", "target_node_id": tid, "operand_node_id": tid2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(bool_err.structured_code(), "GROUP_TYPE_MISMATCH");
}

#[test]
fn dp3_voxel_grouped_actions_and_direct_vox_export_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_dp3_voxel_actions");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Create volume & fill cylinder.
    let created = execute_tool_call(
        "voxel",
        &json!({ "action": "create_volume", "name": "Tower" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create_volume");
    let nid = created["node_id"].as_u64().unwrap();

    let cyl = execute_tool_call(
        "voxel",
        &json!({
            "action": "fill_cylinder",
            "node_id": nid,
            "center": [0, 0, 0],
            "axis": "y",
            "radius": 2.0,
            "height": 5,
            "palette_index": 4
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("fill_cylinder");
    assert!(cyl["voxels_modified"].as_u64().unwrap() > 20);

    // 2. Hollow interior voxels.
    let hollowed = execute_tool_call(
        "voxel",
        &json!({ "action": "hollow", "node_id": nid, "thickness": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("hollow");
    assert!(hollowed["voxels_removed"].as_u64().unwrap() > 0);

    // 3. Draw 3D Bresenham line with color 6.
    let line = execute_tool_call(
        "voxel",
        &json!({
            "action": "draw_line",
            "node_id": nid,
            "start": [0, 5, 0],
            "end": [4, 7, 2],
            "palette_index": 6
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("draw_line");
    assert_eq!(line["voxels_modified"].as_u64().unwrap(), 5);

    // 4. Flood fill the connected color-6 line to color 8.
    let flood = execute_tool_call(
        "voxel",
        &json!({
            "action": "flood_fill",
            "node_id": nid,
            "seed": [0, 5, 0],
            "palette_index": 8
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("flood_fill");
    assert!(flood["voxels_modified"].as_u64().unwrap() >= 1);

    // 5. Replace color 4 -> 9.
    let replaced = execute_tool_call(
        "voxel",
        &json!({
            "action": "replace_color",
            "node_id": nid,
            "from_palette_index": 4,
            "to_palette_index": 9
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("replace_color");
    assert!(replaced["voxels_modified"].as_u64().unwrap() > 0);

    // 6. Read voxels & sample orthogonal slice.
    let read = execute_tool_call(
        "voxel",
        &json!({
            "action": "read_voxels",
            "node_id": nid,
            "min": [-2, 0, -2],
            "max": [2, 0, 2]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("read_voxels");
    assert!(read["count"].as_u64().unwrap() > 0);

    let slice = execute_tool_call(
        "voxel",
        &json!({
            "action": "sample_slice",
            "node_id": nid,
            "axis": "y",
            "slice": 0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("sample_slice");
    assert_eq!(slice["u_axis"], json!("x"));
    assert_eq!(slice["v_axis"], json!("z"));
    assert_eq!(slice["count"], read["count"]);

    // 7. Mirror volume & rotate 90° around Y.
    let mirrored = execute_tool_call(
        "voxel",
        &json!({ "action": "mirror_volume", "node_id": nid, "axis": "x", "copy": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("mirror_volume");
    assert_eq!(mirrored["ok"], json!(true));

    let rotated = execute_tool_call(
        "voxel",
        &json!({ "action": "rotate_90", "node_id": nid, "axis": "y", "steps": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("rotate_90");
    assert_eq!(rotated["steps"], json!(1));

    // 8. Enriched inspect reports span & limit flags.
    let inspected = execute_tool_call(
        "voxel",
        &json!({ "action": "inspect", "node_id": nid }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("inspect");
    assert_eq!(inspected["exceeds_vox_limit"], json!(false));
    assert_eq!(inspected["exceeds_greedy_limit"], json!(false));
    assert!(inspected["used_palette_colors"].as_u64().unwrap() >= 1);

    // 9. Direct node-scoped `.vox` export works even in read-only View Renderer mode,
    //    while mutating voxel actions are blocked.
    scene.view_renderer.active = true;
    assert!(execute_tool_call(
        "voxel",
        &json!({ "action": "hollow", "node_id": nid }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    let exported = execute_tool_call(
        "voxel",
        &json!({ "action": "export", "node_id": nid, "filename": "tower_out.vox" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel export allowed in view renderer");
    assert!(exported["file_size_bytes"].as_u64().unwrap() > 20);
    assert!(dir.join("tower_out.vox").exists());

    let read_vr = execute_tool_call(
        "voxel",
        &json!({ "action": "read_voxels", "node_id": nid, "limit": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("read_voxels allowed in view renderer");
    assert_eq!(read_vr["count"].as_u64().unwrap(), 5);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dp4_pl06_sdf_and_rope_rehoming_aliases_and_lowpoly_guards() {
    use crate::translator::dispatch::{legacy_to_grouped, resolve_grouped_tool_call};

    // 1. Canonical grouped re-homing (`PL-06`, `#17`):
    //    - `mesh_sdf_cutout` -> `mesh_edit` (`sdf_cutout`)
    //    - `mesh_simulate_rope_whip` -> `character_rig` (`simulate_rope_whip`)
    assert_eq!(
        legacy_to_grouped("mesh_sdf_cutout"),
        Some(("mesh_edit", "sdf_cutout"))
    );
    assert_eq!(
        legacy_to_grouped("mesh_simulate_rope_whip"),
        Some(("character_rig", "simulate_rope_whip"))
    );
    // Backward-compatible hidden aliases remain operational:
    let (alias_sdf_vox, _) = resolve_grouped_tool_call("voxel", &json!({ "action": "sdf_cutout" }))
        .unwrap()
        .unwrap();
    assert_eq!(alias_sdf_vox, "mesh_sdf_cutout");
    let (alias_sdf_create, _) =
        resolve_grouped_tool_call("mesh_create", &json!({ "action": "sdf_cutout" }))
            .unwrap()
            .unwrap();
    assert_eq!(alias_sdf_create, "mesh_sdf_cutout");
    let (alias_rope, _) =
        resolve_grouped_tool_call("mesh_create", &json!({ "action": "simulate_rope_whip" }))
            .unwrap()
            .unwrap();
    assert_eq!(alias_rope, "mesh_simulate_rope_whip");

    // 2. Pure `LowPoly` tier rejects volumetric `mesh_bridge` (`voxel_remesh`), while allowing
    //    `mesh_sdf_cutout` when within the `low-poly` 10,000-triangle ceiling (`#17`).
    let dir = std::env::temp_dir().join("tessel_dp4_pl06_guards_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project",
        &json!({ "action": "new", "mode": "poly", "type_file": "low-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("new low-poly project");

    let c1 = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "A", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("cube A");
    let c2 = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "B", "kind": "cube", "size": 1.0, "position": [1.5, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("cube B");
    let a_id = c1["node_id"].as_u64().unwrap();
    let b_id = c2["node_id"].as_u64().unwrap();

    // Volumetric SDF remesh bridge is rejected in pure LowPoly tier.
    let err_remesh = execute_tool_call(
        "mesh_edit",
        &json!({ "action": "bridge", "node_id": a_id, "other_node_id": b_id, "mode": "voxel_remesh" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(
        err_remesh.is_err(),
        "mesh_bridge voxel_remesh must be rejected on pure LowPoly tier"
    );

    // SDF cutout works cleanly inside pure LowPoly tier when under the 10,000-triangle ceiling (`#17`).
    let ok_sdf = execute_tool_call(
        "mesh_edit",
        &json!({
            "action": "sdf_cutout",
            "cutout_kind": "box",
            "host_half_extents": [1.0, 1.0, 1.0],
            "cutout_center": [0.0, 0.0, 0.9],
            "cutout_half_extents": [0.25, 0.25, 0.25],
            "resolution": 8
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("sdf_cutout under 10k triangles must succeed on LowPoly tier");
    assert_eq!(ok_sdf["ok"], json!(true));
    assert!(ok_sdf["triangles"].as_u64().unwrap() <= 10_000);

    // 3. RV-02 MCP voxel actions (`split_by_rig`, `flipbook_add_frame`, `flipbook_set_frame`, `flipbook_set_fps`).
    let mut vscene = SceneState::new();
    let mut vhistory = HistoryStack::new();
    let vcreate = execute_tool_call(
        "voxel",
        &json!({ "action": "create_volume", "name": "HeroVox" }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("create_volume");
    let vid = vcreate["node_id"].as_u64().unwrap();
    execute_tool_call(
        "voxel",
        &json!({ "action": "fill_box", "node_id": vid, "min": [0, 0, 0], "max": [1, 10, 1], "palette_index": 1 }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("fill_box");

    let fb_add = execute_tool_call(
        "voxel",
        &json!({ "action": "flipbook_add_frame", "node_id": vid, "name": "Step2", "duplicate_current": true }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("flipbook_add_frame");
    assert_eq!(fb_add["frame_count"], json!(2));
    assert_eq!(fb_add["active_frame"], json!(1));

    let fb_fps = execute_tool_call(
        "voxel",
        &json!({ "action": "flipbook_set_fps", "node_id": vid, "fps": 10.0, "looping": true }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("flipbook_set_fps");
    assert_eq!(fb_fps["fps"], json!(10.0));

    let fb_set = execute_tool_call(
        "voxel",
        &json!({ "action": "flipbook_set_frame", "node_id": vid, "frame_index": 0 }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("flipbook_set_frame");
    assert_eq!(fb_set["active_frame"], json!(0));

    execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "starter" }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("apply_biped_rig");
    let split = execute_tool_call(
        "voxel",
        &json!({ "action": "split_by_rig", "node_id": vid, "hide_source": true }),
        &mut vscene,
        &mut vhistory,
        &dir,
    )
    .expect("split_by_rig");
    assert!(!split["created_parts"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dp5_scene_anim_domain_separation_and_mixamo_retarget_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_dp5_scene_anim_mixamo");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Create a mesh and animate it using `scene_anim` without ever creating a CharacterRig (`CH-01`)
    let mesh = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "PropBox", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create mesh");
    let nid = mesh["node_id"].as_u64().unwrap();

    execute_tool_call(
        "scene_anim",
        &json!({ "action": "create_clip", "name": "ShotA", "duration_secs": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("scene_anim create_clip");
    assert!(
        scene.character_rig.is_none(),
        "scene_anim must never initialize CharacterRig"
    );

    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "set_node_keyframe",
            "clip_name": "ShotA",
            "node_id": nid,
            "time_secs": 1.0,
            "translation": [0.0, 2.5, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set_node_keyframe");
    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "set_visibility_keyframe",
            "clip_name": "ShotA",
            "node_id": nid,
            "time_secs": 1.0,
            "visible": false
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set_visibility_keyframe");
    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "set_camera_keyframe",
            "clip_name": "ShotA",
            "time_secs": 0.0,
            "target": [0.0, 0.0, 0.0],
            "yaw_deg": 0.0,
            "pitch_deg": 15.0,
            "distance": 4.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set_camera_keyframe 0");
    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "set_camera_keyframe",
            "clip_name": "ShotA",
            "time_secs": 2.0,
            "target": [0.0, 2.0, 0.0],
            "yaw_deg": 90.0,
            "pitch_deg": 25.0,
            "distance": 6.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set_camera_keyframe 2");
    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "add_event",
            "clip_name": "ShotA",
            "time_secs": 0.5,
            "name": "DoorOpen",
            "payload": "sfx=creak"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("add_event");

    let play = execute_tool_call(
        "scene_anim",
        &json!({ "action": "set_playback_time", "clip_name": "ShotA", "time_secs": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set_playback_time");
    assert_eq!(play["scope"], json!("scene"));
    assert!(scene.character_rig.is_none());
    assert_eq!(
        scene.effective_node_visibility_override(NodeId(nid)),
        Some(false)
    );
    let cam_pose = scene
        .scene_animation
        .active_camera_pose
        .expect("camera pose sampled");
    assert!((cam_pose.distance - 5.0).abs() < 1e-4);

    let inspected = execute_tool_call(
        "scene_anim",
        &json!({ "action": "inspect_clip", "clip_name": "ShotA" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("inspect_clip");
    assert_eq!(inspected["events"].as_array().unwrap().len(), 1);
    assert_eq!(inspected["camera_keys"].as_array().unwrap().len(), 2);

    // 2. Mixamo retarget via grouped `character_anim(action="retarget_mixamo")` (`CH-04`)
    execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("apply humanoid");

    let ret = execute_tool_call(
        "character_anim",
        &json!({
            "action": "retarget_mixamo",
            "clip_name": "MixamoSprint",
            "duration_secs": 1.0,
            "height_scale": 1.25,
            "tracks": [
                {
                    "bone": "mixamorig:Hips",
                    "keyframes": [
                        { "time_secs": 0.0, "translation": [0.0, 0.0, 0.0], "rotation_deg": [0.0, 0.0, 0.0] },
                        { "time_secs": 0.5, "translation": [0.0, 0.2, 0.0], "rotation_deg": [5.0, 0.0, 0.0] }
                    ]
                },
                {
                    "bone": "mixamorig:LeftArm",
                    "keyframes": [
                        { "time_secs": 0.0, "rotation_deg": [0.0, 0.0, 0.0] },
                        { "time_secs": 0.5, "rotation_deg": [35.0, 0.0, 0.0] }
                    ]
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("retarget_mixamo");
    assert_eq!(ret["ok"], json!(true));
    assert_eq!(ret["mapped_channels"], json!(2));
    assert_eq!(ret["name"], json!("MixamoSprint"));
    let ret_clip = scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .find(|c| c.name == "MixamoSprint")
        .expect("MixamoSprint clip stored");
    assert_eq!(ret_clip.channels.len(), 2);
    history.undo(&mut scene).unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .animations
        .iter()
        .any(|c| c.name == "MixamoSprint"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn te2_poly_four_tier_entity_reports_and_preflight_caps_are_separated() {
    let dir = std::env::temp_dir().join("tessel_te2_poly_tier_separation");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let tiers = [
        ("low-poly", "Low-Poly", "LowPolyMesh", 10_000u64),
        ("low-mid-poly", "Low-Mid-Poly", "LowMidPolyMesh", 30_000u64),
        ("mid-poly", "Mid-Poly", "MidPolyMesh", 100_000u64),
        (
            "mid-high-poly",
            "Mid-High-Poly",
            "MidHighPolyMesh",
            250_000u64,
        ),
    ];

    for (type_file, expected_mode, expected_kind, expected_cap) in tiers {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();

        let created = execute_tool_call(
            "project_new",
            &json!({ "workspace_kind": "tessel", "type_file": type_file }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(created["active_mode"], json!(expected_mode));
        assert_eq!(created["type_file"], json!(type_file));
        assert_eq!(created["max_triangles_per_mesh"], json!(expected_cap));

        let prim = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "kind": "cube", "name": "TierCube", "size": 1.0 }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let cube_id = prim["node_id"].as_u64().unwrap();

        let inspected =
            execute_tool_call("scene_inspect", &json!({}), &mut scene, &mut history, &dir).unwrap();
        let inspected_scene = &inspected["scene"];
        assert_eq!(inspected_scene["active_mode"], json!(expected_mode));
        assert_eq!(inspected_scene["type_file"], json!(type_file));
        assert_eq!(
            inspected_scene["max_triangles_per_mesh"],
            json!(expected_cap)
        );
        let cube_node = inspected_scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == json!(cube_id))
            .expect("cube node present in scene_inspect");
        assert_eq!(cube_node["kind"], json!(expected_kind));
        assert_eq!(cube_node["type_file"], json!(type_file));

        let inspected_mesh = execute_tool_call(
            "mesh_inspect",
            &json!({ "node_id": cube_id }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(inspected_mesh["type_file"], json!(type_file));
        assert_eq!(inspected_mesh["entity_kind"], json!(expected_kind));
        assert_eq!(
            inspected_mesh["max_triangles_per_mesh"],
            json!(expected_cap)
        );

        // mesh_preflight without explicit max_triangles must default to active tier cap, NOT 10_000.
        let preflight =
            execute_tool_call("mesh_preflight", &json!({}), &mut scene, &mut history, &dir)
                .unwrap();
        assert_eq!(preflight["type_file"], json!(type_file));
        assert_eq!(preflight["max_triangles"], json!(expected_cap));
        assert_eq!(
            preflight["budget"]["top_heavy_nodes"][0]["kind"],
            json!(type_file)
        );

        // Upper bound above ABSOLUTE_POLYGUARD_MAX_TRIANGLES (250_000) must be rejected.
        let over_cap = execute_tool_call(
            "mesh_preflight",
            &json!({ "max_triangles": 250_001 }),
            &mut scene,
            &mut history,
            &dir,
        );
        assert!(over_cap.is_err());

        // Save and re-open preserves explicit tier identity in project_open response.
        let filename = format!("{type_file}.tessel");
        execute_tool_call(
            "project_save",
            &json!({ "filename": filename }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let reopened = execute_tool_call(
            "project_open",
            &json!({ "filename": filename }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(reopened["active_mode"], json!(expected_mode));
        assert_eq!(reopened["type_file"], json!(type_file));
        assert_eq!(reopened["max_triangles_per_mesh"], json!(expected_cap));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn te3_mcp_mesh_create_primitive_tier_defaults_segments_sub_5mm_and_preflight_warning() {
    let dir =
        std::env::temp_dir().join(format!("tessel_te3_primitives_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::default();
    let mut history = HistoryStack::default();

    execute_tool_call(
        "project_new",
        &json!({ "type_file": "mid-high-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. Sub-5mm cylinder with explicit segments=24 in mid-high-poly
    let cyl = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "MicroPin",
            "kind": "cylinder",
            "size": [0.0038, 0.0022, 0.0038],
            "segments": 24
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(cyl["clamped"], json!(false));
    assert_eq!(cyl["type_file"], json!("mid-high-poly"));
    assert_eq!(cyl["segments"], json!(24));
    assert_eq!(cyl["smooth_shading"], json!(true));
    assert_eq!(cyl["auto_smooth_angle_deg"], json!(45.0));
    let pin_id = cyl["node_id"].as_u64().unwrap();
    let pin_mesh = &scene.lowpoly_meshes[&NodeId(pin_id)];
    assert_eq!(pin_mesh.vertices.len(), 48);
    assert_eq!(pin_mesh.faces.len(), 26);

    // 2. Coarse cylinder (segments=8) in mid-high-poly triggers COARSE_PRIMITIVE_FOR_TIER preflight warning
    execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "CoarseCyl",
            "kind": "cylinder",
            "size": 0.5,
            "segments": 8
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let preflight =
        execute_tool_call("mesh_preflight", &json!({}), &mut scene, &mut history, &dir).unwrap();
    let issues = preflight["issues"].as_array().unwrap();
    assert!(
        issues
            .iter()
            .any(|i| i["code"] == json!("COARSE_PRIMITIVE_FOR_TIER")),
        "expected COARSE_PRIMITIVE_FOR_TIER in {issues:?}"
    );

    // 3. Thin/elongated beveled_cube passes validate_topology cleanly via MCP
    let bev = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "surface_deform",
            "name": "ThinPlate",
            "kind": "beveled_cube",
            "half_extents": [0.032, 0.044, 0.0032],
            "bevel_radius": 0.001,
            "edge_segments": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let bev_id = bev["node_id"].as_u64().unwrap();
    let topo = execute_tool_call(
        "mesh_validate_topology",
        &json!({ "node_id": bev_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(topo["report"]["is_clean"], json!(true), "topo={topo}");
    assert_eq!(topo["report"]["degenerate_normals"], json!(0));
    assert_eq!(topo["report"]["sliver_triangles"], json!(0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn d20_01_03_grouped_project_new_rollback_snapshot_and_strict_light_hex() {
    let dir = std::env::temp_dir().join(format!("tessel_d20_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let created = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "kind": "cube", "name": "KeepMe" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let keep_id = created["node_id"].as_u64().unwrap();

    // D20-01: Grouped `project(action="new")` inside atomic `scene_batch` must roll back cleanly on failure.
    let batch_err = execute_tool_call(
        "scene_batch",
        &json!({
            "calls": [
                { "name": "project", "arguments": { "action": "new" } },
                { "name": "scene_node", "arguments": { "action": "delete_node", "node_id": 99999 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(batch_err.is_err());
    assert!(
        scene.nodes.contains_key(&tessel_core::NodeId(keep_id)),
        "scene_batch must restore original scene when grouped project(new) is rolled back"
    );

    // D20-01: Same atomic rollback guarantee for `tessel_change`.
    let tc_err = execute_tool_call(
        "tessel_change",
        &json!({
            "targets": [
                { "name": "project", "arguments": { "action": "new" } },
                { "name": "scene_node", "arguments": { "action": "delete_node", "node_id": 99999 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(tc_err.is_err());
    assert!(
        scene.nodes.contains_key(&tessel_core::NodeId(keep_id)),
        "tessel_change must restore original scene when grouped project(new) is rolled back"
    );

    // D20-03: Reject multi-hash, signed hex digits, and newline in light hex parsing.
    for bad_hex in ["###ffffff", "+f+f+f", "#ffffff\n", "\u{00A0}#ffffff"] {
        let err = execute_tool_call(
            "scene_lighting",
            &json!({ "action": "add_light", "kind": "point", "hex": bad_hex }),
            &mut scene,
            &mut history,
            &dir,
        );
        assert!(
            err.is_err(),
            "expected rejection for malformed hex {bad_hex:?}"
        );
    }
    assert!(execute_tool_call(
        "scene_lighting",
        &json!({ "action": "add_light", "kind": "point", "hex": "#ff8800" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn d21_d22_strict_enum_retarget_keyframe_cap_and_side_hop_direction() {
    let dir = std::env::temp_dir().join(format!("tessel_d21_d22_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // D21-02: Strict Level-1 enum normalizer rejects newline/NBSP in mesh_sculpt_sdf `kind`.
    assert!(execute_tool_call(
        "mesh_create",
        &json!({ "action": "surface_deform", "kind": "quad_sphere\n" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // Set up humanoid rig for D22-01 & D22-02.
    execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // D22-01: Reject empty or oversized keyframe track in character_retarget_mixamo.
    let empty_kf_err = execute_tool_call(
        "character_anim",
        &json!({
            "action": "retarget_mixamo",
            "tracks": [{ "bone": "mixamorig:Hips", "keyframes": [] }]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(empty_kf_err.is_err());

    let too_many_kfs: Vec<Value> = (0..2049)
        .map(|i| json!({ "time_secs": (i as f32) * 0.01 }))
        .collect();
    let cap_kf_err = execute_tool_call(
        "character_anim",
        &json!({
            "action": "retarget_mixamo",
            "tracks": [{ "bone": "mixamorig:Hips", "keyframes": too_many_kfs }]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(cap_kf_err.is_err());

    // D22-02: Reject unknown or newline-tainted side_hop direction instead of silent fallback.
    for bad_dir in ["banana", "left\n", "\u{00A0}right"] {
        let dir_err = execute_tool_call(
            "character_anim",
            &json!({
                "action": "generate_action_clip",
                "clip_action": "side_hop",
                "direction": bad_dir
            }),
            &mut scene,
            &mut history,
            &dir,
        );
        assert!(
            dir_err.is_err(),
            "expected error for side_hop direction {bad_dir:?}"
        );
    }
    assert!(execute_tool_call(
        "character_anim",
        &json!({
            "action": "generate_action_clip",
            "clip_action": "side_hop",
            "direction": " left "
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guards_sweep_profile_caps_smooth_and_vat_dry_run_stem_sandbox() {
    let dir = std::env::temp_dir().join("tessel_guards_sweep_vat_regression");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project_new",
        &json!({ "workspace_kind": "tessel", "type_file": "low-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("new low-poly project");

    // 1. mesh_bake_vat dry_run must read `stem` (not stale `output_stem`) and reject traversal/empty.
    for bad_stem in ["../evil", "   ", ".json"] {
        let err = execute_tool_call(
            "tessel_change",
            &json!({
                "action": "batch",
                "dry_run": true,
                "calls": [
                    { "name": "mesh_bake_vat", "arguments": { "stem": bad_stem } }
                ]
            }),
            &mut scene,
            &mut history,
            &dir,
        );
        assert!(
            err.is_err(),
            "expected dry_run rejection for mesh_bake_vat stem={bad_stem:?}"
        );
    }
    let ok_vat = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "dry_run": true,
            "calls": [
                { "name": "mesh_bake_vat", "arguments": { "stem": "cape_vat" } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(
        ok_vat.is_ok(),
        "valid VAT stem should pass dry_run: {ok_vat:?}"
    );

    // 2. mesh_create_sweep guard matches closed_profile + cap_ends + smooth_path math.
    let profile: Vec<Value> = (0..64)
        .map(|i| {
            let a = (i as f32 / 64.0) * std::f32::consts::TAU;
            json!([a.cos() * 0.1, a.sin() * 0.1])
        })
        .collect();
    let path: Vec<Value> = (0..45)
        .map(|i| json!([0.0, i as f32 * 0.05, 0.0]))
        .collect();

    // smooth_path=true => pts=90, spans=89, seg=64 => 11,392 + 124 = 11,516 tris > 10,000 -> blocked.
    let smooth_err = execute_tool_call(
        "mesh_create_sweep",
        &json!({
            "name": "TooDenseSmoothSweep",
            "profile": profile,
            "path": path,
            "closed_profile": true,
            "cap_ends": true,
            "smooth_path": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(smooth_err.structured_code(), "GROUP_TYPE_MISMATCH");

    // smooth_path=false => spans=44, seg=64 => 5,632 + 124 = 5,756 tris <= 10,000 -> allowed.
    let ok_sweep = execute_tool_call(
        "mesh_create_sweep",
        &json!({
            "name": "ValidSweep",
            "profile": profile,
            "path": path,
            "closed_profile": true,
            "cap_ends": true,
            "smooth_path": false
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(
        ok_sweep.is_ok(),
        "valid low-poly sweep should pass: {ok_sweep:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn d20_guards_enforce_morph_cloth_bone_grid_and_weight_paint_tiers() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_d20_tier_guards_test");
    let _ = std::fs::create_dir_all(&dir);

    history
        .execute(
            &mut scene,
            tessel_core::build_standalone_project_init_command(
                tessel_core::AppMode::Poly,
                Some(tessel_core::GroupTypeFile::LowPoly),
            )
            .unwrap(),
        )
        .unwrap();
    execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "LpActor", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = scene.selected_node.unwrap().0;
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({}),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    for (tool, args) in [
        (
            "mesh_morph_delta",
            json!({ "node_id": node_id, "name": "Smile", "vertex_ids": [0], "delta": [0.0, 0.1, 0.0] }),
        ),
        ("mesh_morph_clear", json!({ "node_id": node_id })),
        (
            "mesh_morph_set_deltas",
            json!({ "node_id": node_id, "name": "Smile", "position_deltas": [[0, [0.0, 0.1, 0.0]]] }),
        ),
        (
            "mesh_morph_set_weight",
            json!({ "node_id": node_id, "name": "Smile", "weight": 0.5 }),
        ),
        (
            "character_create_bone_grid",
            json!({ "prefix": "Cape", "cols": 2, "rows": 2, "bind_node": node_id }),
        ),
        (
            "mesh_set_vertex_weights",
            json!({ "node_id": node_id, "vertex_ids": [0], "joints": [0, 1, 2, 0], "weights": [0.5, 0.3, 0.2, 0.0] }),
        ),
    ] {
        let err = execute_tool_call(tool, &args, &mut scene, &mut history, &dir).unwrap_err();
        assert_eq!(
            err.structured_code(),
            "GROUP_TYPE_MISMATCH",
            "LowPoly must reject {tool}"
        );
    }

    // 2-bone hard skinning stays allowed on LowPoly.
    assert!(execute_tool_call(
        "mesh_set_vertex_weights",
        &json!({ "node_id": node_id, "vertex_ids": [0], "joints": [0, 1, 0, 0], "weights": [0.6, 0.4, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2a_vx07_voxel_fill_cone_solid_hollow_validation_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let v_node = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "ConeVol" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create voxel volume");
    let node_id = v_node["node_id"].as_u64().expect("node_id");

    let solid = execute_tool_call(
        "voxel",
        &json!({
            "action": "fill_cone",
            "node_id": node_id,
            "base_center": [0, 0, 0],
            "axis": "y",
            "base_radius": 4.0,
            "top_radius": 2.0,
            "height": 6,
            "color": 4,
            "hollow": false
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("solid cone fill");
    let solid_count = solid["total_voxels"].as_u64().expect("solid count");
    assert!(solid_count > 0);

    history.undo(&mut scene).expect("undo solid cone");
    assert_eq!(
        scene.voxel_volumes[&NodeId(node_id)].voxel_count(),
        0,
        "undo must restore empty volume"
    );

    let hollow = execute_tool_call(
        "voxel_fill_cone",
        &json!({
            "node_id": node_id,
            "base_center": [0, 0, 0],
            "axis": "y",
            "base_radius": 4.0,
            "top_radius": 2.0,
            "height": 6,
            "color": 5,
            "hollow": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("hollow cone fill");
    let hollow_count = hollow["total_voxels"].as_u64().expect("hollow count");
    assert!(hollow_count > 0 && hollow_count < solid_count);

    // Validation traps: both radii 0, invalid height, non-boolean hollow, invalid axis, non-voxel node
    let mesh_node = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "NotVoxel", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create cube");
    let mesh_id = mesh_node["node_id"].as_u64().expect("mesh id");

    for bad_args in [
        json!({ "node_id": node_id, "base_center": [0, 0, 0], "base_radius": 0.0, "top_radius": 0.0, "height": 4 }),
        json!({ "node_id": node_id, "base_center": [0, 0, 0], "base_radius": 2.0, "top_radius": 0.0, "height": 0 }),
        json!({ "node_id": node_id, "base_center": [0, 0, 0], "base_radius": 2.0, "top_radius": 0.0, "height": 4, "hollow": "yes" }),
        json!({ "node_id": node_id, "base_center": [0, 0, 0], "base_radius": 2.0, "top_radius": 0.0, "height": 4, "axis": "w" }),
        json!({ "node_id": mesh_id, "base_center": [0, 0, 0], "base_radius": 2.0, "top_radius": 0.0, "height": 4 }),
    ] {
        assert!(
            matches!(
                execute_tool_call("voxel_fill_cone", &bad_args, &mut scene, &mut history, &dir),
                Err(AiError::InvalidArguments(_))
            ),
            "expected InvalidArguments for {bad_args}"
        );
    }
}

#[test]
fn wave2a_vx07_voxel_crop_erased_count_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let v_node = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "CropVol" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create voxel volume");
    let node_id = v_node["node_id"].as_u64().expect("node_id");

    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": node_id, "min": [-3, 0, -3], "max": [3, 4, 3], "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("fill 7x5x7 box");
    assert_eq!(scene.voxel_volumes[&NodeId(node_id)].voxel_count(), 245);

    let res = execute_tool_call(
        "voxel",
        &json!({
            "action": "crop",
            "node_id": node_id,
            "min": [-1, 1, -1],
            "max": [1, 2, 1]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel crop");
    assert_eq!(res["voxels_erased"], json!(227));
    assert_eq!(res["truncated"], json!(false));
    assert_eq!(res["total_voxels"], json!(18));
    assert_eq!(scene.voxel_volumes[&NodeId(node_id)].voxel_count(), 18);

    history.undo(&mut scene).expect("undo voxel crop");
    assert_eq!(scene.voxel_volumes[&NodeId(node_id)].voxel_count(), 245);
}

#[test]
fn wave2a_vx07_voxel_boolean_ops_traps_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    let target_id = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "TargetVol" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("target vol")["node_id"]
        .as_u64()
        .expect("target id");
    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": target_id, "min": [0, 0, 0], "max": [2, 2, 2], "palette_index": 4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("fill target");

    let op_id = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "OperandVol" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("operand vol")["node_id"]
        .as_u64()
        .expect("op id");
    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": op_id, "min": [0, 0, 0], "max": [2, 2, 2], "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("fill operand");

    // Union with offset [2, 0, 0] -> 27 + 18 = 45 voxels; undo restores 27
    let uni = execute_tool_call(
        "voxel",
        &json!({
            "action": "boolean",
            "node_id": target_id,
            "operand_node_id": op_id,
            "op": "union",
            "offset": [2, 0, 0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel union");
    assert_eq!(uni["total_voxels"], json!(45));
    assert_eq!(
        scene.voxel_volumes[&NodeId(target_id)].get(tessel_core::VoxelCoord::new(2, 1, 1)),
        Some(PaletteIndex::new(5).unwrap())
    );
    history.undo(&mut scene).expect("undo union");
    assert_eq!(scene.voxel_volumes[&NodeId(target_id)].voxel_count(), 27);

    // Subtract with offset [1, 0, 0] -> removes x=1..=2 (18 voxels), leaving 9
    let sub = execute_tool_call(
        "voxel_boolean",
        &json!({
            "node_id": target_id,
            "operand_node_id": op_id,
            "op": "subtract",
            "offset": [1, 0, 0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel subtract");
    assert_eq!(sub["total_voxels"], json!(9));
    history.undo(&mut scene).expect("undo subtract");
    assert_eq!(scene.voxel_volumes[&NodeId(target_id)].voxel_count(), 27);

    // Intersect with offset [2, 0, 0] -> keeps only x=2 (9 voxels)
    let inter = execute_tool_call(
        "voxel_boolean",
        &json!({
            "node_id": target_id,
            "operand_node_id": op_id,
            "op": "intersect",
            "offset": [2, 0, 0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel intersect");
    assert_eq!(inter["total_voxels"], json!(9));
    history.undo(&mut scene).expect("undo intersect");
    assert_eq!(scene.voxel_volumes[&NodeId(target_id)].voxel_count(), 27);

    // Invalid-op traps & non-voxel operand trap
    let mesh_id = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "MeshOperand", "kind": "cube" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create mesh")["node_id"]
        .as_u64()
        .expect("mesh id");

    for bad in [
        json!({ "node_id": target_id, "operand_node_id": op_id, "op": "xor" }),
        json!({ "node_id": target_id, "operand_node_id": op_id, "op": "union\u{200B}" }),
        json!({ "node_id": target_id, "operand_node_id": mesh_id, "op": "union" }),
        json!({ "node_id": target_id, "operand_node_id": 999999, "op": "union" }),
    ] {
        assert!(
            matches!(
                execute_tool_call("voxel_boolean", &bad, &mut scene, &mut history, &dir),
                Err(AiError::InvalidArguments(_))
            ),
            "expected InvalidArguments for {bad}"
        );
    }
}

#[test]
fn wave2a_camera_snap_schema_guard_headless_and_screenshot_description() {
    let desc = crate::tools::schema_registry::describe_action("camera", "snap", None)
        .expect("camera.snap schema");
    assert_eq!(desc["legacy_name"], json!("camera_snap"));
    assert_eq!(
        desc["parameters"]["properties"]["from"]["enum"],
        json!(["scene", "viewport"])
    );

    let shot_desc = crate::tools::schema_registry::describe_action("viewport", "screenshot", None)
        .expect("viewport.screenshot schema");
    let shot_text = shot_desc["description"].as_str().expect("description");
    assert!(shot_text.contains("content[0].text"));
    assert!(shot_text.contains("non-JSON"));
    assert!(shot_text.contains("image"));

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir();

    // View Renderer read-only lock must still allow camera_snap (fails only due to headless GUI check).
    scene.view_renderer.active = true;
    assert!(guards::is_allowed_in_view_renderer(
        "camera_snap",
        &json!({})
    ));
    let err = execute_tool_call(
        "camera",
        &json!({ "action": "snap", "from": "viewport" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect_err("camera_snap needs live GUI viewport");
    assert_eq!(err.structured_code(), "INVALID_ARGUMENTS");
    assert!(err.to_string().contains("live GUI viewport"));
}

#[test]
fn wave2a_scene_add_reference_plane_sandbox_dispatch_undo_and_confirmation() {
    let dir = std::env::temp_dir().join("tessel_wave2a_ref_plane_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create sandbox dir");

    let img_path = dir.join("ref_front.png");
    std::fs::write(&img_path, b"\x89PNG\r\n\x1a\n").expect("write dummy png");
    std::fs::write(dir.join("notes.txt"), b"hello").expect("write txt");

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Direct AI confirmation gating mirrors project_import_module / voxel_import.
    assert!(crate::direct::is_destructive_or_file_write_tool(
        "scene_add_reference_plane"
    ));
    assert!(crate::direct::tool_call_requires_confirmation(
        &crate::direct::PlannedToolCall {
            name: "scene_node".into(),
            arguments: json!({
                "action": "add_reference_plane",
                "name": "Front",
                "path": "ref_front.png",
                "size": [2.0, 3.0]
            }),
        }
    ));

    // Reject path traversal & absolute escape outside sandbox.
    let traversal = execute_tool_call(
        "scene_add_reference_plane",
        &json!({ "name": "Evil", "path": "../escape.png", "size": [1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect_err("must reject traversal");
    assert_eq!(traversal.structured_code(), "EXPORT_PATH_DENIED");

    // Reject unsupported extension, missing file, invalid size, and out-of-range opacity.
    for bad in [
        json!({ "name": "BadExt", "path": "notes.txt", "size": [1.0, 1.0] }),
        json!({ "name": "Missing", "path": "missing.png", "size": [1.0, 1.0] }),
        json!({ "name": "BadSize", "path": "ref_front.png", "size": [0.0, 1.0] }),
        json!({ "name": "BadOpacity", "path": "ref_front.png", "size": [1.0, 1.0], "opacity": 1.5 }),
        json!({ "name": "   ", "path": "ref_front.png", "size": [1.0, 1.0] }),
    ] {
        assert!(
            matches!(
                execute_tool_call(
                    "scene_add_reference_plane",
                    &bad,
                    &mut scene,
                    &mut history,
                    &dir
                ),
                Err(AiError::InvalidArguments(_))
            ),
            "expected InvalidArguments for {bad}"
        );
    }

    #[cfg(unix)]
    {
        let link_path = dir.join("link_ref.png");
        std::os::unix::fs::symlink(&img_path, &link_path).expect("create symlink");
        let sym_err = execute_tool_call(
            "scene_add_reference_plane",
            &json!({ "name": "Link", "path": "link_ref.png", "size": [1.0, 1.0] }),
            &mut scene,
            &mut history,
            &dir,
        )
        .expect_err("must reject symlink");
        assert_eq!(sym_err.structured_code(), "EXPORT_PATH_DENIED");
    }

    // Valid grouped dispatch adds plane and supports Undo/Redo.
    let ok = execute_tool_call(
        "scene_node",
        &json!({
            "action": "add_reference_plane",
            "name": "FrontRef",
            "path": "ref_front.png",
            "position": [0.0, 1.0, -2.0],
            "size": [2.0, 3.0],
            "opacity": 0.6
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("add reference plane");
    assert_eq!(ok["ok"], json!(true));
    assert_eq!(ok["reference_plane_count"], json!(1));
    assert_eq!(scene.reference_planes.len(), 1);
    assert_eq!(scene.reference_planes[0].name, "FrontRef");
    assert_eq!(scene.reference_planes[0].position, [0.0, 1.0, -2.0]);
    assert_eq!(scene.reference_planes[0].size, [2.0, 3.0]);
    assert!((scene.reference_planes[0].opacity - 0.6).abs() < 1e-6);

    history.undo(&mut scene).expect("undo reference plane");
    assert!(scene.reference_planes.is_empty());
    history.redo(&mut scene).expect("redo reference plane");
    assert_eq!(scene.reference_planes.len(), 1);

    // View Renderer mode blocks scene_add_reference_plane.
    scene.view_renderer.active = true;
    let vr_err = execute_tool_call(
        "scene_add_reference_plane",
        &json!({ "name": "Blocked", "path": "ref_front.png", "size": [1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect_err("blocked in View Renderer");
    assert_eq!(vr_err.structured_code(), "VIEW_RENDERER_READ_ONLY");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p1_mg01_mg02_mcp_grouped_hints_and_mode_checks_survive_normalization() {
    let dir = std::env::temp_dir().join(format!("tessel_p1_mg01_mg02_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // MG-01: stdio McpServer::handle_message preserves GS4 self-healing hints on grouped tools.
    let mut server = crate::mcp::McpServer::new(dir.clone());
    let bad_export = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "project",
            "arguments": { "action": "export", "format": "invalid_fmt" }
        }
    });
    let resp = server.handle_message(&bad_export).expect("response");
    assert_eq!(resp["result"]["isError"], json!(true));
    let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
    let msg = serde_json::from_str::<Value>(txt).unwrap()["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        msg.contains("Call project(action=\"describe\", target_action=\"export\")"),
        "expected GS4 hint on stdio MCP, got: {msg}"
    );

    // MG-01 HTTP path: normalize_mcp_tools_call_request + dispatch_mcp_message_with_options.
    let normalized = super::dispatch::normalize_mcp_tools_call_request(&bad_export)
        .expect("normalized grouped request");
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let http_resp = crate::mcp::dispatch_mcp_message_with_options(
        &normalized,
        &mut scene,
        &mut history,
        &dir,
        crate::mcp::McpDispatchOptions::default(),
    )
    .expect("http response");
    let http_txt = http_resp["result"]["content"][0]["text"].as_str().unwrap();
    let http_msg = serde_json::from_str::<Value>(http_txt).unwrap()["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        http_msg.contains("Call project(action=\"describe\", target_action=\"export\")"),
        "expected GS4 hint on HTTP MCP, got: {http_msg}"
    );

    // MG-02: project(action="undo") succeeds under --modes project.
    let mut proj_server =
        crate::mcp::McpServer::with_tool_modes(dir.clone(), vec![crate::tools::ToolMode::Project]);
    let undo_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "project",
            "arguments": { "action": "undo" }
        }
    });
    let undo_resp = proj_server.handle_message(&undo_req).expect("undo resp");
    let undo_txt = undo_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        !undo_txt.contains("TOOL_MODE_DISABLED"),
        "project(action=\"undo\") must not be blocked under --modes project: {undo_txt}"
    );

    // MG-02: voxel(action="sdf_cutout") is mode-allowed under --modes voxel (not TOOL_MODE_DISABLED).
    let mut vox_server =
        crate::mcp::McpServer::with_tool_modes(dir.clone(), vec![crate::tools::ToolMode::Voxel]);
    let sdf_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "voxel",
            "arguments": { "action": "sdf_cutout" }
        }
    });
    let sdf_resp = vox_server.handle_message(&sdf_req).expect("sdf resp");
    let sdf_txt = sdf_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        !sdf_txt.contains("TOOL_MODE_DISABLED"),
        "voxel(action=\"sdf_cutout\") must not be blocked under --modes voxel: {sdf_txt}"
    );

    // MG-02: character_rig(action="simulate_rope_whip") is mode-allowed under --modes character.
    let mut char_server = crate::mcp::McpServer::with_tool_modes(
        dir.clone(),
        vec![crate::tools::ToolMode::Character],
    );
    let rope_req = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "character_rig",
            "arguments": { "action": "simulate_rope_whip" }
        }
    });
    let rope_resp = char_server.handle_message(&rope_req).expect("rope resp");
    let rope_txt = rope_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        !rope_txt.contains("TOOL_MODE_DISABLED"),
        "character_rig(action=\"simulate_rope_whip\") must not be blocked under --modes character: {rope_txt}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p1_mg03_flatten_grouped_args_overwrites_null_placeholders() {
    let raw1 = json!({
        "action": null,
        "args_json": "{\"action\":\"describe\",\"target_action\":\"export\"}"
    });
    let flat1 = super::dispatch::flatten_grouped_args(raw1.as_object().unwrap()).unwrap();
    assert_eq!(flat1["action"], json!("describe"));
    assert_eq!(flat1["target_action"], json!("export"));

    let raw2 = json!({
        "action": "inspect",
        "node_id": null,
        "args_json": "{\"node_id\": 7, \"action\": \"ignored\"}"
    });
    let flat2 = super::dispatch::flatten_grouped_args(raw2.as_object().unwrap()).unwrap();
    assert_eq!(flat2["action"], json!("inspect"));
    assert_eq!(flat2["node_id"], json!(7));
}

#[test]
fn p1_dp01_dp02_dp03_dp04_dp07_px02_pt01_core_ai_fixes() {
    let dir = std::env::temp_dir().join(format!("tessel_p1_combined_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("refs")).unwrap();
    std::fs::write(dir.join("refs/front.png"), b"\x89PNG\r\n\x1a\n").unwrap();

    // DP-01: scene_add_reference_plane stores normalized relative path, never host absolute path.
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let ref_res = execute_tool_call(
        "scene_add_reference_plane",
        &json!({ "name": "Front", "path": "refs/front.png", "size": [1.0, 1.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("add ref plane");
    assert_eq!(scene.reference_planes[0].path, "refs/front.png");
    assert_eq!(ref_res["path"], json!("refs/front.png"));

    // DP-03: LowPoly tier (10k cap) rejects Torus with segments=128 (16,384 tris).
    let mut lp_scene = SceneState::new();
    let mut lp_hist = HistoryStack::new();
    execute_tool_call(
        "project_new",
        &json!({ "mode": "lowpoly", "type_file": "low-poly" }),
        &mut lp_scene,
        &mut lp_hist,
        &dir,
    )
    .unwrap();
    let torus_err = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "torus", "segments": 128 }),
        &mut lp_scene,
        &mut lp_hist,
        &dir,
    );
    assert!(torus_err.is_err(), "Torus(128) must exceed LowPoly 10k cap");

    // PT-01: standalone empty low-poly scene cannot switch group-scene to pixel without mode match.
    let pt_err = execute_tool_call(
        "scene_set_group_type_file",
        &json!({ "type_file": "pixel" }),
        &mut lp_scene,
        &mut lp_hist,
        &dir,
    );
    assert!(
        pt_err.is_err(),
        "cross-medium standalone transition must fail"
    );

    // DP-07: LowPoly blocks mesh_proxy_cage_deform with bake_as_morph & rejects non-numeric floor_y.
    let cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube" }),
        &mut lp_scene,
        &mut lp_hist,
        &dir,
    )
    .unwrap();
    let cube_id = cube["node_id"].as_u64().unwrap();
    let morph_err = execute_tool_call(
        "mesh_proxy_cage_deform",
        &json!({
            "node_id": cube_id,
            "control_deltas": [{ "index": 0, "delta": [0.0, 0.1, 0.0] }],
            "bake_as_morph": "smile"
        }),
        &mut lp_scene,
        &mut lp_hist,
        &dir,
    );
    assert!(morph_err.is_err(), "LowPoly must block bake_as_morph");

    let floor_err = execute_tool_call(
        "mesh_proxy_cage_deform",
        &json!({
            "node_id": cube_id,
            "control_deltas": [{ "index": 0, "delta": [0.0, 0.1, 0.0] }],
            "floor_y": "bad"
        }),
        &mut lp_scene,
        &mut lp_hist,
        &dir,
    );
    assert!(floor_err.is_err(), "non-numeric floor_y must be rejected");

    // DP-04: scene_batch(dry_run: true) with voxel_export must NOT write .vox to disk.
    let mut vox_scene = SceneState::new();
    let mut vox_hist = HistoryStack::new();
    let vox = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "V" }),
        &mut vox_scene,
        &mut vox_hist,
        &dir,
    )
    .unwrap();
    let vox_id = vox["node_id"].as_u64().unwrap();
    execute_tool_call(
        "voxel_fill_box",
        &json!({ "node_id": vox_id, "min": [0, 0, 0], "max": [1, 1, 1], "palette_index": 1 }),
        &mut vox_scene,
        &mut vox_hist,
        &dir,
    )
    .unwrap();
    let dry = execute_tool_call(
        "scene_batch",
        &json!({
            "dry_run": true,
            "calls": [{ "name": "voxel_export", "arguments": { "node_id": vox_id, "filename": "dry_should_not_exist.vox" } }]
        }),
        &mut vox_scene,
        &mut vox_hist,
        &dir,
    )
    .unwrap();
    assert_eq!(dry["results"][0]["dry_run_skipped"], json!(true));
    assert!(!dir.join("dry_should_not_exist.vox").exists());

    // DP-02: voxel_split_by_rig parses region min/max from each region object.
    execute_tool_call(
        "character_apply_biped_rig",
        &json!({ "preset": "humanoid" }),
        &mut vox_scene,
        &mut vox_hist,
        &dir,
    )
    .unwrap();
    let split = execute_tool_call(
        "voxel_split_by_rig",
        &json!({
            "node_id": vox_id,
            "regions": [{ "bone_id": 0, "min": [0, 0, 0], "max": [1, 1, 1] }]
        }),
        &mut vox_scene,
        &mut vox_hist,
        &dir,
    );
    assert!(split.is_ok(), "DP-02 region min/max must parse: {split:?}");

    // PX-02: pixel_inspect enforces cumulative response-wide limit, layer_id when include_pixels=false, and strict frame.
    let mut px_scene = SceneState::new();
    let mut px_hist = HistoryStack::new();
    let canvas = execute_tool_call(
        "pixel_create_canvas",
        &json!({ "name": "Sprite", "width": 8, "height": 8 }),
        &mut px_scene,
        &mut px_hist,
        &dir,
    )
    .unwrap();
    let px_id = canvas["node_id"].as_u64().unwrap();
    execute_tool_call(
        "pixel_draw_rect",
        &json!({ "node_id": px_id, "min": [0, 0], "max": [3, 0], "palette_index": 1, "filled": true }),
        &mut px_scene,
        &mut px_hist,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "pixel_duplicate_frame",
        &json!({ "node_id": px_id, "frame": 0 }),
        &mut px_scene,
        &mut px_hist,
        &dir,
    )
    .unwrap();
    let bad_frame = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": px_id, "frame": -1 }),
        &mut px_scene,
        &mut px_hist,
        &dir,
    );
    assert!(bad_frame.is_err(), "negative frame must be rejected");

    let insp_limit = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": px_id, "include_pixels": true, "limit": 5 }),
        &mut px_scene,
        &mut px_hist,
        &dir,
    )
    .unwrap();
    assert_eq!(insp_limit["pixels_truncated"], json!(true));
    let total_px: usize = insp_limit["frames"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|f| f["layers"].as_array().unwrap())
        .map(|l| l["pixels"].as_array().unwrap().len())
        .sum();
    assert_eq!(total_px, 5, "cumulative limit must cap total pixels at 5");

    let layer_only = execute_tool_call(
        "pixel_inspect",
        &json!({ "node_id": px_id, "include_pixels": false, "layer_id": 999 }),
        &mut px_scene,
        &mut px_hist,
        &dir,
    )
    .unwrap();
    assert!(
        layer_only["frames"][0]["layers"]
            .as_array()
            .unwrap()
            .is_empty(),
        "layer_id filter must apply when include_pixels=false"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2_pt04_scene_create_studio_group_metadata_is_single_undo_step() {
    let dir = std::env::temp_dir().join("tessel_wave2_pt04");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project_new",
        &json!({ "workspace_kind": "tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("init tesselstudio");
    let res = execute_tool_call(
        "scene_create_studio_group",
        &json!({
            "main_group_name": "tower",
            "child_group_name": "walls",
            "type_file": "low-poly",
            "zone_id": "zone-north",
            "occluder_role": "occluder",
            "collision_profile": "static_trimesh"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("scene_create_studio_group");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(
        history.undo_len(),
        1,
        "group creation + RenderRefEntry metadata must be 1 Undo step"
    );

    let child_gp = tessel_core::GroupPath::new("group-scenes/tower/walls").unwrap();
    let child_ref = scene.render_refs.get(&child_gp).expect("child render ref");
    assert_eq!(child_ref.zone_id, "zone-north");
    assert_eq!(child_ref.occluder_role, tessel_core::OccluderRole::Occluder);
    assert_eq!(
        child_ref.collision_profile,
        tessel_core::CollisionProfile::StaticTrimesh
    );
    assert_eq!(
        child_ref.root_node_id.map(|id| id.0),
        res["child_group_node_id"].as_u64()
    );

    history.undo(&mut scene).expect("single undo");
    assert!(!scene.render_refs.contains_key(&child_gp));
    assert!(scene.nodes.is_empty());

    history.redo(&mut scene).expect("single redo");
    let redone = scene
        .render_refs
        .get(&child_gp)
        .expect("redone child render ref");
    assert_eq!(redone.zone_id, "zone-north");
    assert_eq!(redone.occluder_role, tessel_core::OccluderRole::Occluder);
    assert_eq!(
        redone.collision_profile,
        tessel_core::CollisionProfile::StaticTrimesh
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2_px04_resolve_pixel_node_respects_studio_child_group() {
    let dir = std::env::temp_dir().join("tessel_wave2_px04");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project_new",
        &json!({ "workspace_kind": "tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("init tesselstudio");
    let grp = execute_tool_call(
        "scene_create_studio_group",
        &json!({
            "main_group_name": "sprites",
            "child_group_name": "icons",
            "type_file": "pixel"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create pixel studio child group");
    let child_root = tessel_core::NodeId(grp["child_group_node_id"].as_u64().unwrap());

    let drawn = execute_tool_call(
        "pixel_draw",
        &json!({ "pixels": [{ "x": 1, "y": 1, "palette_index": 4 }] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("pixel_draw auto-creates canvas inside selected studio child group");
    let canvas_id = tessel_core::NodeId(drawn["node_id"].as_u64().unwrap());
    assert_eq!(scene.nodes[&canvas_id].parent, Some(child_root));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2_mg05_nested_describe_returns_clear_error_and_mg07_args_json_cap() {
    let dir = std::env::temp_dir().join("tessel_wave2_mg05");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let direct_err = super::dispatch::resolve_grouped_tool_call(
        "voxel",
        &json!({ "action": "describe", "target_action": "fill_box" }),
    )
    .unwrap_err()
    .to_string();
    assert!(
        direct_err.contains("top-level") && !direct_err.contains("unknown action 'describe'"),
        "unexpected error: {direct_err}"
    );

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let batch_err = execute_tool_call(
        "scene_batch",
        &json!({
            "calls": [
                { "name": "voxel", "arguments": { "action": "describe", "target_action": "fill_box" } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        batch_err.contains("top-level") && !batch_err.contains("unknown action 'describe'"),
        "unexpected batch error: {batch_err}"
    );

    let tc_dry_err = execute_tool_call(
        "tessel_change",
        &json!({
            "dry_run": true,
            "targets": [
                { "name": "voxel", "arguments": { "action": "describe", "target_action": "fill_box" } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        tc_dry_err.contains("top-level") && !tc_dry_err.contains("unknown action 'describe'"),
        "unexpected tessel_change dry_run error: {tc_dry_err}"
    );

    // MG-07: args_json > 2 MiB is rejected before JSON parsing.
    let huge_err = super::dispatch::resolve_grouped_tool_call(
        "voxel",
        &json!({ "action": "inspect", "args_json": format!("{{\"pad\":\"{}\"}}", "a".repeat(2 * 1024 * 1024 + 16)) }),
    )
    .unwrap_err()
    .to_string();
    assert!(
        huge_err.contains("exceeds maximum size"),
        "expected size cap error, got: {huge_err}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2_mg09_voxel_fill_cone_supports_palette_index_and_color_alias() {
    let dir = std::env::temp_dir().join("tessel_wave2_mg09");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let filled = execute_tool_call(
        "voxel_fill_cone",
        &json!({
            "base_center": [0, 0, 0],
            "base_radius": 2.0,
            "top_radius": 0.0,
            "height": 3,
            "palette_index": 7
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel_fill_cone with canonical palette_index");
    let nid = tessel_core::NodeId(filled["node_id"].as_u64().unwrap());
    assert_eq!(
        scene.voxel_volumes[&nid].get(tessel_core::VoxelCoord::new(0, 0, 0)),
        Some(tessel_core::PaletteIndex::new(7).unwrap())
    );

    // Backward-compatible legacy `color` alias still works.
    execute_tool_call(
        "voxel_fill_cone",
        &json!({
            "node_id": nid.0,
            "base_center": [0, 0, 0],
            "base_radius": 2.0,
            "top_radius": 0.0,
            "height": 3,
            "color": 9
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel_fill_cone with legacy color alias");
    assert_eq!(
        scene.voxel_volumes[&nid].get(tessel_core::VoxelCoord::new(0, 0, 0)),
        Some(tessel_core::PaletteIndex::new(9).unwrap())
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2_dp09_voxel_import_volume_and_palette_single_undo_step() {
    let dir = std::env::temp_dir().join("tessel_wave2_dp09");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut vol = tessel_core::VoxelVolume::new();
    let custom_idx = tessel_core::PaletteIndex::new(19).unwrap();
    vol.set(tessel_core::VoxelCoord::new(0, 0, 0), Some(custom_idx));

    let mut pal = tessel_core::Palette::default();
    let custom_rgba = tessel_core::Rgba8::rgba(200, 40, 120, 255);
    pal.set(
        custom_idx,
        tessel_core::PaletteEntry::matte("VoxMagenta", custom_rgba),
    );
    let vox_bytes = tessel_io::export_vox_bytes(&vol, &pal).expect("export vox");
    std::fs::write(dir.join("magenta.vox"), &vox_bytes).unwrap();

    let mut scene = SceneState::new();
    let prev_color = scene.palette.get(custom_idx).map(|e| e.color);
    let mut history = HistoryStack::new();

    execute_tool_call(
        "voxel_import",
        &json!({ "filename": "magenta.vox", "name": "MagentaVox" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel_import");
    assert_eq!(
        history.undo_len(),
        1,
        "voxel_import volume + palette must be 1 Undo step"
    );
    assert_eq!(scene.voxel_volumes.len(), 1);
    assert_eq!(
        scene.palette.get(custom_idx).map(|e| e.color),
        Some(custom_rgba)
    );

    history.undo(&mut scene).expect("single undo");
    assert!(scene.voxel_volumes.is_empty());
    assert_eq!(scene.palette.get(custom_idx).map(|e| e.color), prev_color);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave2_dp11_and_dp17_voxel_cylinder_and_crop_atomic_overflow() {
    let dir = std::env::temp_dir().join("tessel_wave2_dp11_dp17");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // DP-11: cylinder exceeding 50,000 voxels fails atomically with BatchLimitExceeded.
    let cyl_err = execute_tool_call(
        "voxel_fill_cylinder",
        &json!({
            "center": [0, 0, 0],
            "radius": 40.0,
            "height": 20,
            "palette_index": 4
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(
        matches!(cyl_err, crate::error::AiError::BatchLimitExceeded),
        "expected BatchLimitExceeded, got: {cyl_err:?}"
    );
    assert!(scene.voxel_volumes.is_empty());

    // DP-17: crop requiring 50,001 erasures fails atomically without partial mutation,
    // while crop requiring exactly 50,000 erasures succeeds with truncated=false.
    let created = execute_tool_call(
        "voxel_create_volume",
        &json!({ "name": "CropVol" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let nid = tessel_core::NodeId(created["node_id"].as_u64().unwrap());
    let color = tessel_core::PaletteIndex::new(4).unwrap();
    {
        let vol = scene.voxel_volumes.get_mut(&nid).unwrap();
        vol.set(tessel_core::VoxelCoord::new(0, 0, 0), Some(color));
        // Add 50,001 voxels strictly outside [0,0,0]..=[0,0,0] (x in 1..=200, y in 0..=250 -> 50,200).
        let mut added = 0usize;
        'fill: for x in 1..=200 {
            for y in 0..=255 {
                vol.set(tessel_core::VoxelCoord::new(x, y, 0), Some(color));
                added += 1;
                if added == 50_001 {
                    break 'fill;
                }
            }
        }
    }
    assert_eq!(scene.voxel_volumes[&nid].voxel_count(), 50_002);

    let crop_err = execute_tool_call(
        "voxel_crop",
        &json!({ "node_id": nid.0, "min": [0, 0, 0], "max": [0, 0, 0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(
        matches!(crop_err, crate::error::AiError::BatchLimitExceeded),
        "expected BatchLimitExceeded on 50,001-voxel crop, got: {crop_err:?}"
    );
    assert_eq!(
        scene.voxel_volumes[&nid].voxel_count(),
        50_002,
        "oversized crop must not partially mutate volume"
    );

    // Remove 1 outside voxel so exactly 50,000 remain outside -> succeeds with truncated=false.
    scene
        .voxel_volumes
        .get_mut(&nid)
        .unwrap()
        .set(tessel_core::VoxelCoord::new(1, 0, 0), None);
    let crop_ok = execute_tool_call(
        "voxel_crop",
        &json!({ "node_id": nid.0, "min": [0, 0, 0], "max": [0, 0, 0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("exact 50,000-voxel crop must succeed");
    assert_eq!(crop_ok["voxels_erased"], json!(50_000));
    assert_eq!(crop_ok["truncated"], json!(false));
    assert_eq!(crop_ok["total_voxels"], json!(1));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue_36_mcp_cylinder_cone_validate_topology_preflight_and_recalculate_normals() {
    let dir = std::env::temp_dir().join(format!("tessel_issue36_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Fresh cylinder & cone primitives must pass validate_topology cleanly with zero winding issues.
    let cyl = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "kind": "cylinder", "name": "Cyl36", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let cyl_id = cyl["node_id"].as_u64().unwrap();

    let cone = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "kind": "cone", "name": "Cone36", "size": 2.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let cone_id = cone["node_id"].as_u64().unwrap();

    for nid in [cyl_id, cone_id] {
        let topo = execute_tool_call(
            "mesh_material",
            &json!({ "action": "validate_topology", "node_id": nid }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(topo["report"]["is_clean"], json!(true), "topo={topo}");
        assert_eq!(topo["report"]["inconsistent_winding_edges"], json!(0));
        assert_eq!(topo["report"]["inverted_shell_count"], json!(0));
    }

    // 2. Corrupt cylinder side quads (0..8) to reproduce legacy inside-out cylinders.
    execute_tool_call(
        "mesh_edit",
        &json!({ "action": "flip_normals", "node_id": cyl_id, "face_ids": [0, 1, 2, 3, 4, 5, 6, 7] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let broken_topo = execute_tool_call(
        "mesh_material",
        &json!({ "action": "validate_topology", "node_id": cyl_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(broken_topo["report"]["is_clean"], json!(false));
    assert_eq!(
        broken_topo["report"]["inconsistent_winding_edges"],
        json!(16)
    );

    let pf = execute_tool_call(
        "mesh_material",
        &json!({ "action": "preflight" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let issues = pf["issues"].as_array().unwrap();
    assert!(
        issues
            .iter()
            .any(|i| i["code"] == json!("INCONSISTENT_WINDING")),
        "expected INCONSISTENT_WINDING in preflight issues: {issues:?}"
    );

    // 3. Batch-repair via mesh_edit(action="recalculate_normals") and verify undoability.
    let fixed = execute_tool_call(
        "mesh_edit",
        &json!({ "action": "recalculate_normals", "node_id": cyl_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(fixed["ok"], json!(true));
    assert_eq!(fixed["flipped_faces"], json!(8));
    assert_eq!(fixed["closed_shells"], json!(1));
    assert_eq!(fixed["is_clean"], json!(true));
    assert_eq!(fixed["inconsistent_winding_edges"], json!(0));
    assert_eq!(fixed["inverted_shell_count"], json!(0));

    // 4. Undo restores the broken cylinder deterministically.
    execute_tool_call(
        "project",
        &json!({ "action": "undo" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let undone_topo = execute_tool_call(
        "mesh_material",
        &json!({ "action": "validate_topology", "node_id": cyl_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(undone_topo["report"]["is_clean"], json!(false));
    assert_eq!(
        undone_topo["report"]["inconsistent_winding_edges"],
        json!(16)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue_31_restore_unified_undo_atomic_apply_and_mesh_import_roundtrip() {
    let dir = std::env::temp_dir().join(format!("tessel_issue31_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Create a studio workspace with a child group and baseline node, then save checkpoint `rt_cp`.
    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "mode": "poly",
            "type_file": "low-poly",
            "group_name": "main",
            "child_group_name": "props"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "kind": "cube",
            "name": "PreBox",
            "position": [0.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "project",
        &json!({ "action": "checkpoint", "checkpoint_action": "save", "name": "rt_cp" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. Apply 4 positioned cubes via tessel_change(action="apply") -> must record 4 atomic turns (not 8).
    let apply_res = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "apply",
            "targets": [
                { "group_path": "group-scenes/main/props", "name": "mesh_create_primitive", "arguments": { "name": "RT_Page1", "kind": "cube", "position": [1.0, 0.0, 0.0] } },
                { "group_path": "group-scenes/main/props", "name": "mesh_create_primitive", "arguments": { "name": "RT_Page2", "kind": "cube", "position": [2.0, 0.0, 0.0] } },
                { "group_path": "group-scenes/main/props", "name": "mesh_create_primitive", "arguments": { "name": "RT_Page3", "kind": "cube", "position": [3.0, 0.0, 0.0] } },
                { "group_path": "group-scenes/main/props", "name": "mesh_create_primitive", "arguments": { "name": "RT_Page4", "kind": "cube", "position": [4.0, 0.0, 0.0] } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(apply_res["ok"], json!(true));
    assert_eq!(apply_res["applied_count"], json!(4));

    let insp = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        insp["active_turns"],
        json!(5),
        "PreBox (1 direct turn) + 4 positioned primitive targets must be 5 atomic turns, not 9: {insp}"
    );

    // 2. Single-step history undo removes RT_Page4 atomically (not half-undone at [0,0,0]).
    execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "undo", "steps": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(
        scene.nodes.values().all(|n| n.name != "RT_Page4"),
        "steps=1 undo must remove RT_Page4 completely"
    );
    assert!(scene.nodes.values().any(|n| n.name == "RT_Page3"));

    // 3. project(undo) operates on the unified chronological timeline: removes RT_Page3 (NOT PreBox!).
    execute_tool_call(
        "project",
        &json!({ "action": "undo" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene.nodes.values().all(|n| n.name != "RT_Page3"));
    assert!(scene.nodes.values().any(|n| n.name == "RT_Page2"));
    assert!(scene.nodes.values().any(|n| n.name == "PreBox"));

    // 4. tessel_change(history, redo, steps=1) restores RT_Page3 cleanly.
    execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "redo", "steps": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene.nodes.values().any(|n| n.name == "RT_Page3"));

    // 5. project(restore, name="rt_cp") invalidates zombie TesselChangeHistory turns.
    execute_tool_call(
        "project",
        &json!({ "action": "restore", "name": "rt_cp" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(scene.nodes.values().all(|n| !n.name.starts_with("RT_Page")));
    let post_restore = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(post_restore["active_turns"], json!(0));
    assert_eq!(post_restore["can_undo"], json!(false));
    assert_eq!(post_restore["can_redo"], json!(false));

    let redo_err = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "redo", "steps": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert!(
        matches!(
            redo_err,
            crate::error::AiError::Core(tessel_core::CoreError::EmptyHistory)
        ),
        "expected clean EmptyHistory after project_restore, never NODE_NOT_FOUND; got {redo_err:?}"
    );

    // 6. Export .obj, .stl, and textured .glb, then round-trip via mesh_create(action="import").
    let pre_id = scene
        .nodes
        .values()
        .find(|n| n.name == "PreBox")
        .unwrap()
        .id;
    execute_tool_call(
        "mesh_material",
        &json!({ "action": "fill_texture", "node_id": pre_id.0, "palette_index": 5 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    for (fname, fmt) in [
        ("qa_out.obj", "obj"),
        ("qa_out.stl", "stl"),
        ("qa_out.glb", "glb"),
    ] {
        execute_tool_call(
            "project",
            &json!({ "action": "export", "filename": fname, "format": fmt }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
    }

    let imp_obj = execute_tool_call(
        "mesh_create",
        &json!({ "action": "import", "filename": "qa_out.obj", "name": "ImpObj" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_obj["format"], json!("obj"));
    assert_eq!(imp_obj["welded_vertices"], json!(true));
    assert_eq!(imp_obj["vertices"], json!(8));
    assert_eq!(imp_obj["faces"], json!(12));

    let imp_stl = execute_tool_call(
        "mesh_create",
        &json!({ "action": "import", "filename": "qa_out.stl", "name": "ImpStl" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_stl["format"], json!("stl"));
    assert_eq!(imp_stl["welded_vertices"], json!(true));
    assert_eq!(imp_stl["vertices"], json!(8));
    assert_eq!(imp_stl["faces"], json!(12));

    let imp_glb = execute_tool_call(
        "mesh_create",
        &json!({ "action": "import", "filename": "qa_out.glb", "name": "ImpGlb" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(imp_glb["format"], json!("glb"));
    assert_eq!(imp_glb["has_texture"], json!(true));
    assert_eq!(imp_glb["faces"], json!(12));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue_32_anatomical_limits_ik_copy_transform_stick_gizmo_and_ergonomics() {
    let dir = std::env::temp_dir().join(format!("tessel_issue32_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Setup humanoid rig in character mode.
    execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. Apply humanoid anatomical limits and verify reachable forward 2-bone IK & chain IK converge (< 0.01 m).
    let lim_res = execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_anatomical_limits", "species": "humanoid", "clamp_current_pose": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lim_res["ok"], json!(true));

    let target = [0.35_f32, 1.25_f32, 0.35_f32];
    let ik_res = execute_tool_call(
        "character_anim",
        &json!({
            "action": "solve_ik",
            "root_bone_id": 6,
            "mid_bone_id": 7,
            "end_bone_id": 8,
            "target": target,
            "pole_vector": [0.0, 0.0, -1.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let reached = ik_res["reached"].as_array().unwrap();
    let r_vec = glam::Vec3::new(
        reached[0].as_f64().unwrap() as f32,
        reached[1].as_f64().unwrap() as f32,
        reached[2].as_f64().unwrap() as f32,
    );
    let dist_err = (r_vec - glam::Vec3::from_array(target)).length();
    assert!(
        dist_err < 0.01,
        "2-bone IK after humanoid anatomical limits must converge < 0.01m, got {dist_err} (res={ik_res})"
    );
    let mid_x = ik_res["rotations_deg"]["mid"][0].as_f64().unwrap();
    assert!(
        mid_x < -30.0,
        "elbow must flex forward (-X), not lock at 0 deg; got mid_x={mid_x}"
    );

    // Also verify multi-bone chain IK converges after limits.
    execute_tool_call(
        "character_anim",
        &json!({ "action": "reset_pose" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_anim",
        &json!({
            "action": "solve_chain_ik",
            "bone_ids": [5, 6, 7, 8],
            "target": target,
            "pole_vector": [0.0, 0.0, -1.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let live_chain = execute_tool_call(
        "character_anim",
        &json!({ "action": "get_live_pose", "bone_ids": [8] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let hand_pos = live_chain["bones"][0]["world_position"].as_array().unwrap();
    let hand_vec = glam::Vec3::new(
        hand_pos[0].as_f64().unwrap() as f32,
        hand_pos[1].as_f64().unwrap() as f32,
        hand_pos[2].as_f64().unwrap() as f32,
    );
    let chain_err = (hand_vec - glam::Vec3::from_array(target)).length();
    assert!(
        chain_err < 0.02,
        "chain IK after humanoid limits must converge cleanly, got {chain_err}m"
    );

    // 2. CopyTransform copies source pose rotation without corrupting target rest offset.
    execute_tool_call(
        "character_anim",
        &json!({ "action": "reset_pose" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_rig",
        &json!({
            "action": "set_constraint",
            "name": "Test_Copy",
            "kind": "copy_transform",
            "bone_id": 10,
            "source_bone_id": 6,
            "weight": 1.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_anim",
        &json!({ "action": "set_bone_pose", "bone_id": 6, "rotation_deg": [-40.0, 20.0, 10.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let live_copy = execute_tool_call(
        "character_anim",
        &json!({ "action": "get_live_pose", "bone_ids": [6, 10] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let b10 = live_copy["bones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bone_id"] == json!(10))
        .unwrap();
    let b10_pos_x = b10["world_position"][0].as_f64().unwrap();
    assert!(
        (b10_pos_x + 0.22).abs() < 1e-3,
        "RightUpperArm rest world X must remain -0.22, got {b10_pos_x}"
    );
    let b10_rot = b10["local_rotation_deg"].as_array().unwrap();
    assert!(
        (b10_rot[0].as_f64().unwrap() + 40.0).abs() < 0.5
            && (b10_rot[1].as_f64().unwrap() - 20.0).abs() < 0.5
            && (b10_rot[2].as_f64().unwrap() - 10.0).abs() < 0.5,
        "RightUpperArm must copy source pose rotation [-40, 20, 10], got {b10_rot:?}"
    );

    // 3. stick_gizmo_pose honors chain_len > 1 on both primary and mirrored chains.
    execute_tool_call(
        "character_rig",
        &json!({ "action": "set_constraint", "name": "Test_Copy", "remove": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    // Clear anatomical limits for raw stick gizmo test so +pitch isn't clamped by elbow 0 deg max.
    for bid in [6, 7, 10, 11] {
        execute_tool_call(
            "character_rig",
            &json!({ "action": "set_bone_properties", "bone_id": bid, "clear_rotation_limits": true }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
    }
    execute_tool_call(
        "character_anim",
        &json!({ "action": "reset_pose" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "character_anim",
        &json!({
            "action": "stick_gizmo_pose",
            "bone_id": 6,
            "mode": "pitch",
            "angle_deg": 37.0,
            "snap_deg": 15.0,
            "chain_len": 2,
            "mirror_lr": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let gizmo_pose = execute_tool_call(
        "character_anim",
        &json!({ "action": "get_live_pose", "bone_ids": [6, 7, 10, 11] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    for bid in [6u64, 7, 10, 11] {
        let entry = gizmo_pose["bones"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["bone_id"] == json!(bid))
            .unwrap();
        let rot = entry["local_rotation_deg"].as_array().unwrap();
        let mag = rot
            .iter()
            .map(|v| v.as_f64().unwrap().abs())
            .fold(0.0_f64, f64::max);
        assert!(
            mag > 10.0,
            "bone {bid} must receive non-zero rotation with chain_len=2 & mirror_lr=true, got {rot:?}"
        );
    }

    // 4. create_bone_grid accepts string bind_node & bind_node_name, remove_keyframe returns clear error,
    //    and get_live_pose is allowed in read-only View Renderer mode.
    execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "kind": "plane", "name": "Hero_Cape" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let grid_by_str = execute_tool_call(
        "character_rig",
        &json!({ "action": "create_bone_grid", "prefix": "CapeA", "cols": 2, "rows": 2, "bind_node": "Hero_Cape" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(grid_by_str["ok"], json!(true));
    let grid_by_name = execute_tool_call(
        "character_rig",
        &json!({ "action": "create_bone_grid", "prefix": "CapeB", "cols": 2, "rows": 2, "bind_node_name": "Hero_Cape" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(grid_by_name["ok"], json!(true));

    let rm_err = execute_tool_call(
        "character_anim",
        &json!({ "action": "remove_keyframe", "clip_index": 0, "bone_id": 6, "time_secs": 0.777 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        rm_err.contains("no keyframe found for bone_id 6"),
        "expected descriptive missing-keyframe error, got: {rm_err}"
    );

    scene.view_renderer.active = true;
    let vr_pose = execute_tool_call(
        "character_anim",
        &json!({ "action": "get_live_pose", "bone_names": ["LeftUpperArm"] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(vr_pose["ok"], json!(true));
    assert_eq!(vr_pose["bone_count"], json!(1));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue_29_texturing_layers_auto_uv_tiling_paint_diagnostics_and_inspect_clear() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_issue_29_texturing_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Paint layers: mesh_layer_delete activates nearest visible layer, and
    // mesh_fill_smart_material preserves existing paint layers (targeting active layer).
    let layered_node = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "T_Layers_Stack", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "mesh_fill_texture",
        &json!({ "node_id": layered_node, "palette_index": 3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let rust = execute_tool_call(
        "mesh_layer_add",
        &json!({ "node_id": layered_node, "name": "Rust" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(rust["layer_count"], json!(2));
    let rust_id = rust["layer_id"].as_u64().unwrap();
    let gold = execute_tool_call(
        "mesh_layer_add",
        &json!({ "node_id": layered_node, "name": "GoldTrim" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(gold["layer_count"], json!(3));
    let gold_id = gold["layer_id"].as_u64().unwrap();

    // Hide Rust (layer 2), then delete active GoldTrim (layer 3) -> must activate Base (layer 1), not hidden Rust.
    execute_tool_call(
        "mesh_layer_set",
        &json!({ "node_id": layered_node, "layer_id": rust_id, "visible": false, "opacity": 0.3 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let del = execute_tool_call(
        "mesh_layer_delete",
        &json!({ "node_id": layered_node, "layer_id": gold_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(del["active_layer_id"], json!(1));
    let list_after_del = execute_tool_call(
        "mesh_layer_list",
        &json!({ "node_id": layered_node }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(list_after_del["active_layer_id"], json!(1));

    // Add TopDetail layer, then run mesh_fill_smart_material -> must preserve all 3 layers!
    let top = execute_tool_call(
        "mesh_layer_add",
        &json!({ "node_id": layered_node, "name": "TopDetail" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let top_id = top["layer_id"].as_u64().unwrap();
    let sm = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({
            "node_id": layered_node,
            "preset": "stone_weathered",
            "roughness_variation": 0.25,
            "resolution": 64,
            "samples": 8
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(sm["ok"], json!(true));
    assert_eq!(sm["layer_count"], json!(3));
    assert_eq!(sm["active_layer_id"], json!(top_id));
    assert_eq!(sm["roughness_attached"], json!(true));
    let list_after_sm = execute_tool_call(
        "mesh_layer_list",
        &json!({ "node_id": layered_node }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(list_after_sm["layers"].as_array().unwrap().len(), 3);
    assert_eq!(list_after_sm["active_layer_id"], json!(top_id));

    // 2. UV-less meshes: mesh_fill_pattern and mesh_paint_spot persist auto-UVs -> 0 MISSING_UVS in preflight.
    let pat_node = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "T_Pat_NoUV", "kind": "cube", "size": 1.0, "position": [3.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let pat_res = execute_tool_call(
        "mesh_fill_pattern",
        &json!({ "node_id": pat_node, "pattern": "brick", "resolution": 64 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pat_res["auto_unwrapped"], json!(true));
    let pat_uv = execute_tool_call(
        "mesh_analyze_curvature_uv",
        &json!({ "node_id": pat_node, "texture_resolution": 64 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        pat_uv["uv_texel_density"]["out_of_bounds_face_count"],
        json!(0)
    );
    assert!(
        pat_uv["uv_texel_density"]["max_texels_per_meter"]
            .as_f64()
            .unwrap()
            > 0.0
    );

    let bare_paint_node = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "T_Paint_BareCube", "kind": "cube", "size": 1.2, "position": [6.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let bare_paint = execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": bare_paint_node,
            "point": [0.0, 0.6, 0.6],
            "normal": [0.0, 0.0, 1.0],
            "radius_world": 0.3,
            "palette_index": 6
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(bare_paint["auto_unwrapped"], json!(true));
    assert_eq!(bare_paint["hit"], json!(true));
    assert!(bare_paint["painted_pixels"].as_u64().unwrap() > 0);

    let preflight =
        execute_tool_call("mesh_preflight", &json!({}), &mut scene, &mut history, &dir).unwrap();
    let missing_uv_issues: Vec<_> = preflight["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["code"] == "MISSING_UVS")
        .collect();
    assert!(
        missing_uv_issues.is_empty(),
        "expected 0 MISSING_UVS preflight warnings, got: {missing_uv_issues:?}"
    );

    // 3. Tiled UVs outside [0, 1] preserved unclamped by mesh_set_face_uvs.
    let tile_node = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "T_UV_TileTest", "kind": "cube", "size": 1.2, "position": [-3.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "mesh_set_face_uvs",
        &json!({
            "node_id": tile_node,
            "face_id": 0,
            "uvs": [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let tile_uv = execute_tool_call(
        "mesh_analyze_curvature_uv",
        &json!({ "node_id": tile_node, "texture_resolution": 512 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let max_tpm = tile_uv["uv_texel_density"]["max_texels_per_meter"]
        .as_f64()
        .unwrap();
    let expected_tpm = (4.0 * 512.0) / 1.2;
    assert!(
        (max_tpm - expected_tpm).abs() < 1.0,
        "expected 4x tiled texel density ~{expected_tpm:.2} px/m, got {max_tpm:.2}"
    );

    // 4. mesh_paint_spot diagnostics: painted_pixels, hit, hit_face_id, active_layer_id, space=local vs world.
    let sphere_node = execute_tool_call(
        "mesh_create_primitive",
        &json!({
            "name": "T_Paint_WorldPt",
            "kind": "sphere",
            "size": 1.4,
            "anchor": "center",
            "position": [1.5, 0.8, -6.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    execute_tool_call(
        "mesh_fill_texture",
        &json!({ "node_id": sphere_node, "palette_index": 2 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    // Passing world point [2.2, 0.8, -6.0] in default local space misses the local [-0.7..0.7] sphere.
    let miss = execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": sphere_node,
            "point": [2.2, 0.8, -6.0],
            "normal": [1.0, 0.0, 0.0],
            "radius_world": 0.35,
            "palette_index": 6
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(miss["space"], json!("local"));
    assert_eq!(miss["painted_pixels"], json!(0));
    assert_eq!(miss["hit"], json!(false));
    assert!(miss["hit_face_id"].is_null());

    // Passing the exact same world point with space="world" transforms into local [0.7, 0, 0] and hits!
    let world_hit = execute_tool_call(
        "mesh_paint_spot",
        &json!({
            "node_id": sphere_node,
            "space": "world",
            "point": [2.2, 0.8, -6.0],
            "normal": [1.0, 0.0, 0.0],
            "radius_world": 0.35,
            "palette_index": 6
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(world_hit["space"], json!("world"));
    assert_eq!(world_hit["hit"], json!(true));
    assert!(world_hit["painted_pixels"].as_u64().unwrap() > 0);
    assert!(world_hit["hit_face_id"].is_u64());

    // 5. mesh_inspect texture/material/NPR/layer metadata & mesh_clear_texture lightmap/roughness targets.
    execute_tool_call(
        "mesh_bake_maps",
        &json!({
            "node_id": layered_node,
            "maps": ["lightmap"],
            "resolution": 32,
            "samples": 4
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let inspected = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": layered_node }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inspected["has_texture"], json!(true));
    assert_eq!(inspected["has_normal_map"], json!(true));
    assert_eq!(inspected["has_ao_map"], json!(true));
    assert_eq!(inspected["has_lightmap"], json!(true));
    assert_eq!(inspected["has_roughness_map"], json!(true));
    assert_eq!(inspected["has_uvs"], json!(true));
    assert_eq!(inspected["layer_count"], json!(3));
    assert_eq!(inspected["active_layer_id"], json!(top_id));
    assert!(inspected["npr_slots"].is_object());
    assert!(inspected["material"].is_object());

    // Selectively clear lightmap -> only lightmap cleared; roughness & albedo stay attached.
    execute_tool_call(
        "mesh_clear_texture",
        &json!({ "node_id": layered_node, "target": "lightmap" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let after_lm = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": layered_node }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(after_lm["has_lightmap"], json!(false));
    assert_eq!(after_lm["has_roughness_map"], json!(true));
    assert_eq!(after_lm["has_texture"], json!(true));

    // Selectively clear roughness -> only roughness cleared; albedo & normal stay attached.
    execute_tool_call(
        "mesh_clear_texture",
        &json!({ "node_id": layered_node, "target": "roughness" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let after_rough = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": layered_node }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(after_rough["has_roughness_map"], json!(false));
    assert_eq!(after_rough["has_texture"], json!(true));
    assert_eq!(after_rough["has_normal_map"], json!(true));

    // Undo restores roughness map.
    history.undo(&mut scene).unwrap();
    assert!(scene.lowpoly_meshes[&NodeId(layered_node)]
        .roughness_map
        .is_some());

    // target="all" clears color, normal, ao, lightmap, and roughness together.
    execute_tool_call(
        "mesh_clear_texture",
        &json!({ "node_id": layered_node, "target": "all" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let after_all = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": layered_node }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(after_all["has_texture"], json!(false));
    assert_eq!(after_all["has_normal_map"], json!(false));
    assert_eq!(after_all["has_ao_map"], json!(false));
    assert_eq!(after_all["has_lightmap"], json!(false));
    assert_eq!(after_all["has_roughness_map"], json!(false));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue_35_thin_walled_material_and_palette_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_issue_35_thin_walled_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Storefront_Pane", "kind": "cube", "size": [3.0, 2.5, 0.08] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let node_id = created["node_id"].as_u64().unwrap();

    // Default thin_walled is false.
    let before = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(before["material"]["thin_walled"], json!(false));

    // Set thin_walled=true via mesh_set_material.
    let updated = execute_tool_call(
        "mesh_set_material",
        &json!({
            "node_id": node_id,
            "transmission": 0.88,
            "ior": 1.52,
            "roughness": 0.06,
            "thin_walled": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(updated["thin_walled"], json!(true));
    assert!(scene.lowpoly_meshes[&NodeId(node_id)].material.thin_walled);

    let after = execute_tool_call(
        "mesh_inspect",
        &json!({ "node_id": node_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(after["material"]["thin_walled"], json!(true));

    // Undo restores thin_walled=false.
    history.undo(&mut scene).unwrap();
    assert!(!scene.lowpoly_meshes[&NodeId(node_id)].material.thin_walled);

    // Palette thin_walled round-trip via palette_set_color and palette_set_material.
    let pal_set = execute_tool_call(
        "palette_set_color",
        &json!({
            "palette_index": 20,
            "name": "ArchGlass",
            "hex": "#181C20",
            "transmission": 0.88,
            "ior": 1.52,
            "roughness": 0.06,
            "thin_walled": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pal_set["thin_walled"], json!(true));
    assert!(
        scene
            .palette
            .get(PaletteIndex::new(20).unwrap())
            .unwrap()
            .thin_walled
    );

    let pal_mat = execute_tool_call(
        "palette_set_material",
        &json!({ "palette_index": 20, "thin_walled": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(pal_mat["thin_walled"], json!(false));
    assert!(
        !scene
            .palette
            .get(PaletteIndex::new(20).unwrap())
            .unwrap()
            .thin_walled
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue15_tesselstudio_mcp_parity_and_geometry_regression() {
    let dir = std::env::temp_dir().join("tessel_issue15_regression");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. project(action="new", workspace_kind="tesselstudio") resolves type_file & max_triangles_per_mesh,
    //    and scene_node(action="inspect") + scene_summary_json include workspace_kind="tesselstudio".
    let new_res = execute_tool_call(
        "project",
        &json!({ "action": "new", "workspace_kind": "tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("project new tesselstudio");
    assert_eq!(new_res["workspace_kind"], json!("tesselstudio"));
    assert_eq!(new_res["type_file"], json!("low-poly"));
    assert_eq!(new_res["max_triangles_per_mesh"], json!(10_000));
    assert!(scene.studio_render_config.structural_clay_only);

    let inspect_full = execute_tool_call(
        "scene_node",
        &json!({ "action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("scene_node inspect full");
    assert_eq!(
        inspect_full["scene"]["workspace_kind"],
        json!("tesselstudio")
    );
    assert_eq!(inspect_full["scene"]["type_file"], json!("low-poly"));
    assert_eq!(
        inspect_full["scene"]["max_triangles_per_mesh"],
        json!(10_000)
    );

    let inspect_summary = execute_tool_call(
        "scene_node",
        &json!({ "action": "inspect", "summary_only": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("scene_node inspect summary_only");
    assert_eq!(
        inspect_summary["scene"]["workspace_kind"],
        json!("tesselstudio")
    );
    assert_eq!(
        crate::translator::scene_summary_json(&scene)["workspace_kind"],
        json!("tesselstudio")
    );

    // 2. MCP toggle for studio_render_config.structural_clay_only via viewport(set_shading_mode) & undo,
    //    plus viewport(set_view_renderer) reporting effective_structural_clay=false when active=true.
    let clay_off = execute_tool_call(
        "viewport",
        &json!({ "action": "set_shading_mode", "structural_clay_only": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("toggle structural_clay_only off");
    assert_eq!(clay_off["structural_clay_only"], json!(false));
    assert!(!scene.studio_render_config.structural_clay_only);
    history.undo(&mut scene).unwrap();
    assert!(scene.studio_render_config.structural_clay_only);

    let vr_on = execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("enable view renderer");
    assert_eq!(vr_on["active"], json!(true));
    assert_eq!(vr_on["effective_structural_clay"], json!(false));
    let vr_off = execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": false, "structural_clay_only": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("disable view renderer and clay");
    assert_eq!(vr_off["active"], json!(false));
    assert_eq!(vr_off["structural_clay_only"], json!(false));
    assert!(!scene.studio_render_config.structural_clay_only);

    // 3. Create a studio group and test thin beveled_cube slab, scatter template preservation, and blondel_stairs docs.
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "create_studio_group",
            "main_group_name": "courtyard",
            "child_group_name": "props",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create courtyard/props group");

    let slab = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "surface_deform",
            "kind": "beveled_cube",
            "name": "Gravel_Zen_Bed",
            "group_path": "group-scenes/courtyard/props",
            "half_extents": [3.18, 0.025, 3.18],
            "bevel_radius": 0.02,
            "edge_segments": 2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create thin beveled_cube slab");
    let slab_tris = slab["triangles"].as_u64().unwrap();
    assert!(
        slab_tris < 1500,
        "thin beveled_cube slab should be < 1500 tris, got {slab_tris}"
    );

    // 4. scene_spatial(action="scatter", mode="instances") preserves template transform by default,
    //    and allows keep_template_transform=false opt-in.
    let petal = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "kind": "cube",
            "name": "Sakura_Petal_Tmpl",
            "group_path": "group-scenes/courtyard/props",
            "position": [1.6, 0.055, 0.35],
            "size": [0.1, 0.02, 0.1]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create petal template");
    let petal_id = NodeId(petal["node_id"].as_u64().unwrap());
    let authored_pos = scene.nodes[&petal_id].transform.translation;

    let scat_keep = execute_tool_call(
        "scene_spatial",
        &json!({
            "action": "scatter",
            "node_id": petal_id.0,
            "count": 8,
            "center": [0.0, 2.0, 0.0],
            "radius": 2.0,
            "mode": "instances",
            "seed": 11
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("scatter instances keeping template");
    assert_eq!(scat_keep["keep_template_transform"], json!(true));
    assert_eq!(scat_keep["extra_instances"], json!(8));
    assert!(
        (scene.nodes[&petal_id].transform.translation - authored_pos).length() < 1e-5,
        "template node transform must remain unchanged when keep_template_transform defaults to true"
    );

    let scat_move = execute_tool_call(
        "scene_spatial",
        &json!({
            "action": "scatter",
            "node_id": petal_id.0,
            "count": 8,
            "center": [0.0, 2.0, 0.0],
            "radius": 2.0,
            "mode": "instances",
            "keep_template_transform": false,
            "seed": 11
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("scatter instances opting into moving template");
    assert_eq!(scat_move["keep_template_transform"], json!(false));
    assert_eq!(scat_move["extra_instances"], json!(7));

    // 5. blondel_stairs schema explicitly documents ascent direction & origin, and response reports orientation.
    let desc = execute_tool_call(
        "mesh_create",
        &json!({ "action": "describe", "target_action": "blondel_stairs" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("describe blondel_stairs");
    let desc_text = desc.to_string();
    assert!(
        desc_text.contains("+Z") && desc_text.contains("-Z") && desc_text.contains("origin"),
        "blondel_stairs schema description must document ascent direction and origin: {desc_text}"
    );
    let stairs = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "blondel_stairs",
            "name": "Garden_Stairs",
            "group_path": "group-scenes/courtyard/props",
            "total_rise_m": 1.02,
            "width_m": 1.2
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create blondel_stairs");
    assert_eq!(stairs["orientation"]["ascent_axis"], json!("+Z"));
    assert_eq!(stairs["orientation"]["entry_facing"], json!("-Z"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue18_live_mcp_inner_action_history_blade_uv_and_mirror_regression() {
    let dir = std::env::temp_dir().join("tessel_issue18_regression");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "group_name": "qa_lab",
            "child_group_name": "mesh_tests",
            "type_file": "mid-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("init tesselstudio qa_lab/mesh_tests");

    // 1. tessel_change(action="apply") populates tessel_change(action="history") with undoable blocks.
    let apply_res = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "apply",
            "targets": [
                {
                    "name": "mesh_create_primitive",
                    "group_path": "group-scenes/qa_lab/mesh_tests",
                    "arguments": {
                        "name": "QA_MirrorCube",
                        "kind": "cube",
                        "size": 1.0,
                        "position": [0.5, 0.0, 0.0]
                    }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("tessel_change apply");
    assert_eq!(apply_res["applied_count"], json!(1));
    let cube_id = apply_res["created_node_ids"][0].as_u64().unwrap();

    let hist_after_apply = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("history after apply");
    assert!(
        hist_after_apply["active_blocks"].as_u64().unwrap() >= 1,
        "tessel_change(apply) must record history blocks: {hist_after_apply}"
    );
    assert_eq!(hist_after_apply["can_undo"], json!(true));

    // 2. tessel_change(action="batch") populates tessel_change(action="history") AND honors
    //    inner_action_key aliases (checkpoint_action, preset_action) without silently saving on delete!
    execute_tool_call(
        "project",
        &json!({ "action": "checkpoint", "checkpoint_action": "save", "name": "qa_cp" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("save qa_cp");
    assert_eq!(history.list_checkpoints().len(), 1);

    // Build a biped rig so character_pose_preset can save a preset inside batch.
    execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "group_path": "group-scenes/qa_lab/mesh_tests" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("apply biped rig");

    let blocks_before_batch = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["active_turns"]
        .as_u64()
        .unwrap();

    let batch_res = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "calls": [
                {
                    "name": "project_checkpoint",
                    "arguments": { "checkpoint_action": "delete", "name": "qa_cp" }
                },
                {
                    "name": "character_pose_preset",
                    "arguments": { "preset_action": "save", "name": "QA_Pose1" }
                },
                {
                    "name": "mesh_apply_transform",
                    "arguments": { "node_id": cube_id }
                },
                {
                    "name": "mesh_mirror",
                    "arguments": { "node_id": cube_id, "axis": "x", "merge_original": true }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("tessel_change batch with inner_action_key aliases & mirror");
    assert_eq!(batch_res["ok"], json!(true));
    assert_eq!(batch_res["results"][0]["action"], json!("delete"));
    assert_eq!(batch_res["results"][0]["deleted"], json!(true));
    assert_eq!(
        history.list_checkpoints().len(),
        0,
        "checkpoint_action='delete' inside batch must actually delete qa_cp, never silently save"
    );
    assert_eq!(batch_res["results"][1]["ok"], json!(true));
    assert_eq!(batch_res["results"][3]["faces"], json!(10));
    assert_eq!(batch_res["results"][3]["vertices"], json!(12));

    let hist_after_batch = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("history after batch");
    assert!(
        hist_after_batch["active_turns"].as_u64().unwrap() > blocks_before_batch,
        "tessel_change(batch) must record undoable history turns: {hist_after_batch}"
    );

    // Unrecognized *_action key on project_checkpoint must be rejected instead of silently saving.
    let bad_cp = execute_tool_call(
        "project_checkpoint",
        &json!({ "wrong_action": "delete", "name": "should_not_save" }),
        &mut scene,
        &mut history,
        &dir,
    );
    assert!(bad_cp.is_err());
    assert_eq!(history.list_checkpoints().len(), 0);

    // 3. mesh_create_blade(fuller=true, serration=true) + normalize_texel_density -> 0 flipped & high uniformity.
    let blade = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "blade",
            "name": "QA_Blade",
            "group_path": "group-scenes/qa_lab/mesh_tests",
            "fuller": true,
            "serration": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create blade");
    let blade_id = blade["node_id"].as_u64().unwrap();

    execute_tool_call(
        "mesh_material",
        &json!({
            "action": "normalize_texel_density",
            "node_id": blade_id,
            "target_px_per_unit": 256,
            "texture_size": 512
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("normalize blade texel density");

    let uv_diag = execute_tool_call(
        "mesh_material",
        &json!({ "action": "analyze_curvature_uv", "node_id": blade_id, "texture_size": 512 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("analyze blade UV");
    assert_eq!(uv_diag["uv_texel_density"]["flipped_face_count"], json!(0));
    assert!(
        uv_diag["uv_texel_density"]["uniformity_ratio"]
            .as_f64()
            .unwrap()
            >= 0.80,
        "expected blade uniformity >= 0.80 after normalize_texel_density, got: {}",
        uv_diag["uv_texel_density"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue12_live_http_mcp_defects_regression_suite() {
    let dir = std::env::temp_dir().join("tessel_issue12_mcp_regression");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. character_rig(action="list_bones") without rig returns clean empty response (not INVALID_ARGUMENTS).
    let no_rig = execute_tool_call(
        "character_rig",
        &json!({ "action": "list_bones" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("list_bones without rig must succeed");
    assert_eq!(no_rig["ok"], json!(true));
    assert_eq!(no_rig["has_rig"], json!(false));
    assert_eq!(no_rig["bones"], json!([]));
    assert_eq!(no_rig["count"], json!(0));
    assert_eq!(no_rig["bone_count"], json!(0));

    // 2. Setup a mid-high-poly TesselStudio workspace and configure palette slot with SSS, alpha, Fresnel & dissolve.
    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "type_file": "mid-high-poly",
            "group_name": "char_studio",
            "child_group_name": "body"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("init mid-high-poly studio");

    execute_tool_call(
        "palette",
        &json!({
            "action": "set_color",
            "palette_index": 1,
            "name": "Skin_Base",
            "hex": "#F2C4A1",
            "roughness": 0.8,
            "wrap_sss_strength": 0.55,
            "sss_tint": [0.98, 0.42, 0.28]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set Skin_Base");

    execute_tool_call(
        "palette",
        &json!({
            "action": "set_color",
            "palette_index": 19,
            "name": "Sweat_Drop",
            "hex": "#D8F3FF",
            "alpha": 210,
            "roughness": 0.06,
            "transmission": 0.62,
            "ior": 1.33,
            "fresnel_fade_power": 2.4,
            "dissolve_threshold": 0.12
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("set Sweat_Drop");

    // 3. tessel://palette/current exposes full alpha/rgba/SSS/Fresnel/dissolve fields with clean f32 JSON rounding.
    let pal = palette_summary_json(&scene);
    let pal_text = pal.to_string();
    assert!(
        !pal_text.contains("0.8000000119") && !pal_text.contains("1.3300000429"),
        "palette summary must not contain f32->f64 float bloat: {pal_text}"
    );
    let colors = pal["colors"].as_array().unwrap();
    let skin = colors.iter().find(|c| c["index"] == json!(1)).unwrap();
    assert_eq!(skin["alpha"], json!(255));
    assert_eq!(skin["wrap_sss_strength"], json!(0.55));
    assert_eq!(skin["sss_tint"], json!([0.98, 0.42, 0.28]));
    let sweat = colors.iter().find(|c| c["index"] == json!(19)).unwrap();
    assert_eq!(sweat["alpha"], json!(210));
    assert_eq!(sweat["rgba"], json!([216, 243, 255, 210]));
    assert_eq!(sweat["roughness"], json!(0.06));
    assert_eq!(sweat["transmission"], json!(0.62));
    assert_eq!(sweat["ior"], json!(1.33));
    assert_eq!(sweat["fresnel_fade_power"], json!(2.4));
    assert_eq!(sweat["dissolve_threshold"], json!(0.12));

    // 4. tessel://scene/summary serializes f32 values cleanly without f32->f64 bloat.
    let summary_text = scene_summary_json(&scene).to_string();
    assert!(
        !summary_text.contains("0.1199999973") && !summary_text.contains("0.4000000059"),
        "scene summary must not contain f32->f64 float noise: {summary_text}"
    );

    // 5. structural_clay_only exposed via viewport(action="set_shading_mode").
    let clay_toggle = execute_tool_call(
        "viewport",
        &json!({ "action": "set_shading_mode", "structural_clay_only": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("toggle structural_clay_only");
    assert_eq!(clay_toggle["structural_clay_only"], json!(false));
    assert_eq!(
        scene_summary_json(&scene)["studio_render_config"]["structural_clay_only"],
        json!(false)
    );

    // 6. mesh_bridge(mode="voxel_remesh") -> manifold, clean, and warns when thin feature falls below 2x cell step.
    let body_res = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "FootBlock",
            "kind": "cube",
            "size": [0.8, 0.8, 0.8],
            "palette_index": 1
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create FootBlock");
    let body_id = body_res["node_id"].as_u64().unwrap();

    let toe_res = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "ThinToe",
            "kind": "capsule",
            "size": [0.015, 0.05, 0.015],
            "position": [0.0, 0.05, 0.41],
            "palette_index": 1
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("create ThinToe");
    let toe_id = toe_res["node_id"].as_u64().unwrap();

    let bridged = execute_tool_call(
        "mesh_edit",
        &json!({
            "action": "bridge",
            "mode": "voxel_remesh",
            "target_node_id": body_id,
            "other_node_id": toe_id,
            "resolution": 24,
            "blend_radius": 0.008,
            "smooth_iterations": 2,
            "output_name": "Remeshed_Foot"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("voxel_remesh bridge");
    assert_eq!(bridged["non_manifold_edges"], json!(0));
    assert_eq!(bridged["sliver_triangles"], json!(0));
    assert_eq!(bridged["is_clean"], json!(true));
    assert_eq!(bridged["is_watertight"], json!(true));
    assert!(
        bridged["warnings"]
            .as_array()
            .is_some_and(|w| !w.is_empty()),
        "expected voxel_remesh thin-feature resolution warning: {bridged}"
    );
    let remeshed_id = bridged["node_id"].as_u64().unwrap();

    // 7. analyze_curvature_uv on unwrapped-free remeshed mesh reports has_uvs=false, missing_uv_face_count > 0, and out_of_bounds_face_count=0.
    let uv_report = execute_tool_call(
        "mesh_material",
        &json!({ "action": "analyze_curvature_uv", "node_id": remeshed_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("analyze_curvature_uv");
    let uv_td = &uv_report["uv_texel_density"];
    assert_eq!(uv_td["has_uvs"], json!(false));
    assert_eq!(uv_td["missing_uv_face_count"], uv_td["face_count"]);
    assert_eq!(uv_td["out_of_bounds_face_count"], json!(0));

    // 8. preflight exposes budget.poly_triangles matching budget.lowpoly_triangles.
    let preflight = execute_tool_call(
        "mesh_material",
        &json!({ "action": "preflight" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("preflight");
    assert_eq!(
        preflight["budget"]["poly_triangles"],
        preflight["budget"]["lowpoly_triangles"]
    );

    // 9. tessel_change(action="batch") + saturated undo stack (max_depth=4, continue_on_error=true)
    //    must still record turns into tessel_change(action="history") without ever dropping them!
    let mut small_scene = SceneState::new();
    let mut small_history = HistoryStack::with_limits(4, 16 * 1024 * 1024);
    for i in 0..6 {
        execute_tool_call(
            "mesh_create",
            &json!({ "action": "primitive", "name": format!("SatCube_{i}"), "kind": "cube" }),
            &mut small_scene,
            &mut small_history,
            &dir,
        )
        .expect("create saturated cube");
    }
    assert_eq!(small_history.undo_len(), 4);
    let turns_before = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut small_scene,
        &mut small_history,
        &dir,
    )
    .unwrap()["active_turns"]
        .as_u64()
        .unwrap();
    assert!(turns_before >= 4, "direct tools must populate history");

    execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "continue_on_error": true,
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "PostSat_A", "kind": "cube" } },
                { "name": "mesh_create_primitive", "arguments": { "name": "PostSat_B", "kind": "cube" } }
            ]
        }),
        &mut small_scene,
        &mut small_history,
        &dir,
    )
    .expect("continue_on_error batch at saturated undo stack");
    let turns_after = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut small_scene,
        &mut small_history,
        &dir,
    )
    .unwrap();
    assert_eq!(turns_after["can_undo"], json!(true));
    assert!(
        turns_after["active_turns"].as_u64().unwrap() >= turns_before + 2,
        "saturated undo stack continue_on_error batch must still record history turns: {turns_after}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue17_live_qa_defects_regression_suite() {
    let dir = std::env::temp_dir().join("tessel_issue17_qa_regression_suite");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // -------------------------------------------------------------------------
    // 1. #17.1: TesselStudio multi-MainGroup rig auto-skinning isolation & floor clamping
    // -------------------------------------------------------------------------
    history
        .execute(&mut scene, tessel_core::Command::SetStudioWorkspace(true))
        .unwrap();

    // Create unrelated highway MainGroup with static_trimesh circuit + street_props (exact #17 repro)
    for (main_name, child_name, tf, collision) in [
        (
            "highway",
            "assembled_circuit",
            "low-poly",
            Some("static_trimesh"),
        ),
        ("highway", "street_props", "low-poly", None),
        ("qa_lab", "mesh_tests", "low-poly", None),
        ("qa_lab", "voxel_tests", "voxel", None),
    ] {
        let mut req = json!({
            "action": "create_studio_group",
            "main_group_name": main_name,
            "child_group_name": child_name,
            "type_file": tf
        });
        if let Some(cp) = collision {
            req["collision_profile"] = json!(cp);
        }
        execute_tool_call("scene_node", &req, &mut scene, &mut history, &dir).unwrap();
    }

    let circuit_gp = tessel_core::GroupPath::new("group-scenes/highway/assembled_circuit").unwrap();
    assert_eq!(
        scene.render_refs[&circuit_gp].collision_profile,
        tessel_core::CollisionProfile::StaticTrimesh
    );

    let circuit_root = scene.render_refs[&circuit_gp].root_node_id.unwrap();
    scene.selected_node = Some(circuit_root);
    let road = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "Road_N1",
            "kind": "cube",
            "size": [10.0, 0.2, 20.0],
            "position": [0.0, -0.2, 10.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let road_id = road["node_id"].as_u64().unwrap();
    let terrain = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "Terrain_Slab",
            "kind": "cube",
            "size": [34.0, 0.2, 34.0],
            "position": [0.0, -0.2, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let terrain_id = terrain["node_id"].as_u64().unwrap();

    // Street prop in unrelated MainGroup (collision_profile = None)
    let props_gp = tessel_core::GroupPath::new("group-scenes/highway/street_props").unwrap();
    scene.selected_node = scene.render_refs[&props_gp].root_node_id;
    let lamp = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "Lamp_Post",
            "kind": "cylinder",
            "size": [0.2, 4.0, 0.2],
            "position": [5.0, 0.0, 5.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let lamp_id = lamp["node_id"].as_u64().unwrap();

    // Character capsule in separate MainGroup (`group-scenes/qa_lab/mesh_tests`)
    let qa_gp = tessel_core::GroupPath::new("group-scenes/qa_lab/mesh_tests").unwrap();
    scene.selected_node = scene.render_refs[&qa_gp].root_node_id;
    let body = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "QA_RigBody",
            "kind": "capsule",
            "size": [0.4, 1.8, 0.4],
            "position": [0.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let body_id = body["node_id"].as_u64().unwrap();

    // Apply humanoid rig WITHOUT explicit scoping args -> defaults to active ChildGroup (`qa_lab/mesh_tests`)
    let rig_res = execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "humanoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("apply humanoid rig in studio workspace");
    assert_eq!(rig_res["ok"], json!(true));
    assert_eq!(
        rig_res["scoped_groups"],
        json!(["group-scenes/qa_lab/mesh_tests"])
    );
    assert_eq!(rig_res["skinned_node_ids"], json!([body_id]));

    let road_w = execute_tool_call(
        "character_rig",
        &json!({ "action": "inspect_weights", "node_name": "Road_N1" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        road_w["skinned"],
        json!(false),
        "static_trimesh road must NEVER be auto-skinned: {road_w}"
    );
    assert_eq!(road_w["influences"], json!([]));

    let lamp_w = execute_tool_call(
        "character_rig",
        &json!({ "action": "inspect_weights", "node_name": "Lamp_Post" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        lamp_w["skinned"],
        json!(false),
        "unrelated MainGroup prop must NEVER be auto-skinned: {lamp_w}"
    );

    let body_w = execute_tool_call(
        "character_rig",
        &json!({ "action": "inspect_weights", "node_name": "QA_RigBody" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(body_w["skinned"], json!(true));
    assert!(!body_w["influences"].as_array().unwrap().is_empty());

    // Generate gait clip, play mid-stride, and clamp to floor -> must NOT launch +7m into sky!
    execute_tool_call(
        "character_anim",
        &json!({
            "action": "generate_gait_clip",
            "name": "QA_Walk",
            "species": "humanoid",
            "speed_mps": 1.4
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("generate walk clip");
    execute_tool_call(
        "character_anim",
        &json!({ "action": "set_playback_time", "clip_name": "QA_Walk", "time_secs": 0.25 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let clamped = execute_tool_call(
        "character_anim",
        &json!({
            "action": "clamp_to_floor",
            "floor_y": 0.0,
            "surface_node_id": terrain_id,
            "solve_foot_ik": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("clamp_to_floor");
    let min_y_before = clamped["min_y_before"].as_f64().unwrap();
    let delta_y = clamped["delta_y"].as_f64().unwrap();
    assert!(
        min_y_before > -1.0 && delta_y.abs() < 1.0,
        "character_clamp_to_floor must only inspect character nodes (not swung 34m road/terrain): {clamped}"
    );

    // Explicit auto_skin=false, target_node_ids, and group_path scoping + Undo roundtrip
    let no_skin = execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "humanoid", "auto_skin": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(no_skin["skinned_node_ids"], json!([]));
    assert_eq!(
        execute_tool_call(
            "character_rig",
            &json!({ "action": "inspect_weights", "node_id": body_id }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap()["skinned"],
        json!(false)
    );
    let explicit_ids = execute_tool_call(
        "character_rig",
        &json!({
            "action": "apply_biped_rig",
            "preset": "humanoid",
            "target_node_ids": [body_id, road_id]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    // StaticTrimesh road_id is still excluded even if passed; body_id is skinned.
    assert_eq!(explicit_ids["skinned_node_ids"], json!([body_id]));
    assert_eq!(
        execute_tool_call(
            "character_rig",
            &json!({ "action": "inspect_weights", "node_id": lamp_id }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap()["skinned"],
        json!(false)
    );
    let explicit_gp = execute_tool_call(
        "character_rig",
        &json!({
            "action": "apply_biped_rig",
            "preset": "humanoid",
            "group_path": "group-scenes/qa_lab/mesh_tests"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(explicit_gp["skinned_node_ids"], json!([body_id]));

    // Undo / Redo roundtrip on apply_biped_rig preserves exact skin_scope & unrigged_nodes.
    let scope_after_gp = scene
        .character_rig
        .as_ref()
        .and_then(|r| r.skin_scope.clone());
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .and_then(|r| r.skin_scope.as_deref())
            .map(|s| s.auto_skin_disabled),
        Some(true),
        "undo must restore prior target_node_ids scope"
    );
    history.redo(&mut scene).unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .and_then(|r| r.skin_scope.clone()),
        scope_after_gp,
        "redo must restore explicit group_path scope verbatim"
    );

    // Append a second sub-skeleton after auto_skin=false with explicit group_path -> skins appended group only!
    execute_tool_call(
        "character_rig",
        &json!({ "action": "apply_biped_rig", "preset": "humanoid", "auto_skin": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let appended_gp = execute_tool_call(
        "character_rig",
        &json!({
            "action": "apply_biped_rig",
            "preset": "starter",
            "append": true,
            "prefix": "P2_",
            "offset": [2.0, 0.0, 0.0],
            "group_path": "group-scenes/qa_lab"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(appended_gp["skinned_node_ids"], json!([body_id]));
    // Restore clean single humanoid rig scoped to qa_lab/mesh_tests for subsequent assertions.
    execute_tool_call(
        "character_rig",
        &json!({
            "action": "apply_biped_rig",
            "preset": "humanoid",
            "group_path": "group-scenes/qa_lab/mesh_tests"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // -------------------------------------------------------------------------
    // 2. #17.2: voxel_convert_to_lowpoly (dual_contouring & greedy) on hollowed ellipsoid
    // -------------------------------------------------------------------------
    let vox_gp = tessel_core::GroupPath::new("group-scenes/qa_lab/voxel_tests").unwrap();
    scene.selected_node = scene.render_refs[&vox_gp].root_node_id;
    let vox_res = execute_tool_call(
        "voxel",
        &json!({ "action": "create_volume", "name": "HollowEllipsoid" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let vox_id = vox_res["node_id"].as_u64().unwrap();
    execute_tool_call(
        "voxel",
        &json!({
            "action": "fill_ellipsoid",
            "node_id": vox_id,
            "center": [0, 5, 0],
            "radii": [4.5, 4.5, 4.5],
            "palette_index": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "voxel",
        &json!({ "action": "hollow", "node_id": vox_id, "thickness": 1 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    for mode in ["dual_contouring", "greedy"] {
        let conv = execute_tool_call(
            "voxel",
            &json!({
                "action": "convert_to_lowpoly",
                "node_id": vox_id,
                "name": format!("Hollow_{mode}"),
                "mode": mode
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let mesh_id = conv["new_node_id"].as_u64().unwrap();
        assert_eq!(conv["is_clean"], json!(true), "conv {mode}: {conv}");
        assert_eq!(conv["non_manifold_edges"], json!(0), "conv {mode}: {conv}");
        let topo = execute_tool_call(
            "mesh_material",
            &json!({ "action": "validate_topology", "node_id": mesh_id }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(
            topo["report"]["non_manifold_edges"],
            json!(0),
            "{mode} hollowed ellipsoid must have 0 non-manifold edges: {topo}"
        );
        assert_eq!(
            topo["report"]["inverted_shell_count"],
            json!(0),
            "{mode} hollowed ellipsoid cavity must not count as inverted shell: {topo}"
        );
        assert_eq!(
            topo["report"]["is_clean"],
            json!(true),
            "{mode} hollowed ellipsoid must be clean: {topo}"
        );
    }

    // -------------------------------------------------------------------------
    // 3. #17.3: mesh_sdf_cutout works in low-poly groups & exposed on mesh_edit
    // -------------------------------------------------------------------------
    // Note: scene.selected_node is currently inside the auto-created `low-poly` ChildGroup
    // from voxel_convert_to_lowpoly above!
    let grouped_tools = crate::tools::tool_definitions();
    let mesh_edit_tool = grouped_tools
        .iter()
        .find(|t| t["name"] == "mesh_edit")
        .expect("mesh_edit tool definition");
    let mesh_edit_actions = mesh_edit_tool["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(
        mesh_edit_actions.contains(&json!("sdf_cutout")),
        "mesh_edit must publicly expose sdf_cutout"
    );

    let cut_res = execute_tool_call(
        "mesh_edit",
        &json!({
            "action": "sdf_cutout",
            "name": "LowPolyCylCutout",
            "cutout_kind": "cylinder_fraction",
            "fraction": 0.5,
            "radius": 0.25
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("mesh_sdf_cutout must succeed inside low-poly ChildGroup under 10k triangles");
    assert_eq!(cut_res["ok"], json!(true));
    assert!(cut_res["triangles"].as_u64().unwrap() <= 10_000);
    let cut_id = cut_res["node_id"].as_u64().unwrap();
    let cut_topo = execute_tool_call(
        "mesh_material",
        &json!({ "action": "validate_topology", "node_id": cut_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(cut_topo["report"]["is_clean"], json!(true));

    // Also callable via mesh_create(action="sdf_cutout") alias
    let cut_alias = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "sdf_cutout",
            "name": "AliasCutout",
            "cutout_kind": "box",
            "resolution": 8
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("mesh_create(sdf_cutout) alias");
    assert_eq!(cut_alias["ok"], json!(true));

    // Exceeding the 10,000-triangle low-poly ceiling gives accurate triangle error (never "cannot host PolyMesh").
    let over_err = execute_tool_call(
        "mesh_edit",
        &json!({
            "action": "sdf_cutout",
            "cutout_kind": "cylinder_fraction",
            "fraction": 0.5,
            "radius": 0.25,
            "resolution": 48
        }),
        &mut scene,
        &mut history,
        &dir,
    );
    if let Err(err) = over_err {
        let msg = err.to_string();
        assert!(
            !msg.contains("cannot host PolyMesh"),
            "tier rejection must not emit bogus 'cannot host PolyMesh' error: {msg}"
        );
    }

    // -------------------------------------------------------------------------
    // 4. #17.4: scene_anim(set_node_keyframe) persists rotation_deg in scene_inspect_clip
    // -------------------------------------------------------------------------
    scene.selected_node = scene.render_refs[&qa_gp].root_node_id;
    let sphere = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "QA_Sphere", "kind": "sphere", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let sphere_id = sphere["node_id"].as_u64().unwrap();
    let set_kf = execute_tool_call(
        "scene_anim",
        &json!({
            "action": "set_node_keyframe",
            "clip_name": "QA_SceneAnim",
            "node_name": "QA_Sphere",
            "time_secs": 2.0,
            "translation": [0.0, 1.0, 0.0],
            "rotation_deg": [0.0, 180.0, 0.0],
            "interpolation": "ease_in_out"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let set_rot = set_kf["rotation_deg"].as_array().unwrap();
    assert!((set_rot[1].as_f64().unwrap() - 180.0).abs() < 1e-2);

    let inspected_clip = execute_tool_call(
        "scene_anim",
        &json!({ "action": "inspect_clip", "clip_name": "QA_SceneAnim" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let kf0 = &inspected_clip["node_transform_tracks"][0]["keyframes"][0];
    let rot = kf0["rotation_deg"]
        .as_array()
        .expect("scene_inspect_clip must include rotation_deg");
    assert!(rot[0].as_f64().unwrap().abs() < 1e-2);
    assert!(
        (rot[1].as_f64().unwrap() - 180.0).abs() < 1e-2,
        "expected rotation_deg=[0, 180, 0], got {rot:?}"
    );
    assert!(rot[2].as_f64().unwrap().abs() < 1e-2);

    // -------------------------------------------------------------------------
    // 5. #17.5: project(undo) <-> tessel_change(history) lockstep sync
    // -------------------------------------------------------------------------
    let hist_before = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(hist_before["can_undo"], json!(true));
    let turns_before = hist_before["active_turns"].as_u64().unwrap();
    assert!(turns_before > 0);

    let undo_res = execute_tool_call(
        "project",
        &json!({ "action": "undo" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(undo_res["ok"], json!(true));
    let hist_after = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        hist_after["active_turns"].as_u64().unwrap(),
        turns_before - 1,
        "project(undo) and tessel_change(history) must stay in lockstep"
    );
    assert_eq!(hist_after["can_redo"], json!(true));

    // -------------------------------------------------------------------------
    // 6. #17.6: mesh_paint_spot telemetry & bake_spring_bones distinct errors
    // -------------------------------------------------------------------------
    let paint_hit = execute_tool_call(
        "mesh_material",
        &json!({
            "action": "paint_spot",
            "node_id": sphere_id,
            "space": "local",
            "point": [0.0, 0.5, 0.5],
            "normal": [0.0, 0.0, 1.0],
            "radius_world": 0.25,
            "palette_index": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(paint_hit["space"], json!("local"));
    assert!(paint_hit["painted_pixels"].as_u64().unwrap() > 0);
    assert_eq!(paint_hit["covered_texels"], paint_hit["painted_pixels"]);
    assert_eq!(paint_hit["hit"], json!(true));

    let paint_miss = execute_tool_call(
        "mesh_material",
        &json!({
            "action": "paint_spot",
            "node_id": sphere_id,
            "space": "world",
            "point": [99.0, 99.0, 99.0],
            "normal": [0.0, 1.0, 0.0],
            "radius_world": 0.1,
            "palette_index": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(paint_miss["space"], json!("world"));
    assert_eq!(paint_miss["painted_pixels"], json!(0));
    assert_eq!(paint_miss["covered_texels"], json!(0));
    assert_eq!(paint_miss["hit"], json!(false));
    assert!(
        !paint_miss["warnings"].as_array().unwrap().is_empty(),
        "zero-pixel paint stroke must include a diagnostic warning"
    );

    // bake_spring_bones: distinct errors for invalid clip vs missing spring_stiffness
    let err_bad_clip = execute_tool_call(
        "character_rig",
        &json!({ "action": "bake_spring_bones", "clip_name": "NonexistentClip" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        err_bad_clip.contains("unknown animation clip"),
        "expected invalid clip error, got: {err_bad_clip}"
    );

    let err_bad_idx = execute_tool_call(
        "character_rig",
        &json!({ "action": "bake_spring_bones", "clip_index": 99 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        err_bad_idx.contains("clip index 99 not found")
            && !err_bad_idx.contains("spring_stiffness"),
        "expected distinct invalid clip_index error, got: {err_bad_idx}"
    );

    let err_no_springs = execute_tool_call(
        "character_rig",
        &json!({ "action": "bake_spring_bones", "clip_index": 0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        err_no_springs.contains("spring_stiffness > 0")
            && !err_no_springs.contains("or invalid clip_index"),
        "expected distinct missing spring bones error, got: {err_no_springs}"
    );

    // Configure spring_stiffness > 0 on Head bone (4) -> bake succeeds cleanly
    execute_tool_call(
        "character_rig",
        &json!({
            "action": "set_bone_properties",
            "bone_id": 4,
            "spring_stiffness": 20.0,
            "spring_damping": 3.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let baked_spring = execute_tool_call(
        "character_rig",
        &json!({ "action": "bake_spring_bones", "clip_index": 0, "fps": 12.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("bake_spring_bones succeeds once spring_stiffness > 0");
    assert_eq!(baked_spring["ok"], json!(true));
    assert_eq!(baked_spring["spring_bones_baked"], json!(1));

    // When no character rig exists at all, bake_spring_bones reports 'no character rig applied' even with clip_name.
    let mut empty_scene = SceneState::new();
    let mut empty_history = HistoryStack::new();
    let err_no_rig = execute_tool_call(
        "character_rig",
        &json!({ "action": "bake_spring_bones", "clip_name": "Walk" }),
        &mut empty_scene,
        &mut empty_history,
        &dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        err_no_rig.contains("no character rig applied"),
        "expected missing rig error before clip lookup, got: {err_no_rig}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue_19_tesselstudio_prefab_load_bake_uvs_raw_validation_and_export_ok() {
    let dir = std::env::temp_dir().join(format!(
        "tessel_issue_19_qa_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. project_prefab_load inside .tesselstudio: parents into ChildGroup, deduplicates names,
    //    registers render_refs, passes preflight, and allows project_save(.tesselstudio).
    execute_tool_call(
        "project_new",
        &json!({
            "workspace_kind": "tesselstudio",
            "type_file": "low-poly",
            "group_name": "zone_a",
            "child_group_name": "props"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_create_studio_group",
        &json!({
            "main_group_name": "zone_b",
            "child_group_name": "props",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_create_studio_group",
        &json!({
            "main_group_name": "zone_vox",
            "child_group_name": "blocks",
            "type_file": "voxel"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Select zone_a/props and create Pillar
    let zone_a_props = tessel_core::GroupPath::new("group-scenes/zone_a/props").unwrap();
    let zone_a_root = scene.render_refs[&zone_a_props].root_node_id.unwrap();
    scene.selected_node = Some(zone_a_root);
    let created = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "name": "Pillar", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let pillar_id = tessel_core::NodeId(created["node_id"].as_u64().unwrap());

    execute_tool_call(
        "project_prefab_save",
        &json!({ "name": "pillar_prefab", "node_id": pillar_id.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Load into selected ChildGroup (zone_a/props)
    let loaded_a = execute_tool_call(
        "project_prefab_load",
        &json!({ "name": "pillar_prefab", "position": [3.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("project_prefab_load in .tesselstudio must succeed");
    assert_eq!(loaded_a["ok"], true);
    assert_eq!(loaded_a["group_path"], "group-scenes/zone_a/props");
    let loaded_a_id = tessel_core::NodeId(loaded_a["root_node_id"].as_u64().unwrap());
    assert_eq!(scene.nodes[&loaded_a_id].parent, Some(zone_a_root));
    assert_ne!(scene.nodes[&loaded_a_id].name, "Pillar");
    assert!(scene.render_refs[&zone_a_props]
        .member_node_ids
        .contains(&loaded_a_id));

    // Load into explicit ChildGroup (zone_b/props)
    let zone_b_props = tessel_core::GroupPath::new("group-scenes/zone_b/props").unwrap();
    let zone_b_root = scene.render_refs[&zone_b_props].root_node_id.unwrap();
    let loaded_b = execute_tool_call(
        "project_prefab_load",
        &json!({
            "name": "pillar_prefab",
            "group_path": "group-scenes/zone_b/props",
            "position": [6.0, 0.0, 0.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("project_prefab_load with explicit group_path must succeed");
    let loaded_b_id = tessel_core::NodeId(loaded_b["root_node_id"].as_u64().unwrap());
    assert_eq!(scene.nodes[&loaded_b_id].parent, Some(zone_b_root));
    assert!(scene.render_refs[&zone_b_props]
        .member_node_ids
        .contains(&loaded_b_id));

    // Incompatible voxel ChildGroup rejects low-poly prefab
    assert!(execute_tool_call(
        "project_prefab_load",
        &json!({ "name": "pillar_prefab", "group_path": "group-scenes/zone_vox/blocks" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .is_err());

    // Preflight has zero DUPLICATE_NODE_NAME (even though zone_a/props & zone_b/props share 'props')
    let pf = tessel_core::preflight_check_scene(&scene, 100_000);
    assert!(
        !pf.issues.iter().any(|i| i.code == "DUPLICATE_NODE_NAME"),
        "preflight must pass without DUPLICATE_NODE_NAME: {:?}",
        pf.issues
    );

    // project_save(.tesselstudio) MUST succeed without StudioHierarchyViolation
    let save_res = execute_tool_call(
        "project_save",
        &json!({ "filename": "studio_prefab_ok.tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .expect("project_save must succeed after project_prefab_load in .tesselstudio");
    assert_eq!(save_res["ok"], true);

    // Undo cleanly removes loaded_b from scene and render_refs
    history.undo(&mut scene).unwrap();
    assert!(!scene.nodes.contains_key(&loaded_b_id));
    assert!(!scene.render_refs[&zone_b_props]
        .member_node_ids
        .contains(&loaded_b_id));

    // 2. mesh_bake_maps & mesh_fill_smart_material persist aligned UVs and clear preflight MISSING_UVS
    let mut uv_scene = SceneState::new();
    let mut uv_history = HistoryStack::new();
    let bake_cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "name": "BakeCube", "size": 1.0 }),
        &mut uv_scene,
        &mut uv_history,
        &dir,
    )
    .unwrap();
    let bake_nid = tessel_core::NodeId(bake_cube["node_id"].as_u64().unwrap());
    assert!(uv_scene.lowpoly_meshes[&bake_nid]
        .faces
        .iter()
        .all(|f| f.uvs.is_empty()));

    let bake_res = execute_tool_call(
        "mesh_bake_maps",
        &json!({
            "node_id": bake_nid.0,
            "maps": ["ao", "normal"],
            "resolution": 64,
            "samples": 8,
            "attach_ao": true,
            "attach_normal": true
        }),
        &mut uv_scene,
        &mut uv_history,
        &dir,
    )
    .unwrap();
    assert_eq!(bake_res["ok"], true);
    assert_eq!(bake_res["auto_unwrapped"], true);
    let uv_audit = execute_tool_call(
        "mesh_analyze_curvature_uv",
        &json!({ "node_id": bake_nid.0, "texture_resolution": 64 }),
        &mut uv_scene,
        &mut uv_history,
        &dir,
    )
    .unwrap();
    assert_eq!(uv_audit["uv_texel_density"]["has_uvs"], true);
    assert_eq!(uv_audit["uv_texel_density"]["missing_uv_face_count"], 0);
    assert_eq!(uv_audit["uv_texel_density"]["out_of_bounds_face_count"], 0);
    assert_eq!(uv_audit["uv_texel_density"]["flipped_face_count"], 0);

    let sm_cube = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "kind": "cube", "name": "SmartCube", "size": 1.0 }),
        &mut uv_scene,
        &mut uv_history,
        &dir,
    )
    .unwrap();
    let sm_nid = tessel_core::NodeId(sm_cube["node_id"].as_u64().unwrap());
    let sm_res = execute_tool_call(
        "mesh_fill_smart_material",
        &json!({
            "node_id": sm_nid.0,
            "resolution": 64,
            "samples": 8
        }),
        &mut uv_scene,
        &mut uv_history,
        &dir,
    )
    .unwrap();
    assert_eq!(sm_res["ok"], true);
    assert_eq!(sm_res["auto_unwrapped"], true);
    let sm_pf = tessel_core::preflight_check_scene(&uv_scene, 100_000);
    assert!(
        !sm_pf.issues.iter().any(|i| i.code == "MISSING_UVS"),
        "preflight must emit 0 MISSING_UVS after bake & smart material: {:?}",
        sm_pf.issues
    );

    // 3. mesh_create_raw rejects degenerate duplicate-vertex faces with INVALID_ARGUMENTS
    let raw_err = execute_tool_call(
        "mesh_create_raw",
        &json!({
            "name": "BadFace",
            "vertices": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            "faces": [{ "vertices": [0, 0, 1] }]
        }),
        &mut uv_scene,
        &mut uv_history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(raw_err.structured_code(), "INVALID_ARGUMENTS");

    // 4. project_export returns "ok": true across glb/obj/stl with matching triangle counts
    for (fname, fmt) in [
        ("out_check.glb", "glb"),
        ("out_check.obj", "obj"),
        ("out_check.stl", "stl"),
    ] {
        let exp = execute_tool_call(
            "project_export",
            &json!({ "filename": fname, "format": fmt }),
            &mut uv_scene,
            &mut uv_history,
            &dir,
        )
        .unwrap();
        assert_eq!(
            exp["ok"], true,
            "project_export({fmt}) must include ok=true: {exp}"
        );
        assert_eq!(exp["triangles"], 24);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts1_studio_invariant_gate_mcp_locks_clear_conversion_and_unified_history() {
    let dir = std::env::temp_dir().join(format!(
        "tessel_ts1_gate_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. Create a .tesselstudio project with MainGroup/ChildGroup
    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "type_file": "low-poly",
            "group_name": "district",
            "child_group_name": "towers"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 2. Direct tool creation + duplicate sibling deduplication + unified TesselChangeHistory
    let c1 = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "Tower", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let id1 = NodeId(c1["node_id"].as_u64().unwrap());
    let c2 = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "Tower", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let id2 = NodeId(c2["node_id"].as_u64().unwrap());
    assert_eq!(scene.nodes[&id1].name, "Tower");
    assert_eq!(scene.nodes[&id2].name, "Tower_2");

    // 3. Node lock blocks direct tool, tessel_change(apply) dry_run/live, tessel_change(batch), and scene_clear
    let lock_res = execute_tool_call(
        "scene_node",
        &json!({ "action": "set_node_locked", "node_id": id1.0, "locked": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(lock_res["locked"], true);

    let err_direct = execute_tool_call(
        "scene_node",
        &json!({ "action": "set_node_transform", "node_id": id1.0, "position": [4.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err_direct.structured_code(), "LOCKED_NODE_OR_GROUP");

    let err_dry = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "apply",
            "dry_run": true,
            "targets": [{
                "name": "scene_node",
                "arguments": { "action": "rename_node", "node_id": id1.0, "name": "Blocked" }
            }]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err_dry.structured_code(), "LOCKED_NODE_OR_GROUP");

    let err_batch = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "calls": [
                { "name": "scene_node", "arguments": { "action": "set_node_transform", "node_id": id2.0, "position": [9.0, 0.0, 0.0] } },
                { "name": "scene_node", "arguments": { "action": "delete_node", "node_id": id1.0 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err_batch.structured_code(), "LOCKED_NODE_OR_GROUP");
    // Atomic rollback: id2 was NOT moved!
    assert_eq!(scene.nodes[&id2].transform.translation.x, 0.0);

    // Unlock node, then lock MainGroup and verify ChildGroup/Leaf are blocked transitively
    execute_tool_call(
        "scene_node",
        &json!({ "action": "set_node_locked", "node_id": id1.0, "locked": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_locked",
            "group_path": "group-scenes/district",
            "locked": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let err_group_lock = execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "Blocked", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err_group_lock.structured_code(), "LOCKED_NODE_OR_GROUP");
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_locked",
            "group_path": "group-scenes/district",
            "locked": false
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 4. Unified TesselChangeHistory captured all turns across direct + batch + apply
    execute_tool_call(
        "tessel_change",
        &json!({
            "action": "apply",
            "targets": [{
                "group_path": "group-scenes/district/towers",
                "name": "scene_node",
                "arguments": { "action": "set_node_transform", "node_id": id1.0, "position": [2.0, 0.0, 0.0] }
            }]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let hist = execute_tool_call(
        "tessel_change",
        &json!({ "action": "history", "history_action": "inspect" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(hist["active_turns"].as_u64().unwrap() >= 6);
    assert!(hist["groups"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["group_path"] == "group-scenes/district/towers"));

    // 5. scene_clear succeeds cleanly in .tesselstudio and project(undo) restores everything
    let pre_nodes = scene.nodes.len();
    let cleared = execute_tool_call(
        "scene_node",
        &json!({ "action": "clear" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(cleared["ok"], true);
    assert!(scene.nodes.is_empty());
    assert!(scene.render_refs.is_empty());

    execute_tool_call(
        "project",
        &json!({ "action": "undo" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(scene.nodes.len(), pre_nodes);
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());
    assert!(tessel_core::validate_studio_unique_sibling_names(&scene).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts2_studio_doctor_mcp_dirty_group_save_and_canonical_manifest() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join(format!(
        "tessel_ts2_mcp_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);

    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "type_file": "low-poly",
            "group_name": "alpha",
            "child_group_name": "props"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "Crate", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let crate_id = scene.selected_node.unwrap();

    // Create a second MainGroup/ChildGroup to verify dirty-group skipping on MCP project(save).
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "create_studio_group",
            "main_group_name": "beta",
            "child_group_name": "props",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "Barrel", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let save1 = execute_tool_call(
        "project",
        &json!({ "action": "save", "filename": "city.tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(save1["ok"], true);
    assert_eq!(save1["bundle_kind"], "studio");
    assert_eq!(save1["written_groups"], 4);
    assert_eq!(save1["manifest_written"], true);
    assert!(dir.join("city.tesselstudio/studio/manifest.json").is_file());

    // Mutate only alpha's crate -> incremental save skips clean groups!
    execute_tool_call(
        "scene_node",
        &json!({ "action": "set_node_transform", "node_id": crate_id.0, "position": [4.0, 0.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let save2 = execute_tool_call(
        "project",
        &json!({ "action": "save", "filename": "city.tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(save2["written_groups"], 1);
    assert_eq!(save2["skipped_groups"], 3);

    // View Renderer read-only mode allows studio_doctor(repair=false) and blocks repair=true!
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let ro_diag = execute_tool_call(
        "project",
        &json!({ "action": "studio_doctor", "repair": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(ro_diag["healthy"], true);
    let ro_err = execute_tool_call(
        "project",
        &json!({ "action": "studio_doctor", "repair": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(ro_err.structured_code(), "VIEW_RENDERER_READ_ONLY");
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Inject an orphaned root node & missing reference plane -> diagnose then auto-repair via MCP!
    let orphan_id = scene.allocate_node_id();
    scene.nodes.insert(
        orphan_id,
        tessel_core::SceneNode {
            id: orphan_id,
            name: "StrayCube".into(),
            kind: tessel_core::NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: tessel_core::Transform::default(),
        },
    );
    scene.lowpoly_meshes.insert(
        orphan_id,
        std::sync::Arc::new(tessel_core::mesh::ops::create_primitive(
            tessel_core::PrimitiveKind::Cube,
            1.0,
            tessel_core::PaletteIndex::DEFAULT_ACTIVE,
        )),
    );
    scene
        .reference_planes
        .push(tessel_core::ReferenceImagePlane {
            name: "MissingRef".into(),
            path: "refs/does_not_exist.png".into(),
            position: [0.0, 0.0, 0.0],
            size: [1.0, 1.0],
            opacity: 0.5,
        });

    let diag = execute_tool_call(
        "project",
        &json!({ "action": "studio_doctor", "repair": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(diag["healthy"], false);
    assert!(diag["error_count"].as_u64().unwrap() >= 1);
    assert!(diag["warning_count"].as_u64().unwrap() >= 1);

    let repaired = execute_tool_call(
        "project",
        &json!({ "action": "studio_doctor", "repair": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(repaired["healthy"], true);
    assert!(repaired["repaired_count"].as_u64().unwrap() >= 1);
    assert!(scene.nodes.contains_key(&orphan_id));
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // On-disk bundle doctor via `filename` also works cleanly!
    std::fs::remove_file(dir.join("city.tesselstudio/studio/manifest.json")).unwrap();
    let disk_diag = execute_tool_call(
        "project",
        &json!({ "action": "studio_doctor", "filename": "city.tesselstudio", "repair": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(disk_diag["warning_count"].as_u64().unwrap() >= 1);
    let disk_fix = execute_tool_call(
        "project",
        &json!({ "action": "studio_doctor", "filename": "city.tesselstudio", "repair": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(disk_fix["healthy"], true);
    assert!(dir.join("city.tesselstudio/studio/manifest.json").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts3_linked_modules_mcp_link_reload_localize_and_lock_guards() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join(format!(
        "tessel_ts3_mcp_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);

    // 1. Author external standalone `.tessel` asset `lamp.tessel`.
    execute_tool_call(
        "project",
        &json!({ "action": "new", "workspace_kind": "tessel", "type_file": "low-poly" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "mesh_create",
        &json!({ "action": "primitive", "name": "LampBase", "kind": "cube", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "project",
        &json!({ "action": "save", "filename": "lamp.tessel" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 2. Open fresh `.tesselstudio` and link `lamp.tessel` with overrides.
    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "type_file": "low-poly",
            "group_name": "street",
            "child_group_name": "road"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let linked = execute_tool_call(
        "project",
        &json!({
            "action": "link_module",
            "filename": "lamp.tessel",
            "placement": "child_of",
            "parent_group_path": "group-scenes/street",
            "child_group_name": "lamp_01",
            "position": [3.0, 0.0, 1.0],
            "color_tint": [1.2, 0.8, 0.5],
            "variant": "warm"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(linked["ok"], true);
    assert_eq!(linked["linked"], true);
    assert_eq!(linked["group_path"], "group-scenes/street/lamp_01");
    assert_eq!(linked["variant"], "warm");

    // `scene_inspect` reports linked_module metadata.
    let inspected = execute_tool_call(
        "scene_node",
        &json!({ "action": "inspect", "group_path": "group-scenes/street/lamp_01" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        inspected["scene"]["groups"][0]["linked_module"]["source_path"],
        "lamp.tessel"
    );

    // 3. Locking the linked group blocks reload with LOCKED_NODE_OR_GROUP.
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_locked",
            "group_path": "group-scenes/street/lamp_01",
            "locked": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let locked_err = execute_tool_call(
        "project",
        &json!({ "action": "reload_linked_modules", "force": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(locked_err.structured_code(), "LOCKED_NODE_OR_GROUP");
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_locked",
            "group_path": "group-scenes/street/lamp_01",
            "locked": false
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 4. Reload with force=true succeeds and preserves overrides.
    let reloaded = execute_tool_call(
        "project",
        &json!({ "action": "reload_linked_modules", "force": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(reloaded["ok"], true);
    assert_eq!(reloaded["reloaded_count"], 1);

    // 5. Localize detaches link cleanly and preserves nodes.
    let localized = execute_tool_call(
        "project",
        &json!({ "action": "localize_module", "group_path": "group-scenes/street/lamp_01" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(localized["ok"], true);
    assert_eq!(localized["localized"], true);
    assert_eq!(localized["previous_source_path"], "lamp.tessel");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts4_palette_namespacing_and_studio_scenarios_mcp_including_view_renderer() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join(format!(
        "tessel_ts4_mcp_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);

    execute_tool_call(
        "project",
        &json!({
            "action": "new",
            "workspace_kind": "tesselstudio",
            "type_file": "low-poly",
            "group_name": "north",
            "child_group_name": "props"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "create_studio_group",
            "main_group_name": "south",
            "child_group_name": "props",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. Set colliding palette slot #1 independently in MainGroup `north` (red) vs `south` (blue)!
    let p_north = execute_tool_call(
        "palette",
        &json!({
            "action": "set_color",
            "group_path": "group-scenes/north",
            "palette_index": 1,
            "name": "NorthRed",
            "rgb": [240, 20, 20]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(p_north["group_path"], "group-scenes/north");
    let p_south = execute_tool_call(
        "palette",
        &json!({
            "action": "set_color",
            "group_path": "group-scenes/south",
            "palette_index": 1,
            "name": "SouthBlue",
            "rgb": [20, 40, 245]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(p_south["group_path"], "group-scenes/south");
    assert_eq!(
        scene.group_palettes[&tessel_core::GroupPath::studio_group("north").unwrap()]
            .get(tessel_core::PaletteIndex::new(1).unwrap())
            .unwrap()
            .color,
        tessel_core::Rgba8::rgb(240, 20, 20)
    );
    assert_eq!(
        scene.group_palettes[&tessel_core::GroupPath::studio_group("south").unwrap()]
            .get(tessel_core::PaletteIndex::new(1).unwrap())
            .unwrap()
            .color,
        tessel_core::Rgba8::rgb(20, 40, 245)
    );

    // 2. Save & apply non-destructive Studio Scenarios (`Night` and `Day`) via `scene_lighting(action="scenario")`!
    let saved_night = execute_tool_call(
        "scene_lighting",
        &json!({
            "action": "scenario",
            "scenario_action": "save",
            "name": "Night",
            "preset": "night",
            "apply": true,
            "group_visibility": { "group-scenes/south": false },
            "group_material_overrides": {
                "group-scenes/north": { "color_tint": [0.5, 0.7, 1.2], "roughness_offset": -0.2 }
            }
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(saved_night["ok"], true);
    assert_eq!(saved_night["active_scenario"], "Night");

    let listed = execute_tool_call(
        "scene_lighting",
        &json!({ "action": "scenario", "scenario_action": "list" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["active_scenario"], "Night");

    // 3. View Renderer read-only mode allows `list` / `reset` / `apply` and blocks `save` / `delete`!
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let reset_ro = execute_tool_call(
        "scene_lighting",
        &json!({ "action": "scenario", "scenario_action": "reset" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(reset_ro["active_scenario"], Value::Null);
    let apply_ro = execute_tool_call(
        "scene_lighting",
        &json!({ "action": "scenario", "scenario_action": "apply", "name": "Night" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(apply_ro["active_scenario"], "Night");
    let blocked_save = execute_tool_call(
        "scene_lighting",
        &json!({ "action": "scenario", "scenario_action": "save", "name": "Day", "preset": "day" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(blocked_save.structured_code(), "VIEW_RENDERER_READ_ONLY");

    // Exit View Renderer and delete scenario cleanly.
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let del = execute_tool_call(
        "scene_lighting",
        &json!({ "action": "scenario", "scenario_action": "delete", "name": "Night" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(del["deleted"], "Night");
    assert_eq!(del["active_scenario"], Value::Null);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts5_scoped_multi_rig_and_master_sequencer_mcp_roundtrip() {
    let dir = std::env::temp_dir().join(format!("tessel_ts5_mcp_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    execute_tool_call(
        "project",
        &json!({ "action": "new", "workspace_kind": "tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    for (main_n, child_n, mesh_n, x) in [
        ("hero_a", "body", "HeroAMesh", -2.0),
        ("hero_b", "body", "HeroBMesh", 2.0),
    ] {
        execute_tool_call(
            "scene_node",
            &json!({
                "action": "create_studio_group",
                "main_group_name": main_n,
                "child_group_name": child_n,
                "type_file": "low-poly"
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "name": mesh_n,
                "kind": "cube",
                "size": 1.0,
                "group_path": format!("group-scenes/{main_n}/{child_n}")
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let rig = execute_tool_call(
            "character_rig",
            &json!({
                "action": "scope_rig",
                "rig_action": "create_biped",
                "rig_id": format!("{main_n}_rig"),
                "group_path": format!("group-scenes/{main_n}"),
                "offset": [x, 0.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        assert_eq!(rig["ok"], true);
    }

    // List scoped rigs and wire Master Sequencer tracks for both heroes.
    let listed = execute_tool_call(
        "character_rig",
        &json!({ "action": "scope_rig", "rig_action": "list" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(listed["count"], 2);

    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "sequencer",
            "sequencer_action": "set_track",
            "id": "track_a",
            "target_kind": "scoped_rig",
            "rig_id": "hero_a_rig",
            "clip_index": 1
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_anim",
        &json!({
            "action": "sequencer",
            "sequencer_action": "set_track",
            "id": "track_b",
            "target_kind": "scoped_rig",
            "rig_id": "hero_b_rig",
            "clip_index": 0,
            "start_offset_secs": 0.2,
            "time_scale": 1.5
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    let eval = execute_tool_call(
        "scene_anim",
        &json!({
            "action": "sequencer",
            "sequencer_action": "evaluate",
            "time_secs": 0.6,
            "duration_secs": 3.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(eval["track_count"], 2);
    assert!((scene.scoped_rigs["hero_a_rig"].rig.playback_time - 0.6).abs() < 1e-4);
    assert!((scene.scoped_rigs["hero_b_rig"].rig.playback_time - 0.6).abs() < 1e-4);

    // View Renderer allows read-only list/inspect and blocks mutations.
    execute_tool_call(
        "viewport",
        &json!({ "action": "set_view_renderer", "active": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(
        execute_tool_call(
            "scene_anim",
            &json!({ "action": "sequencer", "sequencer_action": "inspect" }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap()["track_count"],
        2
    );
    let err = execute_tool_call(
        "character_rig",
        &json!({ "action": "scope_rig", "rig_action": "remove", "rig_id": "hero_a_rig" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(err.structured_code(), "VIEW_RENDERER_READ_ONLY");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts6_group_load_state_streaming_mcp_and_causal_graph_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_ts6_streaming_mcp");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project",
        &json!({ "action": "new", "workspace_kind": "tesselstudio", "name": "stream_city" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_node",
        &json!({
            "action": "create_studio_group",
            "main_group_name": "district_a",
            "child_group_name": "towers",
            "type_file": "low-poly"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let created = execute_tool_call(
        "mesh_create",
        &json!({
            "action": "primitive",
            "name": "Skyscraper",
            "kind": "cube",
            "size": 2.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let tower_id = created["node_id"].as_u64().unwrap();

    // Save studio bundle before eviction so streaming reload can hydrate back from disk.
    execute_tool_call(
        "project",
        &json!({ "action": "save", "filename": "stream_city.tesselstudio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // Transition district_a -> proxy_bbox with RAM eviction.
    let proxy_res = execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_load_state",
            "group_path": "group-scenes/district_a",
            "load_state": "proxy_bbox",
            "evict_payloads": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(proxy_res["load_state"], "proxy_bbox");
    assert_eq!(proxy_res["effective_load_state"], "proxy_bbox");
    assert_eq!(proxy_res["evicted_payloads"], 1);
    assert!(!scene.lowpoly_meshes.contains_key(&NodeId(tower_id)));

    // scene_inspect exposes load_state + effective_load_state on both MainGroup and ChildGroup.
    let inspect = execute_tool_call(
        "scene_node",
        &json!({ "action": "inspect", "include_groups": true, "include_palette": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let groups = inspect["scene"]["groups"].as_array().unwrap();
    let child_meta = groups
        .iter()
        .find(|g| g["group_path"] == "group-scenes/district_a/towers")
        .unwrap();
    assert_eq!(child_meta["effective_load_state"], "proxy_bbox");
    assert_eq!(child_meta["has_evicted_payloads"], true);

    // Causal trace & impact stay 100% intact for evicted proxy/unloaded groups!
    let trace = execute_tool_call(
        "scene_spatial",
        &json!({
            "action": "causal_trace",
            "entity": "main_group:group-scenes/district_a",
            "direction": "out",
            "max_hops": 3
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(trace["mode"], "trace");
    let traced_nodes = trace["nodes"].as_array().unwrap();
    assert!(
        traced_nodes
            .iter()
            .any(|n| n["entity"] == format!("node:{tower_id}")),
        "causal_trace must keep node:{tower_id} reachable when group is proxy_bbox/evicted"
    );
    let impact = execute_tool_call(
        "scene_spatial",
        &json!({
            "action": "causal_impact",
            "entity": "main_group:group-scenes/district_a"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let dirty_nodes = impact["dirty_nodes"].as_array().unwrap();
    assert!(
        dirty_nodes.iter().any(|v| v.as_u64() == Some(tower_id)),
        "causal_impact must still report evicted member node {tower_id}"
    );

    // Stream back to loaded from disk bundle!
    let reload_res = execute_tool_call(
        "scene_node",
        &json!({
            "action": "set_group_load_state",
            "group_path": "group-scenes/district_a",
            "load_state": "loaded",
            "bundle_path": "stream_city.tesselstudio"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(reload_res["load_state"], "loaded");
    assert_eq!(reload_res["streamed_payloads"], 1);
    assert!(scene.lowpoly_meshes.contains_key(&NodeId(tower_id)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ts7_view_renderer_solo_group_section_plane_and_render_queue_mcp_roundtrip() {
    let dir = std::env::temp_dir().join("tessel_ts7_review_suite");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    execute_tool_call(
        "project",
        &json!({ "action": "new", "workspace_kind": "tesselstudio", "name": "review_studio" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    for (mname, cname, x_off) in [("tower_a", "core", -2.0), ("tower_b", "annex", 2.0)] {
        execute_tool_call(
            "scene_node",
            &json!({
                "action": "create_studio_group",
                "main_group_name": mname,
                "child_group_name": cname,
                "type_file": "low-poly"
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let created = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "name": format!("{mname}_cube"),
                "kind": "cube",
                "size": 1.5
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
        let nid = created["node_id"].as_u64().unwrap();
        execute_tool_call(
            "scene_node",
            &json!({
                "action": "set_node_transform",
                "node_id": nid,
                "position": [x_off, 0.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
    }

    // Save 2 camera bookmarks and 2 Studio Scenarios.
    execute_tool_call(
        "scene_lighting",
        &json!({
            "action": "set_lookdev",
            "bookmark_name": "HeroFront",
            "target": [0.0, 0.8, 0.0],
            "yaw": 0.0,
            "pitch": 0.2,
            "distance": 6.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    execute_tool_call(
        "scene_lighting",
        &json!({
            "action": "set_lookdev",
            "bookmark_name": "TopPlan",
            "target": [0.0, 0.8, 0.0],
            "yaw": 0.5,
            "pitch": 1.1,
            "distance": 8.0
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    for (sc_name, preset) in [("Day", "day"), ("Night", "night")] {
        execute_tool_call(
            "scene_lighting",
            &json!({
                "action": "scenario",
                "scenario_action": "save",
                "name": sc_name,
                "preset": preset
            }),
            &mut scene,
            &mut history,
            &dir,
        )
        .unwrap();
    }

    // Engage strict read-only View Renderer mode.
    execute_tool_call(
        "viewport",
        &json!({
            "action": "set_view_renderer",
            "active": true,
            "helper": "spawn_character_helper"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 1. solo_group works inside ViewRendererReadOnly and leaves node.visible untouched.
    let solo_res = execute_tool_call(
        "viewport",
        &json!({ "action": "solo_group", "group_path": "group-scenes/tower_a" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(solo_res["solo_group"], "group-scenes/tower_a");
    assert!(scene.nodes.values().all(|n| n.visible));

    // 2. set_section_plane works inside ViewRendererReadOnly and reports normalized plane equation.
    let plane_res = execute_tool_call(
        "viewport",
        &json!({
            "action": "set_section_plane",
            "enabled": true,
            "axis": "-y",
            "offset": 1.25
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(plane_res["section_plane"]["enabled"], true);
    assert_eq!(plane_res["plane_equation"], json!([0.0, -1.0, 0.0, 1.25]));

    // scene_inspect exposes solo_group and section_plane cleanly.
    let inspect = execute_tool_call(
        "scene_node",
        &json!({ "action": "inspect", "include_palette": false }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(inspect["scene"]["solo_group"], "group-scenes/tower_a");
    assert_eq!(inspect["scene"]["section_plane"]["enabled"], true);

    // Clear solo before running queue so queue bookmarks render full scene cleanly.
    execute_tool_call(
        "viewport",
        &json!({ "action": "solo_group", "group_path": null }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();

    // 3. render_queue dry_run matrix works inside ViewRendererReadOnly (2 bookmarks x 2 scenarios + 2 MainGroups x 2 scenarios x 2 angles = 12 jobs)!
    let queue_dry = execute_tool_call(
        "viewport",
        &json!({
            "action": "render_queue",
            "prefix": "review/pass1",
            "bookmark_names": ["HeroFront", "TopPlan"],
            "scenarios": ["*"],
            "turntable_groups": ["*"],
            "turntable_angles": 2,
            "width": 64,
            "height": 64,
            "dry_run": true
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(queue_dry["ok"], true);
    assert_eq!(queue_dry["dry_run"], true);
    assert_eq!(queue_dry["total_jobs"], 12);
    let jobs = queue_dry["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 12);
    assert!(jobs
        .iter()
        .any(|j| j["kind"] == "bookmark" && j["scenario"] == "Day"));
    assert!(jobs
        .iter()
        .any(|j| j["kind"] == "group_turntable" && j["solo_group"] == "group-scenes/tower_b"));

    // Confirm live scene solo_group and active_scenario were not mutated by queue planning.
    assert!(scene.solo_group.is_none());
    assert!(scene.studio_scenarios.active_scenario.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn er1_issue11_cyclic_parent_required_kind_spatial_bounds_exclude_and_curve_tube_min() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_er1_issue11_test");
    let _ = std::fs::create_dir_all(&dir);

    // 1. mesh_create_primitive missing 'kind' is rejected both directly and inside batch (no silent cube fallback).
    let missing_kind_direct = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "NoKind", "size": 1.0 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(missing_kind_direct.structured_code(), "INVALID_ARGUMENTS");
    assert!(missing_kind_direct.to_string().contains("kind"));

    let missing_kind_batch = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "calls": [
                { "name": "mesh_create_primitive", "arguments": { "name": "BatchNoKind", "size": 1.0 } }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(missing_kind_batch.structured_code(), "INVALID_ARGUMENTS");
    assert!(scene.nodes.is_empty());

    // 2. Cyclic parenting produces a clear HIERARCHY_CYCLE error (never "out of bounds").
    let grp = execute_tool_call(
        "scene_create_group",
        &json!({ "name": "Car_Group" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let grp_id = grp["node_id"].as_u64().unwrap();

    let wheel_a = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Car_Wheel_FL", "kind": "cylinder", "size": 0.6 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let wheel_b = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Car_Wheel_FR", "kind": "cylinder", "size": 0.6 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();
    let spare = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "Car_Spare_Exclude", "kind": "cube", "size": 0.4 }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();

    // Explicit self-parenting fails with HIERARCHY_CYCLE.
    let self_cycle = execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": grp_id, "parent_node_id": grp_id }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(self_cycle.structured_code(), "HIERARCHY_CYCLE");
    assert!(self_cycle.to_string().contains("cycle"));
    assert!(!self_cycle.to_string().contains("out of bounds"));

    // 3. scene_set_parent glob auto-skips parent ('Car_Group'), honors exclude_pattern, and reports matched nodes.
    let parented = execute_tool_call(
        "scene_set_parent",
        &json!({
            "node_name": "Car_*",
            "exclude_pattern": "*_Exclude",
            "parent_node_name": "Car_Group"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(parented["ok"], true);
    assert_eq!(parented["matched_count"], 2);
    assert_eq!(parented["matched_node_ids"], json!([wheel_a, wheel_b]));
    assert_eq!(
        parented["matched_names"],
        json!(["Car_Wheel_FL", "Car_Wheel_FR"])
    );
    assert_eq!(parented["skipped_parent_node_ids"], json!([grp_id]));
    assert_eq!(parented["excluded_node_ids"], json!([spare]));
    assert_eq!(
        scene.nodes.get(&tessel_core::NodeId(spare)).unwrap().parent,
        None
    );

    // Descendant cycle (parenting Car_Group under Car_Wheel_FL) fails with HIERARCHY_CYCLE.
    let desc_cycle = execute_tool_call(
        "scene_set_parent",
        &json!({ "node_id": grp_id, "parent_node_id": wheel_a }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(desc_cycle.structured_code(), "HIERARCHY_CYCLE");
    assert!(desc_cycle.to_string().contains("descendant"));
    assert!(!desc_cycle.to_string().contains("out of bounds"));

    // 4. mesh_join honors exclude_pattern and returns matched source IDs, names, and count.
    let joined = execute_tool_call(
        "mesh_join",
        &json!({
            "target_node_id": wheel_a,
            "source_node_name": "Car_*",
            "exclude_pattern": "*_Exclude"
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(joined["ok"], true);
    assert_eq!(joined["matched_count"], 1);
    assert_eq!(joined["matched_node_ids"], json!([wheel_b]));
    assert_eq!(joined["matched_names"], json!(["Car_Wheel_FR"]));
    assert_eq!(joined["excluded_node_ids"], json!([spare]));
    assert!(scene.nodes.contains_key(&tessel_core::NodeId(spare)));

    // 5. Spatial filter misses on set_face_material and displace_noise include actual local & world ranges.
    let shifted_id = execute_tool_call(
        "mesh_create_primitive",
        &json!({ "name": "ShiftedBox", "kind": "cube", "size": 1.0, "position": [0.0, 5.0, 0.0] }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()["node_id"]
        .as_u64()
        .unwrap();

    let mat_miss = execute_tool_call(
        "mesh_set_face_material",
        &json!({
            "node_id": shifted_id,
            "palette_index": 3,
            "y_range": [5.0, 6.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(mat_miss.structured_code(), "INVALID_ARGUMENTS");
    let mat_json = mat_miss.to_structured_json();
    assert_eq!(mat_json["actual_local_y_range"], json!([0.0, 1.0]));
    assert_eq!(mat_json["actual_world_y_range"], json!([5.0, 6.0]));
    assert!(mat_miss.to_string().contains("actual_local_y_range"));
    assert!(mat_miss.to_string().contains("actual_world_y_range"));

    let disp_miss = execute_tool_call(
        "mesh_displace_noise",
        &json!({
            "node_id": shifted_id,
            "strength": 0.1,
            "y_range": [5.0, 6.0]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(disp_miss.structured_code(), "INVALID_ARGUMENTS");
    let disp_json = disp_miss.to_structured_json();
    assert_eq!(disp_json["actual_local_y_range"], json!([0.0, 1.0]));
    assert_eq!(disp_json["actual_world_y_range"], json!([5.0, 6.0]));

    // 6. mesh_create_curve_tube accepts 0.0005 m across radius, radii, and radius_start/radius_end.
    let fine_uniform = execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "name": "FineWire",
            "points": [[0.0, 0.0, 0.0], [0.0, 0.05, 0.0]],
            "radius": 0.0005
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(fine_uniform["ok"], true);

    let fine_taper = execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "name": "FineNeedle",
            "points": [[0.0, 0.0, 0.0], [0.0, 0.02, 0.0], [0.0, 0.05, 0.0]],
            "radii": [0.002, 0.001, 0.0005]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(fine_taper["ok"], true);

    let fine_start_end = execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "name": "FineFilament",
            "points": [[0.0, 0.0, 0.0], [0.0, 0.05, 0.0]],
            "radius_start": 0.0005,
            "radius_end": 0.0015
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(fine_start_end["ok"], true);

    let too_small = execute_tool_call(
        "mesh_create_curve_tube",
        &json!({
            "points": [[0.0, 0.0, 0.0], [0.0, 0.05, 0.0]],
            "radius": 0.0001
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap_err();
    assert_eq!(too_small.structured_code(), "INVALID_ARGUMENTS");

    let desc =
        crate::tools::schema_registry::describe_action("mesh_create", "curve_tube", None).unwrap();
    let props = &desc["parameters"]["properties"];
    assert_eq!(props["radius"]["minimum"], json!(0.0005));
    assert_eq!(props["radii"]["items"]["minimum"], json!(0.0005));
    assert_eq!(props["radius_start"]["minimum"], json!(0.0005));
    assert_eq!(props["radius_end"]["minimum"], json!(0.0005));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn er2_issue11_coplanar_zfighting_schema_clarity_compact_describe_and_grouped_batch() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let dir = std::env::temp_dir().join("tessel_er2_issue11_test");
    let _ = std::fs::create_dir_all(&dir);

    // 1. Grouped calls `{ "tool", "action", "arguments" }` in `tessel_change(action="batch")` with `$N.field` chaining.
    //    Also test ZERO false-positive `z_fighting` on:
    //    - Sphere sitting flush on a cube at y=0
    //    - Two cubes stacked flush face-to-face (opposite normals +Y vs -Y)
    //    - Two crossed non-coplanar intersecting beams (overlapping AABBs, orthogonal faces)
    let non_coplanar_batch = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "include_overlapping_bounds": true,
            "calls": [
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "FloorBlock", "kind": "cube", "size": [4.0, 1.0, 4.0], "position": [0.0, 0.0, 0.0] }
                },
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "StackedBlock", "kind": "cube", "size": [1.0, 1.0, 1.0], "position": [0.0, 1.0, 0.0] }
                },
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "SphereOnFloor", "kind": "sphere", "size": 1.0, "position": [1.2, 1.0, 0.0] }
                },
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "BeamX", "kind": "cube", "size": [3.0, 0.3, 0.3], "position": [0.0, 3.0, 0.0] }
                },
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "BeamZ", "kind": "cube", "size": [0.3, 0.5, 3.0], "position": [0.0, 2.9, 0.0] }
                },
                {
                    "tool": "scene_node",
                    "action": "rename_node",
                    "arguments": { "node_id": "$0.node_id", "name": "FloorBase" }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(non_coplanar_batch["ok"], true);
    assert_eq!(non_coplanar_batch["count"], 6);

    // Zero false-positive z_fighting warnings on non-coplanar overlaps / flush stacked opposite faces!
    let warn_codes: Vec<&str> = non_coplanar_batch["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    assert!(
        !warn_codes.contains(&"z_fighting"),
        "non-coplanar overlaps must NOT emit z_fighting warnings, got {warn_codes:?}"
    );
    // Intersecting beams appear in optional `overlapping_bounds` info list instead.
    let overlaps = non_coplanar_batch["overlapping_bounds"].as_array().unwrap();
    assert!(
        overlaps.iter().any(|o| {
            o["code"] == "overlapping_bounds"
                && o["severity"] == "info"
                && o["names"]
                    .as_array()
                    .is_some_and(|ns| ns.contains(&json!("BeamX")) && ns.contains(&json!("BeamZ")))
        }),
        "expected BeamX/BeamZ in overlapping_bounds info, got {overlaps:?}"
    );

    // By default (without include_overlapping_bounds), overlapping_bounds is omitted to reduce noise.
    let default_batch = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "batch",
            "calls": [
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "CoplanarPlate", "kind": "plane", "size": 1.0, "position": [0.0, 1.0, 0.0] }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert!(default_batch.get("overlapping_bounds").is_none());
    // CoplanarPlate (+Y normal at y=1.0) vs FloorBase top face (+Y normal at y=1.0) MUST trigger true z_fighting!
    let coplanar_warns = default_batch["warnings"].as_array().unwrap();
    assert!(
        coplanar_warns.iter().any(|w| {
            w["code"] == "z_fighting"
                && w["coplanar_face_pairs"].as_u64().unwrap_or(0) >= 1
                && w["names"].as_array().is_some_and(|ns| {
                    ns.contains(&json!("FloorBase")) && ns.contains(&json!("CoplanarPlate"))
                })
        }),
        "expected true coplanar z_fighting warning between FloorBase and CoplanarPlate, got {coplanar_warns:?}"
    );

    // 2. `describe(compact: true)` across single action, batch actions, and group summary.
    let full_desc = execute_tool_call(
        "mesh_create",
        &json!({ "action": "describe", "target_action": "primitive" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    let compact_desc = execute_tool_call(
        "mesh_create",
        &json!({ "action": "describe", "target_action": "primitive", "compact": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(compact_desc["ok"], true);
    assert_eq!(compact_desc["compact"], true);
    assert!(compact_desc["signature"]
        .as_str()
        .unwrap()
        .contains("mesh_create(action=\"primitive\")"));
    assert!(compact_desc["params"].is_object());
    assert!(compact_desc.get("parameters").is_none());
    assert!(
        compact_desc.to_string().len() < full_desc.to_string().len(),
        "compact describe should be smaller than full describe"
    );

    let compact_batch_desc = execute_tool_call(
        "mesh_create",
        &json!({ "action": "describe", "actions": ["primitive", "curve_tube"], "compact": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(compact_batch_desc["compact"], true);
    assert_eq!(compact_batch_desc["schemas"]["primitive"]["compact"], true);

    let compact_group_desc = execute_tool_call(
        "mesh_create",
        &json!({ "action": "describe", "compact": true }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(compact_group_desc["compact"], true);
    assert!(compact_group_desc["actions"][0]["signature"].is_string());

    // 3. Schema clarity checks: canonical axes (torus/capsule/cone), Euler XYZ vs YXZ, local vs world space, mesh_bend sign.
    let prim_desc_str = full_desc.to_string();
    assert!(prim_desc_str.contains("torus"));
    assert!(prim_desc_str.contains("capsule"));
    assert!(prim_desc_str.contains("cone"));
    assert!(prim_desc_str.contains("XYZ") && prim_desc_str.contains("YXZ"));

    let bend_desc = execute_tool_call(
        "mesh_edit",
        &json!({ "action": "describe", "target_action": "bend" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()
    .to_string();
    assert!(bend_desc.contains("+curve_axis") && bend_desc.contains("-curve_axis"));

    let xform_desc = execute_tool_call(
        "scene_node",
        &json!({ "action": "describe", "target_action": "set_node_transform" }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap()
    .to_string();
    assert!(xform_desc.contains("XYZ") && xform_desc.contains("YXZ"));
    assert!(xform_desc.contains("local") && xform_desc.contains("world"));

    // 4. `tessel_change(action="apply")` also supports `{ "tool", "action", "arguments" }` targets.
    let tc_apply = execute_tool_call(
        "tessel_change",
        &json!({
            "action": "apply",
            "targets": [
                {
                    "tool": "mesh_create",
                    "action": "primitive",
                    "arguments": { "name": "ApplyGroupedBox", "kind": "cube", "size": 0.5, "position": [10.0, 0.0, 0.0] }
                }
            ]
        }),
        &mut scene,
        &mut history,
        &dir,
    )
    .unwrap();
    assert_eq!(tc_apply["ok"], true);
    assert_eq!(tc_apply["succeeded"], 1);

    let _ = std::fs::remove_dir_all(&dir);
}
