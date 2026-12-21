use super::*;
use crate::scene::MAX_NODE_NAME_LEN;
use crate::GroupTypeFile;

#[test]
fn rename_and_duplicate_enforce_node_name_bounds() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Cube".into(),
                kind: crate::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();

    let too_long = "x".repeat(MAX_NODE_NAME_LEN + 1);
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: too_long.clone(),
                kind: crate::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "   ".into(),
                transform: Transform::default(),
                parent: None,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::RenameNode {
                node_id: nid,
                name: too_long.clone(),
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::DuplicateNode {
                node_id: nid,
                name: Some(too_long),
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    let max_name = "m".repeat(MAX_NODE_NAME_LEN);
    history
        .execute(
            &mut scene,
            Command::RenameNode {
                node_id: nid,
                name: max_name,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::DuplicateNode {
                node_id: nid,
                name: None,
            },
        )
        .unwrap();
    let copy_id = scene.selected_node.unwrap();
    assert!(scene.nodes[&copy_id].name.chars().count() <= MAX_NODE_NAME_LEN);
    assert!(scene.nodes[&copy_id].name.ends_with(" Copy"));
}

#[test]
fn phase_i_audit_rejects_inverted_rotation_limits_and_invalid_constraints() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    let bone_id = scene.character_rig.as_ref().unwrap().bones[0].id;

    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetBoneProperties {
                bone_id,
                rotation_limits_deg: crate::PropertyPatch::Set((
                    [30.0, 0.0, 0.0],
                    [-30.0, 0.0, 0.0]
                )),
                inherit_rotation: None,
                inherit_scale: None,
                connected: None,
                deform: None,
                spring_stiffness: None,
                spring_damping: None,
                lod_level: None,
                physics_collider: crate::PropertyPatch::Unchanged,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    assert!(matches!(
        history.execute(
            &mut scene,
            Command::UpsertRigConstraint {
                constraint: crate::BoneConstraint::LookAt {
                    name: "bad".into(),
                    bone_id: crate::BoneId(9999),
                    target: glam::Vec3::new(0.0, 1.0, 1.0),
                    up: glam::Vec3::Y,
                    influence: 1.0,
                },
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
}

#[test]
fn phase_i_audit_delete_node_cleans_and_restores_metadata() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Prop".into(),
                kind: crate::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();
    let mut extras = std::collections::BTreeMap::new();
    extras.insert("tag".into(), "hero".into());
    history
        .execute(
            &mut scene,
            Command::SetNodeExtras {
                node_id: nid,
                extras,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetCollisionHull {
                node_id: nid,
                hull: Some(crate::CollisionHull::Box {
                    half_extents: [0.5, 0.5, 0.5],
                    offset: [0.0, 0.0, 0.0],
                }),
            },
        )
        .unwrap();
    assert!(scene.node_extras.contains_key(&nid));
    assert!(scene.collision_hulls.contains_key(&nid));

    history
        .execute(&mut scene, Command::DeleteNode(nid))
        .unwrap();
    assert!(!scene.node_extras.contains_key(&nid));
    assert!(!scene.collision_hulls.contains_key(&nid));

    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.node_extras.get(&nid).and_then(|m| m.get("tag")),
        Some(&"hero".to_string())
    );
    assert!(scene.collision_hulls.contains_key(&nid));
}

#[test]
fn phase_i_audit_apply_pose_preset_flipped_swaps_lr_and_spring_bake_is_stable() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();

    let (left_arm, right_arm) = {
        let rig = scene.character_rig.as_ref().unwrap();
        let l = rig.bones.iter().find(|b| b.name == "LeftArm").unwrap().id;
        let r = rig.bones.iter().find(|b| b.name == "RightArm").unwrap().id;
        (l, r)
    };

    let raised = glam::Quat::from_rotation_x(0.8);
    history
        .execute(
            &mut scene,
            Command::SetBoneRotation {
                bone_id: left_arm,
                rotation: raised,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SavePosePreset {
                name: "Wave".into(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::ApplyPosePreset {
                name: "Wave".into(),
                flipped: true,
            },
        )
        .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let right_rot = rig.bone(right_arm).unwrap().pose_local.rotation;
    assert!(
        (right_rot.w - raised.w).abs() < 0.05 || (right_rot.w + raised.w).abs() < 0.05,
        "flipped apply should transfer left pose onto right bone"
    );

    history
        .execute(
            &mut scene,
            Command::SetBoneProperties {
                bone_id: left_arm,
                rotation_limits_deg: crate::PropertyPatch::Unchanged,
                inherit_rotation: None,
                inherit_scale: None,
                connected: None,
                deform: None,
                spring_stiffness: Some(200.0),
                spring_damping: Some(0.1),
                lod_level: None,
                physics_collider: crate::PropertyPatch::Unchanged,
            },
        )
        .unwrap();
    let baked = crate::bake_spring_bones(scene.character_rig.as_ref().unwrap(), 0, 1.0).unwrap();
    for ch in &baked.channels {
        for kf in &ch.keyframes {
            assert!(kf.rotation.is_finite());
            assert!(kf.translation.is_finite());
            assert!(kf.scale.is_finite());
        }
    }
}

#[test]
fn g1_set_node_rig_skinned_undo_redo_delete_duplicate_and_serde_compat() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Floor".into(),
                kind: crate::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let floor_id = scene.selected_node.unwrap();

    // Fails cleanly when no rig exists
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetNodeRigSkinned {
                node_id: floor_id,
                skinned: false,
            },
        ),
        Err(CoreError::CharacterRigNotFound)
    ));

    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(floor_id));

    // Non-3D geometry nodes (Group / PixelCanvas) must be rejected by SetNodeRigSkinned.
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
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetNodeRigSkinned {
                node_id: group_id,
                skinned: false,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    // Opt out of rig skinning
    history
        .execute(
            &mut scene,
            Command::SetNodeRigSkinned {
                node_id: floor_id,
                skinned: false,
            },
        )
        .unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(floor_id));

    // Duplicate inherits unrigged state, and undoing duplicate cleans it up
    history
        .execute(
            &mut scene,
            Command::DuplicateNode {
                node_id: floor_id,
                name: Some("FloorCopy".into()),
            },
        )
        .unwrap();
    let copy_id = scene.selected_node.unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(copy_id));
    history.undo(&mut scene).unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .unrigged_nodes
        .contains(&copy_id));

    // Undo opt-out restores skinned=true; Redo restores skinned=false
    history.undo(&mut scene).unwrap();
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(floor_id));
    history.redo(&mut scene).unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(floor_id));

    // DeleteNode cleans unrigged_nodes entry; Undo DeleteNode restores it
    history
        .execute(&mut scene, Command::DeleteNode(floor_id))
        .unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .unrigged_nodes
        .contains(&floor_id));
    history.undo(&mut scene).unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(floor_id));

    // Switching rig presets preserves scene-level unrigged_nodes exclusions.
    history
        .execute(&mut scene, Command::ApplyHumanoidRig)
        .unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node(floor_id));
}

#[test]
fn g3_set_character_rig_rename_and_reparent_bone_with_anti_cycle_and_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    // Empty custom rig is valid and undoable
    history
        .execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(crate::CharacterRig::default()),
            },
        )
        .unwrap();
    assert!(scene.character_rig.as_ref().unwrap().bones.is_empty());
    history.undo(&mut scene).unwrap();
    assert!(scene.character_rig.is_none());

    // Apply biped rig, rename bone, undo/redo
    history
        .execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(crate::CharacterRig::biped_template()),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::RenameBone {
                bone_id: crate::BoneId(2),
                name: "  Skull  ".into(),
            },
        )
        .unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(crate::BoneId(2))
            .unwrap()
            .name,
        "Skull"
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(crate::BoneId(2))
            .unwrap()
            .name,
        "Head"
    );
    // Reject empty/whitespace bone name
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::RenameBone {
                bone_id: crate::BoneId(2),
                name: "   ".into(),
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    // ReparentBone anti-cycle: Root(0) cannot be reparented under Head(2) (its descendant) or itself
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::ReparentBone {
                bone_id: crate::BoneId(0),
                parent: Some(crate::BoneId(2)),
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::ReparentBone {
                bone_id: crate::BoneId(1),
                parent: Some(crate::BoneId(1)),
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    // Valid reparent: move Torso(1) under LeftLeg(5) and verify topological re-sorting
    // keeps parent-before-child AND remaps any manual mesh.skin_weights joint indices (with Undo).
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "TorsoArmor".into(),
                kind: crate::PrimitiveKind::Cube,
                size: 0.5,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let armor_id = scene.selected_node.unwrap();
    // Before reparent, Torso is at joint index 1.
    history
        .execute(
            &mut scene,
            Command::SetMeshVertexWeights {
                node_id: armor_id,
                vertex_ids: vec![0],
                joints: [1, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::ReparentBone {
                bone_id: crate::BoneId(1),
                parent: Some(crate::BoneId(5)),
            },
        )
        .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    let leg_pos = rig
        .bones
        .iter()
        .position(|b| b.id == crate::BoneId(5))
        .unwrap();
    let torso_pos = rig
        .bones
        .iter()
        .position(|b| b.id == crate::BoneId(1))
        .unwrap();
    assert!(
        leg_pos < torso_pos,
        "ReparentBone must topologically sort parent before child"
    );
    assert_eq!(
        scene.lowpoly_meshes[&armor_id].skin_weights[&0].joints[0], torso_pos as u16,
        "manual mesh skin_weights joint index must remap when ReparentBone reorders bones"
    );
    let world_rest = rig.world_rest_matrices();
    let leg_w = world_rest[&crate::BoneId(5)].transform_point3(glam::Vec3::ZERO);
    let torso_w = world_rest[&crate::BoneId(1)].transform_point3(glam::Vec3::ZERO);
    assert!(
        (torso_w - (leg_w + glam::Vec3::new(0.0, 0.3, 0.0))).length() < 1e-4,
        "world_rest_matrices must resolve reparented parent before child"
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(crate::BoneId(1))
            .unwrap()
            .parent,
        Some(crate::BoneId(0))
    );
    assert_eq!(
        scene.lowpoly_meshes[&armor_id].skin_weights[&0].joints[0], 1,
        "undoing ReparentBone must also restore original manual skin_weights joint indices"
    );

    // SetCharacterRig rejects cyclic or non-finite rigs
    let mut cyclic = crate::CharacterRig::biped_template();
    cyclic.bone_mut(crate::BoneId(0)).unwrap().parent = Some(crate::BoneId(2));
    assert!(matches!(
        history.execute(&mut scene, Command::SetCharacterRig { rig: Some(cyclic) }),
        Err(CoreError::OutOfBounds)
    ));
    let mut nan_rig = crate::CharacterRig::biped_template();
    nan_rig
        .bone_mut(crate::BoneId(0))
        .unwrap()
        .rest_local
        .translation
        .x = f32::NAN;
    assert!(matches!(
        history.execute(&mut scene, Command::SetCharacterRig { rig: Some(nan_rig) }),
        Err(CoreError::OutOfBounds)
    ));
    let mut neg_scale_rig = crate::CharacterRig::biped_template();
    neg_scale_rig
        .bone_mut(crate::BoneId(0))
        .unwrap()
        .rest_local
        .scale
        .x = -1.0;
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(neg_scale_rig)
            }
        ),
        Err(CoreError::OutOfBounds)
    ));
    let mut dangling_node_rig = crate::CharacterRig::biped_template();
    dangling_node_rig.unrigged_nodes.insert(NodeId(99_999));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(dangling_node_rig)
            }
        ),
        Err(CoreError::NodeNotFound(NodeId(99_999)))
    ));
    let mut dup_channel_rig = crate::CharacterRig::biped_template();
    let mut clip = crate::AnimationClip::new_empty("DupChan", 1.0);
    clip.channels.push(crate::BoneChannel {
        bone_id: crate::BoneId(0),
        keyframes: vec![crate::Keyframe::rotation_only(0.0, glam::Quat::IDENTITY)],
    });
    clip.channels.push(crate::BoneChannel {
        bone_id: crate::BoneId(0),
        keyframes: vec![crate::Keyframe::rotation_only(0.5, glam::Quat::IDENTITY)],
    });
    dup_channel_rig.animations.push(clip);
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(dup_channel_rig)
            }
        ),
        Err(CoreError::OutOfBounds)
    ));
}

#[test]
fn h1_post_process_and_material_contracts_validate_sync_and_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    // Command::SetPostProcess validates finite inputs, syncs npr_look.bloom_strength, and undoes cleanly.
    let bad_pp = crate::PostProcessSettings {
        exposure: f32::NAN,
        ..Default::default()
    };
    assert_eq!(
        history.execute(&mut scene, Command::SetPostProcess(bad_pp)),
        Err(CoreError::OutOfBounds)
    );

    let custom_pp = crate::PostProcessSettings {
        bloom_enabled: true,
        bloom_threshold: 0.85,
        bloom_intensity: 0.75,
        bloom_radius: 1.5,
        allow_post_process_in_npr: true,
        exposure: 1.4,
        aces_enabled: true,
        fog_enabled: true,
        fog_color: [0.1, 0.2, 0.3],
        fog_density: 0.05,
        fog_start: 4.0,
        fog_height_falloff: 0.4,
        ssao_enabled: true,
        ssao_radius: 0.8,
        ssao_intensity: 1.6,
        ssao_bias: 0.03,
        contrast: 1.15,
        saturation: 1.2,
        shadow_tint: [0.88, 0.92, 1.0],
        highlight_tint: [1.0, 0.95, 0.86],
        vignette_strength: 0.3,
        dof_enabled: true,
        dof_focus_distance: 6.5,
        dof_aperture: 0.5,
        ..Default::default()
    };
    history
        .execute(&mut scene, Command::SetPostProcess(custom_pp))
        .unwrap();
    assert_eq!(scene.post_process, custom_pp);
    assert!((scene.npr_look.bloom_strength - 0.75).abs() < 1e-6);

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.post_process, crate::PostProcessSettings::default());
    assert_eq!(scene.npr_look.bloom_strength, 0.0);

    // C1c: SSAO finite checks, clamping bounds, serde default backward-compatibility, and undo/redo.
    for bad_ssao in [
        crate::PostProcessSettings {
            ssao_radius: f32::NAN,
            ..Default::default()
        },
        crate::PostProcessSettings {
            ssao_intensity: f32::INFINITY,
            ..Default::default()
        },
        crate::PostProcessSettings {
            ssao_bias: f32::NEG_INFINITY,
            ..Default::default()
        },
    ] {
        assert_eq!(
            history.execute(&mut scene, Command::SetPostProcess(bad_ssao)),
            Err(CoreError::OutOfBounds)
        );
    }
    let clamped_ssao = crate::PostProcessSettings {
        ssao_enabled: true,
        ssao_radius: 99.0,
        ssao_intensity: -2.0,
        ssao_bias: 5.0,
        ..Default::default()
    };
    let g_before = scene.render_settings_gen();
    history
        .execute(&mut scene, Command::SetPostProcess(clamped_ssao))
        .unwrap();
    assert!(scene.render_settings_gen() > g_before);
    assert!(scene.post_process.ssao_enabled);
    assert!((scene.post_process.ssao_radius - 5.0).abs() < 1e-6);
    assert!((scene.post_process.ssao_intensity - 0.0).abs() < 1e-6);
    assert!((scene.post_process.ssao_bias - 0.5).abs() < 1e-6);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.post_process, crate::PostProcessSettings::default());
    history.redo(&mut scene).unwrap();
    assert!(scene.post_process.ssao_enabled);
    history.undo(&mut scene).unwrap();

    // Legacy SetNprLookParams stays synced with post_process bloom fields.
    history
        .execute(
            &mut scene,
            Command::SetNprLookParams {
                params: crate::NprLookParams {
                    hatching_strength: 0.2,
                    bloom_strength: 1.1,
                    msaa_samples: 4,
                },
            },
        )
        .unwrap();
    assert!(scene.post_process.bloom_enabled);
    assert!((scene.post_process.bloom_intensity - 1.1).abs() < 1e-6);
    history.undo(&mut scene).unwrap();
    assert!(!scene.post_process.bloom_enabled);

    // Command::SetSumieSettings validates finite inputs, clamps bounds, and undoes cleanly.
    let bad_sumie = crate::SumieSettings {
        outline_width: f32::NAN,
        ..Default::default()
    };
    assert!(matches!(
        history.execute(&mut scene, Command::SetSumieSettings(bad_sumie)),
        Err(CoreError::OutOfBounds)
    ));
    let custom_sumie = crate::SumieSettings {
        outline_width: 0.03,
        paper_grain: 0.12,
        ink_rim_strength: 0.8,
        specular_strength: 0.4,
        ink_color: [0.1, 0.2, 0.3],
        band_thresholds: [0.18, 0.62],
        paper_grain_scale: 32.0,
        ink_rim_power: 3.5,
        outline_distance_scale: 0.12,
    };
    history
        .execute(&mut scene, Command::SetSumieSettings(custom_sumie))
        .unwrap();
    assert_eq!(scene.sumie, custom_sumie);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.sumie, crate::SumieSettings::default());

    // S3: EnvironmentSettings & LightingSettings validate, clamp, undo/redo, and preserve serde defaults.
    let bad_env = crate::EnvironmentSettings {
        grid_spacing: f32::NAN,
        ..Default::default()
    };
    assert_eq!(
        history.execute(&mut scene, Command::SetEnvironmentSettings(bad_env)),
        Err(CoreError::OutOfBounds)
    );
    let washi_env = crate::EnvironmentSettings::washi_paper();
    history
        .execute(&mut scene, Command::SetEnvironmentSettings(washi_env))
        .unwrap();
    assert_eq!(scene.environment, washi_env);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.environment, crate::EnvironmentSettings::dark_studio());

    let bad_light = crate::LightingSettings {
        shadow_strength: f32::INFINITY,
        ..Default::default()
    };
    assert_eq!(
        history.execute(&mut scene, Command::SetLightingSettings(bad_light)),
        Err(CoreError::OutOfBounds)
    );
    let custom_light = crate::LightingSettings {
        shadow_strength: 0.8,
        key_light_color: [1.0, 0.95, 0.85],
        key_intensity: 1.4,
        ambient_intensity: 0.75,
        fill_intensity: 0.4,
        rim_intensity: 0.25,
    };
    history
        .execute(&mut scene, Command::SetLightingSettings(custom_light))
        .unwrap();
    assert_eq!(scene.lighting, custom_light);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lighting, crate::LightingSettings::default());

    // Command::ImportVoxelVolume inserts a pre-populated volume in 1 undoable step.
    let mut imported_vol = crate::VoxelVolume::new();
    let vox_color = PaletteIndex::new(3).unwrap();
    imported_vol.set(VoxelCoord::new(1, 2, 3), Some(vox_color));
    history
        .execute(
            &mut scene,
            Command::ImportVoxelVolume {
                name: "ImportedVox".into(),
                volume: Box::new(imported_vol),
            },
        )
        .unwrap();
    let imported_id = scene.selected_node.unwrap();
    assert_eq!(
        scene.voxel_volumes[&imported_id].get(VoxelCoord::new(1, 2, 3)),
        Some(vox_color)
    );
    history.undo(&mut scene).unwrap();
    assert!(!scene.voxel_volumes.contains_key(&imported_id));

    // PaletteEntry & MeshMaterial reject NaN and clamp HDR emissive / transmission / IOR.
    let idx = PaletteIndex::new(5).unwrap();
    let mut bad_pal = crate::PaletteEntry::matte("Bad", crate::Rgba8::rgb(255, 0, 0));
    bad_pal.ior = f32::INFINITY;
    assert_eq!(
        history.execute(
            &mut scene,
            Command::SetPaletteEntry {
                index: idx,
                entry: bad_pal,
            }
        ),
        Err(CoreError::OutOfBounds)
    );
    let mut neon_glass = crate::PaletteEntry::matte("NeonGlass", crate::Rgba8::rgb(80, 220, 255));
    neon_glass.emissive = 25.0;
    neon_glass.transmission = 1.5;
    neon_glass.ior = 0.5;
    history
        .execute(
            &mut scene,
            Command::SetPaletteEntry {
                index: idx,
                entry: neon_glass,
            },
        )
        .unwrap();
    let saved = scene.palette.get(idx).unwrap();
    assert_eq!(saved.emissive, 20.0);
    assert_eq!(saved.transmission, 1.0);
    assert_eq!(saved.ior, 1.0);

    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Gem".into(),
                kind: crate::PrimitiveKind::Cube,
                size: 1.0,
                material: idx,
            },
        )
        .unwrap();
    let mesh_id = scene.selected_node.unwrap();
    let bad_mat = crate::MeshMaterial {
        emissive_intensity: f32::NAN,
        ..Default::default()
    };
    assert_eq!(
        history.execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id: mesh_id,
                material: bad_mat,
            }
        ),
        Err(CoreError::OutOfBounds)
    );
    history
        .execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id: mesh_id,
                material: crate::MeshMaterial {
                    emissive: [0.2, 0.9, 1.0],
                    emissive_intensity: 50.0,
                    transmission: 0.9,
                    ior: 2.8,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    let mat = scene.lowpoly_meshes[&mesh_id].material;
    assert_eq!(mat.emissive_intensity, 20.0);
    assert!((mat.transmission - 0.9).abs() < 1e-6);
    assert_eq!(mat.ior, 2.5);
}

#[test]
fn c2b_wrap_sss_and_fresnel_dissolve_validation_clamp_and_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    let idx = PaletteIndex::new(14).unwrap();

    // 1. PaletteEntry finite rejection, clamping, and undo.
    let mut bad_pal = crate::PaletteEntry::matte("BadSSS", crate::Rgba8::rgb(220, 180, 160));
    bad_pal.wrap_sss_strength = f32::NAN;
    assert_eq!(
        history.execute(
            &mut scene,
            Command::SetPaletteEntry {
                index: idx,
                entry: bad_pal,
            }
        ),
        Err(CoreError::OutOfBounds)
    );

    let mut skin_pal = crate::PaletteEntry::matte("WarmSkin", crate::Rgba8::rgb(235, 195, 170));
    skin_pal.wrap_sss_strength = 2.5;
    skin_pal.sss_tint = [1.5, -0.2, 0.3];
    skin_pal.fresnel_fade_power = 12.0;
    skin_pal.dissolve_noise_scale = 120.0;
    skin_pal.dissolve_threshold = 1.8;
    history
        .execute(
            &mut scene,
            Command::SetPaletteEntry {
                index: idx,
                entry: skin_pal,
            },
        )
        .unwrap();
    let saved_pal = scene.palette.get(idx).unwrap();
    assert_eq!(saved_pal.wrap_sss_strength, 1.0);
    assert_eq!(saved_pal.sss_tint, [1.0, 0.0, 0.3]);
    assert_eq!(saved_pal.fresnel_fade_power, 8.0);
    assert_eq!(saved_pal.dissolve_noise_scale, 64.0);
    assert_eq!(saved_pal.dissolve_threshold, 1.0);
    assert!(saved_pal.has_c2b_shading());
    history.undo(&mut scene).unwrap();

    // 2. MeshMaterial finite rejection, clamping, and undo.
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "OrganicOrb".into(),
                kind: crate::PrimitiveKind::Sphere,
                size: 1.0,
                material: idx,
            },
        )
        .unwrap();
    let mesh_id = scene.selected_node.unwrap();

    assert_eq!(
        history.execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id: mesh_id,
                material: crate::MeshMaterial {
                    dissolve_threshold: f32::INFINITY,
                    ..Default::default()
                },
            }
        ),
        Err(CoreError::OutOfBounds)
    );
    history
        .execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id: mesh_id,
                material: crate::MeshMaterial {
                    wrap_sss_strength: 0.75,
                    sss_tint: [1.0, 0.35, 0.2],
                    fresnel_fade_power: 2.5,
                    dissolve_noise_scale: 0.1,
                    dissolve_threshold: 0.4,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    let saved_mat = scene.lowpoly_meshes[&mesh_id].material;
    assert!((saved_mat.wrap_sss_strength - 0.75).abs() < 1e-6);
    assert!((saved_mat.fresnel_fade_power - 2.5).abs() < 1e-6);
    assert_eq!(saved_mat.dissolve_noise_scale, 0.5);
    assert!((saved_mat.dissolve_threshold - 0.4).abs() < 1e-6);
    assert!(saved_mat.has_c2b_shading());
    history.undo(&mut scene).unwrap();
    assert!(!scene.lowpoly_meshes[&mesh_id].material.has_c2b_shading());

    // 3. NodeMaterialOverride finite rejection, clamping, is_identity, and undo.
    assert_eq!(
        history.execute(
            &mut scene,
            Command::SetNodeMaterialOverride {
                node_id: mesh_id,
                override_data: Some(crate::NodeMaterialOverride {
                    fresnel_fade_power: f32::NAN,
                    ..Default::default()
                }),
            }
        ),
        Err(CoreError::OutOfBounds)
    );
    let ov = crate::NodeMaterialOverride {
        wrap_sss_strength: 0.65,
        sss_tint: [1.0, 0.4, 0.2],
        fresnel_fade_power: 3.0,
        dissolve_noise_scale: 12.0,
        dissolve_threshold: 0.35,
        ..Default::default()
    };
    assert!(!ov.is_identity());
    history
        .execute(
            &mut scene,
            Command::SetNodeMaterialOverride {
                node_id: mesh_id,
                override_data: Some(ov),
            },
        )
        .unwrap();
    let stored = scene.node_material_overrides.get(&mesh_id).unwrap();
    assert!((stored.wrap_sss_strength - 0.65).abs() < 1e-6);
    assert!((stored.fresnel_fade_power - 3.0).abs() < 1e-6);
    history.undo(&mut scene).unwrap();
    assert!(!scene.node_material_overrides.contains_key(&mesh_id));
}

#[test]
fn pixel_canvas_4k_bounds_and_resize_undo_redo() {
    use crate::pixel::{PixelCoord, MAX_PIXEL_CANVAS_DIM};
    use crate::HistoryStack;

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();

    // Exceeding 4096 or 0 must fail cleanly.
    assert_eq!(
        history.execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "TooWide".into(),
                width: MAX_PIXEL_CANVAS_DIM + 1,
                height: 16,
            },
        ),
        Err(CoreError::OutOfBounds)
    );
    assert_eq!(
        history.execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "Zero".into(),
                width: 0,
                height: 16,
            },
        ),
        Err(CoreError::OutOfBounds)
    );

    // 4096-wide canvas is supported.
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "Wide4K".into(),
                width: MAX_PIXEL_CANVAS_DIM,
                height: 4,
            },
        )
        .unwrap();
    let wide_id = scene.selected_node.unwrap();
    assert_eq!(scene.pixel_canvases[&wide_id].width, 4096);
    assert_eq!(scene.pixel_canvases[&wide_id].height, 4);

    // Create a small canvas, paint inside and outside crop region, add a 2nd frame, then resize.
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "Resizable".into(),
                width: 8,
                height: 8,
            },
        )
        .unwrap();
    let id = scene.selected_node.unwrap();
    let layer_id = scene.pixel_canvases[&id].frames[0].layers[0].id;
    let color = PaletteIndex::new(4).unwrap();
    history
        .execute(
            &mut scene,
            Command::DrawPixels {
                node_id: id,
                frame: FrameIndex(0),
                layer_id,
                edits: vec![
                    PixelEdit {
                        coord: PixelCoord::new(1, 2),
                        color: Some(color),
                    },
                    PixelEdit {
                        coord: PixelCoord::new(6, 7),
                        color: Some(color),
                    },
                ],
            },
        )
        .unwrap();
    history
        .execute(&mut scene, Command::AddPixelFrame { node_id: id })
        .unwrap();

    // Grow to 16x12: both pixels and both frames stay intact.
    history
        .execute(
            &mut scene,
            Command::ResizePixelCanvas {
                node_id: id,
                width: 16,
                height: 12,
            },
        )
        .unwrap();
    {
        let c = &scene.pixel_canvases[&id];
        assert_eq!((c.width, c.height), (16, 12));
        assert_eq!(c.frames.len(), 2);
        assert_eq!(
            c.frames[0].layers[0].get(PixelCoord::new(1, 2)),
            Some(color)
        );
        assert_eq!(
            c.frames[0].layers[0].get(PixelCoord::new(6, 7)),
            Some(color)
        );
        assert_eq!(c.frames[1].layers[0].width(), 16);
        assert_eq!(c.frames[1].layers[0].height(), 12);
    }

    // Shrink to 4x4: (1,2) survives, (6,7) is cropped.
    history
        .execute(
            &mut scene,
            Command::ResizePixelCanvas {
                node_id: id,
                width: 4,
                height: 4,
            },
        )
        .unwrap();
    {
        let c = &scene.pixel_canvases[&id];
        assert_eq!((c.width, c.height), (4, 4));
        assert_eq!(
            c.frames[0].layers[0].get(PixelCoord::new(1, 2)),
            Some(color)
        );
        assert_eq!(c.frames[0].layers[0].get(PixelCoord::new(6, 7)), None);
    }

    // Out-of-bounds resize fails without mutating canvas.
    assert_eq!(
        history.execute(
            &mut scene,
            Command::ResizePixelCanvas {
                node_id: id,
                width: MAX_PIXEL_CANVAS_DIM + 1,
                height: 4,
            },
        ),
        Err(CoreError::OutOfBounds)
    );
    assert_eq!(scene.pixel_canvases[&id].width, 4);

    // Undo restores 16x12 and cropped pixel (6,7).
    history.undo(&mut scene).unwrap();
    {
        let c = &scene.pixel_canvases[&id];
        assert_eq!((c.width, c.height), (16, 12));
        assert_eq!(
            c.frames[0].layers[0].get(PixelCoord::new(6, 7)),
            Some(color)
        );
    }

    // Redo reapplies 4x4 shrink.
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.pixel_canvases[&id].width, 4);
    assert_eq!(scene.pixel_canvases[&id].height, 4);
}

#[test]
fn flood_fill_pixels_uses_compact_rle_undo_and_roundtrips_undo_redo() {
    use crate::pixel::{FrameIndex, PixelCoord};

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "Fill4KTest".into(),
                width: 64,
                height: 64,
            },
        )
        .unwrap();
    let id = scene.active_pixel_node().unwrap();
    let layer_id = scene.pixel_canvases[&id].frames[0].layers[0].id;
    let fill_color = PaletteIndex::new(3).unwrap();

    // Direct apply verifies compact RLE undo delta (1 run for empty layer).
    let delta = (Command::FloodFillPixels {
        node_id: id,
        frame: FrameIndex(0),
        layer_id,
        start: PixelCoord::new(0, 0),
        color: Some(fill_color),
        global: false,
    })
    .apply(&mut scene)
    .unwrap();
    match &delta {
        UndoDelta::RestorePixelTiles { tiles, .. } => {
            assert_eq!(tiles.len(), 1);
            assert_eq!(tiles[0].rle_pixels, vec![(64 * 64, None)]);
        }
        other => panic!("expected RestorePixelTiles, got {other:?}"),
    }
    assert_eq!(
        scene.pixel_canvases[&id].frames[0].layers[0].get(PixelCoord::new(63, 63)),
        Some(fill_color)
    );
    delta.revert(&mut scene).unwrap();
    assert_eq!(
        scene.pixel_canvases[&id].frames[0].layers[0].get(PixelCoord::new(63, 63)),
        None
    );

    // HistoryStack execute -> undo -> redo roundtrip + OOB rejection.
    history
        .execute(
            &mut scene,
            Command::FloodFillPixels {
                node_id: id,
                frame: FrameIndex(0),
                layer_id,
                start: PixelCoord::new(10, 10),
                color: Some(fill_color),
                global: false,
            },
        )
        .unwrap();
    assert_eq!(
        scene.pixel_canvases[&id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
        Some(fill_color)
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.pixel_canvases[&id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
        None
    );
    history.redo(&mut scene).unwrap();
    assert_eq!(
        scene.pixel_canvases[&id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
        Some(fill_color)
    );
    assert_eq!(
        history.execute(
            &mut scene,
            Command::FloodFillPixels {
                node_id: id,
                frame: FrameIndex(0),
                layer_id,
                start: PixelCoord::new(64, 0),
                color: Some(fill_color),
                global: false,
            },
        ),
        Err(CoreError::OutOfBounds)
    );
}

#[test]
fn audit_command_bus_regressions_clips_bones_rollback_and_pixel_layer() {
    use crate::HistoryStack;

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();

    // 1. RemoveAnimationClip on last clip stops playing & clears overrides
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    scene.character_rig.as_mut().unwrap().playing = true;
    while scene
        .character_rig
        .as_ref()
        .is_some_and(|r| !r.animations.is_empty())
    {
        history
            .execute(&mut scene, Command::RemoveAnimationClip { clip_index: 0 })
            .unwrap();
    }
    assert!(!scene.character_rig.as_ref().unwrap().playing);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 1);

    // 2. ReplaceAnimationClip targets exact index even when clip names collide
    history
        .execute(
            &mut scene,
            Command::AddAnimationClip {
                name: "Dup".into(),
                duration_secs: 1.0,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::AddAnimationClip {
                name: "Dup".into(),
                duration_secs: 2.0,
            },
        )
        .unwrap();
    let idx_second = scene.character_rig.as_ref().unwrap().animations.len() - 1;
    let mut replacement = crate::character::AnimationClip::new_empty("Dup", 4.0);
    replacement.stepped_fps = Some(12.0);
    history
        .execute(
            &mut scene,
            Command::ReplaceAnimationClip {
                clip_index: idx_second,
                clip: replacement,
                activate: false,
            },
        )
        .unwrap();
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations[idx_second - 1].duration_secs,
        1.0
    );
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations[idx_second].duration_secs,
        4.0
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations[idx_second].duration_secs,
        2.0
    );

    // 3. RemoveBone cleans dangling selected_bone and remaps manual skin_weights
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Skinned".into(),
                kind: crate::mesh::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let mesh_id = scene.selected_node.unwrap();
    // Bone index 5 -> LeftLeg, index 6 -> RightLeg; attach skin weights to bone 6 and remove bone 5
    crate::LowPolyMesh::cow_mut(scene.lowpoly_meshes.get_mut(&mesh_id).unwrap())
        .skin_weights
        .insert(
            0,
            crate::character::VertexSkinWeights {
                joints: [6, 5, 0, 0],
                weights: [0.6, 0.4, 0.0, 0.0],
            },
        );
    scene.selected_bone = Some(BoneId(5));
    history
        .execute(&mut scene, Command::RemoveBone { bone_id: BoneId(5) })
        .unwrap();
    assert_eq!(scene.selected_bone, None);
    let remapped = scene.lowpoly_meshes[&mesh_id].skin_weights[&0];
    // Old joint 6 moved to index 5 and renormalized to weight 1.0
    assert_eq!(remapped.joints[0], 5);
    assert!((remapped.weights[0] - 1.0).abs() < 1e-5);

    // 4. UpsertRigConstraint trims whitespace so RemoveRigConstraint finds it cleanly
    history
        .execute(
            &mut scene,
            Command::UpsertRigConstraint {
                constraint: crate::character::BoneConstraint::LookAt {
                    name: "  AimHead  ".into(),
                    bone_id: BoneId(2),
                    target: glam::Vec3::new(0.0, 1.5, 2.0),
                    up: glam::Vec3::Y,
                    influence: 0.75,
                },
            },
        )
        .unwrap();
    match &scene.character_rig.as_ref().unwrap().constraints[0] {
        crate::character::BoneConstraint::LookAt { name, .. } => assert_eq!(name, "AimHead"),
        other => panic!("expected LookAt constraint, got {other:?}"),
    }
    history
        .execute(
            &mut scene,
            Command::RemoveRigConstraint {
                name: "AimHead".into(),
            },
        )
        .unwrap();
    assert!(scene.character_rig.as_ref().unwrap().constraints.is_empty());

    // 5. SetNodeTransformKeyframe fails atomically without leaving an orphan rig when node_id is missing
    let mut clean_scene = SceneState::new();
    let mut clean_hist = HistoryStack::new();
    assert!(clean_hist
        .execute(
            &mut clean_scene,
            Command::SetNodeTransformKeyframe {
                clip_index: 0,
                node_id: NodeId(9999),
                keyframe: crate::character::Keyframe::rotation_only(0.0, glam::Quat::IDENTITY),
            },
        )
        .is_err());
    assert!(clean_scene.character_rig.is_none());

    // 6. SetActivePixelLayer execute + undo + redo
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "LayerTest".into(),
                width: 8,
                height: 8,
            },
        )
        .unwrap();
    let pix_id = scene.active_pixel_node().unwrap();
    history
        .execute(
            &mut scene,
            Command::AddPixelLayer {
                node_id: pix_id,
                frame: FrameIndex(0),
                name: "Top".into(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetActivePixelLayer {
                node_id: pix_id,
                frame: FrameIndex(0),
                layer_index: 0,
            },
        )
        .unwrap();
    assert_eq!(scene.pixel_canvases[&pix_id].frames[0].active_layer, 0);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.pixel_canvases[&pix_id].frames[0].active_layer, 1);
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.pixel_canvases[&pix_id].frames[0].active_layer, 0);
}

#[test]
fn audit_regressions_dirty_tracker_uid_tiles_depth_join_cap_and_mesh_version() {
    use crate::pixel::{PixelLayer, PixelRect, PixelTileSnapshot};
    use crate::HistoryStack;

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();

    // F1: Cloning a PixelCanvas produces a fresh dirty_tracker_uid so ReplaceSceneState invalidates GPU caches.
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "UidCanvas".into(),
                width: 32,
                height: 32,
            },
        )
        .unwrap();
    let pix_id = scene.active_pixel_node().unwrap();
    let uid_before = scene.pixel_canvases[&pix_id].dirty_tracker_uid();
    let cloned_scene = scene.clone();
    let uid_cloned = cloned_scene.pixel_canvases[&pix_id].dirty_tracker_uid();
    assert_ne!(
        uid_before, uid_cloned,
        "cloned PixelCanvas must allocate a distinct dirty_tracker_uid"
    );

    // H2: PixelRect::split_into_tiles does not overflow on extreme u32 coordinates.
    let extreme = PixelRect {
        x: u32::MAX - 8,
        y: u32::MAX - 8,
        width: 100,
        height: 100,
    };
    let tiles = extreme.split_into_tiles(256);
    assert!(!tiles.is_empty());

    // H2 & L3: PixelLayer::validate_tile_rle rejects corrupted RLE lengths without partial writes.
    let mut layer = PixelLayer::new(LayerId(1), "Base", 16, 16);
    let c1 = PaletteIndex::new(1).unwrap();
    layer.set(PixelCoord::new(0, 0), Some(c1));
    let bad_snap = PixelTileSnapshot {
        tile_x: 0,
        tile_y: 0,
        width: 4,
        height: 4,
        rle_pixels: vec![(10, Some(c1))], // expected 16 pixels, only 10 provided
    };
    assert!(!layer.validate_tile_rle(&bad_snap));
    assert!(!layer.restore_tile_rle(&bad_snap));
    assert_eq!(layer.get(PixelCoord::new(0, 0)), Some(c1));

    // L4: SetNodeParent rejects reparenting a tall child subtree beyond MAX_NODE_HIERARCHY_DEPTH.
    let mut deep_scene = SceneState::new();
    let mut deep_hist = HistoryStack::new();
    let mut chain_a = Vec::new();
    for i in 0..40 {
        deep_hist
            .execute(
                &mut deep_scene,
                Command::CreateNode {
                    name: format!("A{i}"),
                    kind: NodeKind::Group,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        let nid = deep_scene.selected_node.unwrap();
        if let Some(&prev) = chain_a.last() {
            deep_hist
                .execute(
                    &mut deep_scene,
                    Command::SetNodeParent {
                        node_id: nid,
                        parent: Some(prev),
                    },
                )
                .unwrap();
        }
        chain_a.push(nid);
    }
    let mut chain_b = Vec::new();
    for i in 0..40 {
        deep_hist
            .execute(
                &mut deep_scene,
                Command::CreateNode {
                    name: format!("B{i}"),
                    kind: NodeKind::Group,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        let nid = deep_scene.selected_node.unwrap();
        if let Some(&prev) = chain_b.last() {
            deep_hist
                .execute(
                    &mut deep_scene,
                    Command::SetNodeParent {
                        node_id: nid,
                        parent: Some(prev),
                    },
                )
                .unwrap();
        }
        chain_b.push(nid);
    }
    // Combining depth 40 + subtree height 40 = 80 > MAX_NODE_HIERARCHY_DEPTH (64) must fail!
    assert!(deep_hist
        .execute(
            &mut deep_scene,
            Command::SetNodeParent {
                node_id: chain_b[0],
                parent: Some(*chain_a.last().unwrap()),
            },
        )
        .is_err());

    // H4: join_meshes enforces MAX_JOIN_VERTICES cap against DoS.
    let mut big_target = crate::LowPolyMesh::new();
    big_target.vertices = vec![glam::Vec3::ZERO; 200_000];
    let mut big_src = crate::LowPolyMesh::new();
    big_src.vertices = vec![glam::Vec3::ONE; 100_000];
    assert!(crate::mesh::ops::join_meshes(
        &[
            (&big_target, glam::Mat4::IDENTITY),
            (&big_src, glam::Mat4::IDENTITY),
        ],
        glam::Mat4::IDENTITY,
    )
    .is_err());

    // F2: apply_sculpt_stroke and RemoveBone/ReparentBone bump LowPolyMesh::version().
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "SculptVer".into(),
                kind: crate::mesh::PrimitiveKind::Cube,
                size: 1.0,
                material: c1,
            },
        )
        .unwrap();
    let mid = scene.selected_node.unwrap();
    let v0 = scene.lowpoly_meshes[&mid].version();
    let moved = crate::mesh::apply_sculpt_stroke(
        crate::LowPolyMesh::cow_mut(scene.lowpoly_meshes.get_mut(&mid).unwrap()),
        crate::mesh::SculptStrokeParams {
            brush: crate::mesh::SculptBrushKind::Inflate,
            center: [0.0, 0.5, 0.0],
            normal: [0.0, 1.0, 0.0],
            drag_delta: [0.0, 0.0, 0.0],
            radius: 1.5,
            strength: 0.5,
            mirror_x: false,
            falloff: crate::mesh::SculptFalloff::Smooth,
        },
    );
    assert!(!moved.is_empty());
    let v1 = scene.lowpoly_meshes[&mid].version();
    assert!(v1 > v0, "apply_sculpt_stroke must bump mesh version");

    // Attach manual skin weights so ReparentBone (reordering bones) & RemoveBone mutate mesh.skin_weights
    crate::LowPolyMesh::cow_mut(scene.lowpoly_meshes.get_mut(&mid).unwrap())
        .skin_weights
        .insert(
            0,
            crate::character::VertexSkinWeights {
                joints: [6, 2, 0, 0],
                weights: [0.6, 0.4, 0.0, 0.0],
            },
        );

    history
        .execute(
            &mut scene,
            Command::ReparentBone {
                bone_id: BoneId(2),
                parent: Some(BoneId(3)),
            },
        )
        .unwrap();
    let v2 = scene.lowpoly_meshes[&mid].version();
    assert!(
        v2 > v1,
        "ReparentBone remapping skin_weights must bump mesh version"
    );

    history
        .execute(&mut scene, Command::RemoveBone { bone_id: BoneId(5) })
        .unwrap();
    let v3 = scene.lowpoly_meshes[&mid].version();
    assert!(
        v3 > v2,
        "RemoveBone remapping skin_weights must bump mesh version"
    );
}

#[test]
fn add_pixel_layer_succeeds_at_128_frames() {
    let mut scene = SceneState::default();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "Anim128".into(),
                width: 8,
                height: 8,
            },
        )
        .unwrap();
    let nid = scene.selected_node.unwrap();

    for _ in 1..128 {
        history
            .execute(&mut scene, Command::AddPixelFrame { node_id: nid })
            .unwrap();
    }
    assert_eq!(scene.pixel_canvases[&nid].frames.len(), 128);
    assert!(matches!(
        history.execute(&mut scene, Command::AddPixelFrame { node_id: nid }),
        Err(CoreError::OutOfBounds)
    ));

    // Adding a layer to an existing frame must still succeed when frames.len() == 128.
    history
        .execute(
            &mut scene,
            Command::AddPixelLayer {
                node_id: nid,
                frame: FrameIndex(0),
                name: "Overlay".into(),
            },
        )
        .unwrap();
    assert_eq!(scene.pixel_canvases[&nid].frames[0].layers.len(), 2);
}

#[test]
fn clear_scene_and_apply_rig_templates_clear_and_restore_selected_bone() {
    let mut scene = SceneState::default();
    let mut history = crate::HistoryStack::default();

    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    let biped_bone = scene.character_rig.as_ref().unwrap().bones[0].id;
    scene.selected_bone = Some(biped_bone);

    // ApplyHumanoidRig clears stale selected_bone and restores both rig + selected_bone on undo.
    history
        .execute(&mut scene, Command::ApplyHumanoidRig)
        .unwrap();
    assert_eq!(scene.selected_bone, None);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.selected_bone, Some(biped_bone));

    // ApplyBipedRig also clears stale selected_bone and restores on undo.
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    assert_eq!(scene.selected_bone, None);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.selected_bone, Some(biped_bone));

    // ClearScene clears selected_bone and restores rig + selected_bone on undo.
    history.execute(&mut scene, Command::ClearScene).unwrap();
    assert_eq!(scene.selected_bone, None);
    assert!(scene.character_rig.is_none());
    history.undo(&mut scene).unwrap();
    assert!(scene.character_rig.is_some());
    assert_eq!(scene.selected_bone, Some(biped_bone));
}

#[test]
fn set_animation_playback_time_undo_redo_and_ephemeral_tick() {
    let mut scene = SceneState::default();
    let mut history = crate::HistoryStack::default();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();

    // Manually pose bone 0 without keyframing to confirm Undo restores exact unkeyed pose_local.
    let bone_id = scene.character_rig.as_ref().unwrap().bones[0].id;
    let manual_rot = Quat::from_rotation_y(0.65);
    history
        .execute(
            &mut scene,
            Command::SetBoneRotation {
                bone_id,
                rotation: manual_rot,
            },
        )
        .unwrap();
    let pose_before = scene.character_rig.as_ref().unwrap().bones[0].pose_local;

    history
        .execute(
            &mut scene,
            Command::SetAnimationPlaybackTime {
                clip_index: None,
                time_secs: 0.4,
                playing: Some(true),
            },
        )
        .unwrap();
    {
        let rig = scene.character_rig.as_ref().unwrap();
        assert!((rig.playback_time - 0.4).abs() < 1e-6);
        assert!(rig.playing);
    }

    // Ephemeral playback tick advances playback_time and marks viewport dirty without bumping revision.
    let rev_before = scene.revision;
    scene.dirty_viewport = false;
    assert!(scene.advance_animation_playback(0.1));
    assert_eq!(scene.revision, rev_before);
    assert!(scene.dirty_viewport);
    assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.5).abs() < 1e-5);

    // Reject negative or non-finite dt cleanly.
    assert!(!scene.advance_animation_playback(-0.1));
    assert!(!scene.advance_animation_playback(f32::NAN));

    // Undo restores exact pre-command playback_time, playing=false, and unkeyed bone pose_local.
    history.undo(&mut scene).unwrap();
    {
        let rig = scene.character_rig.as_ref().unwrap();
        assert!((rig.playback_time - 0.0).abs() < 1e-6);
        assert!(!rig.playing);
        assert_eq!(rig.bones[0].pose_local, pose_before);
    }

    // Redo reapplies 0.4s and playing=true.
    history.redo(&mut scene).unwrap();
    {
        let rig = scene.character_rig.as_ref().unwrap();
        assert!((rig.playback_time - 0.4).abs() < 1e-6);
        assert!(rig.playing);
    }
}

#[test]
fn mf1a_cow_sharing_and_version_preservation_across_clone() {
    use std::sync::Arc;

    let mut vol = VoxelVolume::new();
    let c1 = PaletteIndex::new(2).unwrap();
    let c2 = PaletteIndex::new(5).unwrap();
    let coord_a = VoxelCoord::new(1, 2, 3); // chunk (0, 0, 0)
    let coord_b = VoxelCoord::new(20, 2, 3); // chunk (1, 0, 0)
    vol.set(coord_a, Some(c1));
    vol.set(coord_b, Some(c1));

    let chunk_a = crate::voxel::ChunkCoord::new(0, 0, 0);
    let chunk_b = crate::voxel::ChunkCoord::new(1, 0, 0);
    let ver_a_before = vol.chunk_version(chunk_a);
    let ver_b_before = vol.chunk_version(chunk_b);

    // Cloning VoxelVolume shares chunk Arc pointers and preserves chunk versions (A1, A2).
    let mut cloned_vol = vol.clone();
    assert!(Arc::ptr_eq(
        &vol.chunks()[&chunk_a],
        &cloned_vol.chunks()[&chunk_a]
    ));
    assert!(Arc::ptr_eq(
        &vol.chunks()[&chunk_b],
        &cloned_vol.chunks()[&chunk_b]
    ));
    assert_eq!(cloned_vol.chunk_version(chunk_a), ver_a_before);
    assert_eq!(cloned_vol.chunk_version(chunk_b), ver_b_before);

    // Mutating chunk_a in cloned_vol detaches only chunk_a via CoW; chunk_b remains shared.
    cloned_vol.set(coord_a, Some(c2));
    assert!(!Arc::ptr_eq(
        &vol.chunks()[&chunk_a],
        &cloned_vol.chunks()[&chunk_a]
    ));
    assert!(Arc::ptr_eq(
        &vol.chunks()[&chunk_b],
        &cloned_vol.chunks()[&chunk_b]
    ));
    assert_eq!(vol.get(coord_a), Some(c1));
    assert_eq!(cloned_vol.get(coord_a), Some(c2));
    assert!(cloned_vol.chunk_version(chunk_a) > ver_a_before);
    assert_eq!(cloned_vol.chunk_version(chunk_b), ver_b_before);

    // LowPolyMesh preserves version across Clone and supports Arc CoW helpers.
    let mesh = crate::mesh::ops::create_primitive(crate::mesh::PrimitiveKind::Cube, 1.0, c1);
    let v0 = mesh.version();
    let mesh_clone = mesh.clone();
    assert_eq!(mesh_clone.version(), v0);

    let mut shared_mesh = mesh.share();
    let shared_mesh_2 = Arc::clone(&shared_mesh);
    assert!(Arc::ptr_eq(&shared_mesh, &shared_mesh_2));
    crate::LowPolyMesh::cow_mut(&mut shared_mesh).mark_dirty();
    assert!(!Arc::ptr_eq(&shared_mesh, &shared_mesh_2));
    assert!(shared_mesh.version() > v0);

    // MeshTexture supports Arc CoW sharing & detachment.
    let tex = crate::MeshTexture::solid(16, 16, crate::Rgba8::rgb(10, 20, 30));
    let mut shared_tex = tex.share();
    let shared_tex_2 = Arc::clone(&shared_tex);
    assert!(Arc::ptr_eq(&shared_tex, &shared_tex_2));
    crate::MeshTexture::cow_mut(&mut shared_tex).fill(crate::Rgba8::rgb(40, 50, 60));
    assert!(!Arc::ptr_eq(&shared_tex, &shared_tex_2));
    assert_eq!(&shared_tex_2.rgba[0..3], &[10, 20, 30]);
    assert_eq!(&shared_tex.rgba[0..3], &[40, 50, 60]);
}

#[test]
fn mf1a_cached_local_bounds_and_generation_counters() {
    let mut scene = SceneState::default();
    let mut history = crate::HistoryStack::default();
    let c1 = PaletteIndex::new(3).unwrap();

    let g_render_0 = scene.render_settings_gen();
    let g_geom_0 = scene.geometry_gen();
    let g_xform_0 = scene.transform_gen();
    let g_light_0 = scene.lighting_gen();

    // Lighting command advances lighting_gen & render_settings_gen without bumping geometry_gen.
    history
        .execute(
            &mut scene,
            Command::SetLightDirection {
                azimuth: 1.1,
                elevation: 0.7,
            },
        )
        .unwrap();
    assert!(scene.lighting_gen() > g_light_0);
    assert!(scene.render_settings_gen() > g_render_0);
    assert_eq!(scene.geometry_gen(), g_geom_0);
    assert_eq!(scene.transform_gen(), g_xform_0);

    // Creating a primitive mesh advances geometry_gen and caches local bounds.
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "BoundsCube".into(),
                kind: crate::mesh::PrimitiveKind::Cube,
                size: 2.0,
                material: c1,
            },
        )
        .unwrap();
    let mid = scene.selected_node.unwrap();
    assert!(scene.geometry_gen() > g_geom_0);
    let (bmin, bmax) = scene.lowpoly_meshes[&mid].bounds();
    assert!((bmin - glam::Vec3::new(-1.0, 0.0, -1.0)).length() < 1e-5);
    assert!((bmax - glam::Vec3::new(1.0, 2.0, 1.0)).length() < 1e-5);

    // Scaling mesh vertices invalidates cached_local_bounds cleanly.
    history
        .execute(
            &mut scene,
            Command::SetMeshVertex {
                node_id: mid,
                vertex_id: 0,
                position: glam::Vec3::new(-3.0, 0.0, -1.0),
            },
        )
        .unwrap();
    let (bmin2, _) = scene.lowpoly_meshes[&mid].bounds();
    assert!((bmin2.x - -3.0).abs() < 1e-5);

    // Transform & visibility commands advance transform_gen + render_settings_gen (for attached/grouped lights).
    let g_render_1 = scene.render_settings_gen();
    let g_xform_1 = scene.transform_gen();
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id: mid,
                transform: Transform {
                    translation: glam::Vec3::new(4.0, 0.0, 0.0),
                    rotation: Quat::IDENTITY,
                    scale: glam::Vec3::ONE,
                },
            },
        )
        .unwrap();
    assert!(scene.transform_gen() > g_xform_1);
    assert!(scene.render_settings_gen() > g_render_1);

    let g_render_2 = scene.render_settings_gen();
    history
        .execute(
            &mut scene,
            Command::SetNodeVisibility {
                node_id: mid,
                visible: false,
            },
        )
        .unwrap();
    assert!(scene.render_settings_gen() > g_render_2);

    // VoxelVolume incremental cached bounds on insert & boundary removal.
    let mut vol = VoxelVolume::new();
    assert_eq!(vol.bounds(), None);
    vol.set(VoxelCoord::new(-2, 1, 0), Some(c1));
    vol.set(VoxelCoord::new(5, 4, 3), Some(c1));
    assert_eq!(
        vol.bounds(),
        Some((VoxelCoord::new(-2, 1, 0), VoxelCoord::new(5, 4, 3)))
    );
    vol.set(VoxelCoord::new(5, 4, 3), None);
    assert_eq!(
        vol.bounds(),
        Some((VoxelCoord::new(-2, 1, 0), VoxelCoord::new(-2, 1, 0)))
    );
    vol.set(VoxelCoord::new(-2, 1, 0), None);
    assert_eq!(vol.bounds(), None);
}

#[test]
fn b4_environment_background_modes_and_sky_presets_undo_redo() {
    use crate::{EnvironmentSettings, HistoryStack, SkyPreset, ViewportBackgroundMode};

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();
    let initial = EnvironmentSettings::dark_studio();
    assert_eq!(scene.environment, initial);

    // Non-finite values in new B1 fields must be rejected without mutating scene or history.
    for invalid in [
        EnvironmentSettings {
            background_secondary_color: [f32::NAN, 0.1, 0.2],
            ..initial
        },
        EnvironmentSettings {
            sky_sun_glow: f32::INFINITY,
            ..initial
        },
        EnvironmentSettings {
            sky_horizon_color: [0.2, f32::NEG_INFINITY, 0.3],
            ..initial
        },
        EnvironmentSettings {
            sky_zenith_color: [0.2, 0.3, f32::NAN],
            ..initial
        },
    ] {
        assert_eq!(
            history.execute(&mut scene, Command::SetEnvironmentSettings(invalid)),
            Err(CoreError::OutOfBounds)
        );
        assert_eq!(scene.environment, initial);
        assert!(!history.can_undo());
    }

    // Build deterministic sequence covering Gradient, Checkerboard, all 6 SkyPresets, and clamping.
    let mut gradient = initial;
    gradient.background_mode = ViewportBackgroundMode::Gradient;
    gradient.background_color = [0.1, 0.2, 0.3];
    gradient.background_secondary_color = [0.4, 0.5, 0.6];

    let mut checker = EnvironmentSettings::neutral_gray();
    checker.background_mode = ViewportBackgroundMode::Checkerboard;
    checker.background_secondary_color = [0.6, 0.6, 0.65];

    let mut custom_sky = EnvironmentSettings::from_sky_preset(SkyPreset::Custom);
    custom_sky.sky_horizon_color = [0.9, 0.45, 0.2];
    custom_sky.sky_zenith_color = [0.08, 0.12, 0.35];
    custom_sky.sky_sun_glow = 1.6;

    // Out-of-range finite values are clamped deterministically by `validated()`.
    let mut unclamped_sky = custom_sky;
    unclamped_sky.sky_sun_glow = 9.0;
    unclamped_sky.background_secondary_color = [-0.5, 1.5, 0.5];
    let clamped_expected = unclamped_sky.validated().unwrap();
    assert!((clamped_expected.sky_sun_glow - 2.0).abs() < 1e-6);
    assert_eq!(clamped_expected.background_secondary_color, [0.0, 1.0, 0.5]);

    let sequence = vec![
        (gradient, gradient),
        (checker, checker),
        (
            EnvironmentSettings::from_sky_preset(SkyPreset::Morning),
            EnvironmentSettings::from_sky_preset(SkyPreset::Morning),
        ),
        (
            EnvironmentSettings::from_sky_preset(SkyPreset::Daylight),
            EnvironmentSettings::from_sky_preset(SkyPreset::Daylight),
        ),
        (
            EnvironmentSettings::from_sky_preset(SkyPreset::Afternoon),
            EnvironmentSettings::from_sky_preset(SkyPreset::Afternoon),
        ),
        (
            EnvironmentSettings::from_sky_preset(SkyPreset::Sunset),
            EnvironmentSettings::from_sky_preset(SkyPreset::Sunset),
        ),
        (
            EnvironmentSettings::from_sky_preset(SkyPreset::Night),
            EnvironmentSettings::from_sky_preset(SkyPreset::Night),
        ),
        (custom_sky, custom_sky),
        (unclamped_sky, clamped_expected),
    ];

    for (input, expected) in &sequence {
        history
            .execute(&mut scene, Command::SetEnvironmentSettings(*input))
            .unwrap();
        assert_eq!(scene.environment, *expected);
    }

    // Undo every step back to initial Dark Studio.
    for idx in (0..sequence.len()).rev() {
        history.undo(&mut scene).unwrap();
        let expected_prev = if idx == 0 {
            initial
        } else {
            sequence[idx - 1].1
        };
        assert_eq!(scene.environment, expected_prev);
    }
    assert!(!history.can_undo());

    // Redo every step forward again.
    for (_, expected) in &sequence {
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.environment, *expected);
    }
    assert!(!history.can_redo());
}

#[test]
fn c1a_ibl_and_hemisphere_environment_undo_redo() {
    use crate::{EnvironmentSettings, HistoryStack};

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();
    let initial = EnvironmentSettings::dark_studio();

    for bad in [
        EnvironmentSettings {
            ibl_intensity: f32::NAN,
            ..initial
        },
        EnvironmentSettings {
            ibl_rotation_deg: f32::INFINITY,
            ..initial
        },
        EnvironmentSettings {
            hemisphere_sky_color: [0.1, f32::NAN, 0.3],
            ..initial
        },
        EnvironmentSettings {
            hemisphere_ground_color: [0.1, 0.2, f32::NEG_INFINITY],
            ..initial
        },
        EnvironmentSettings {
            hemisphere_intensity: f32::NAN,
            ..initial
        },
    ] {
        assert_eq!(
            history.execute(&mut scene, Command::SetEnvironmentSettings(bad)),
            Err(CoreError::OutOfBounds)
        );
        assert_eq!(scene.environment, initial);
        assert!(!history.can_undo());
    }

    let custom_ibl = EnvironmentSettings {
        ibl_enabled: true,
        ibl_intensity: 1.8,
        ibl_rotation_deg: 135.0,
        hemisphere_sky_color: [0.9, 0.6, 0.3],
        hemisphere_ground_color: [0.2, 0.35, 0.5],
        hemisphere_intensity: 1.4,
        ..initial
    };
    history
        .execute(&mut scene, Command::SetEnvironmentSettings(custom_ibl))
        .unwrap();
    assert_eq!(scene.environment, custom_ibl);

    let disabled_ibl = EnvironmentSettings {
        ibl_enabled: false,
        ibl_intensity: 5.0,
        ibl_rotation_deg: 450.0,
        hemisphere_intensity: 4.5,
        ..custom_ibl
    };
    history
        .execute(&mut scene, Command::SetEnvironmentSettings(disabled_ibl))
        .unwrap();
    assert!(!scene.environment.ibl_enabled);
    assert!((scene.environment.ibl_intensity - 3.0).abs() < 1e-6);
    assert!((scene.environment.ibl_rotation_deg - 360.0).abs() < 1e-6);
    assert!((scene.environment.hemisphere_intensity - 3.0).abs() < 1e-6);

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.environment, custom_ibl);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.environment, initial);
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.environment, custom_ibl);
}

#[test]
fn c1b_scene_light_commands_lifecycle_undo_redo_and_limits() {
    use crate::scene::{SceneLight, SceneLightKind, MAX_SCENE_LIGHT_NODES};

    let mut scene = SceneState::default();
    let mut history = crate::HistoryStack::default();

    // Non-finite light or transform must fail closed with zero state mutation.
    assert_eq!(
        history.execute(
            &mut scene,
            Command::AddLightNode {
                name: "Bad".into(),
                light: SceneLight {
                    intensity: f32::NAN,
                    ..SceneLight::default()
                },
                transform: Transform::default(),
                parent: None,
            },
        ),
        Err(CoreError::OutOfBounds)
    );
    assert!(scene.nodes.is_empty());
    assert!(scene.scene_lights.is_empty());

    // Add a Spot light and verify validation + node creation.
    let spot = SceneLight {
        kind: SceneLightKind::Spot,
        color: [1.0, 0.85, 0.6],
        intensity: 6.0,
        range: 18.0,
        inner_cone_deg: 25.0,
        outer_cone_deg: 40.0,
        enabled: true,
    };
    history
        .execute(
            &mut scene,
            Command::AddLightNode {
                name: "Lantern Spot".into(),
                light: spot,
                transform: Transform {
                    translation: glam::Vec3::new(1.0, 3.0, 2.0),
                    ..Transform::default()
                },
                parent: None,
            },
        )
        .unwrap();
    let light_id = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&light_id].kind, NodeKind::Light);
    assert_eq!(scene.scene_lights[&light_id], spot);

    // Update light -> Undo -> Redo.
    let updated = SceneLight {
        kind: SceneLightKind::Rim,
        color: [0.3, 0.6, 1.0],
        intensity: 2.5,
        enabled: false,
        ..spot
    };
    history
        .execute(
            &mut scene,
            Command::UpdateLightNode {
                node_id: light_id,
                light: updated,
            },
        )
        .unwrap();
    assert_eq!(scene.scene_lights[&light_id], updated);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.scene_lights[&light_id], spot);
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.scene_lights[&light_id], updated);

    // Duplicate light node preserves SceneLight payload.
    history
        .execute(
            &mut scene,
            Command::DuplicateNode {
                node_id: light_id,
                name: Some("Lantern Rim Copy".into()),
            },
        )
        .unwrap();
    let copy_id = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&copy_id].kind, NodeKind::Light);
    assert_eq!(scene.scene_lights[&copy_id], updated);

    // Delete light node -> Undo restores both SceneNode and SceneLight payload.
    history
        .execute(&mut scene, Command::DeleteNode(light_id))
        .unwrap();
    assert!(!scene.nodes.contains_key(&light_id));
    assert!(!scene.scene_lights.contains_key(&light_id));
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.contains_key(&light_id));
    assert_eq!(scene.scene_lights[&light_id], updated);

    // UpdateLightNode on non-light node fails with LightNotFound.
    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "Folder".into(),
                transform: Transform::default(),
                parent: None,
            },
        )
        .unwrap();
    let group_id = scene.selected_node.unwrap();
    assert_eq!(
        history.execute(
            &mut scene,
            Command::UpdateLightNode {
                node_id: group_id,
                light: SceneLight::default(),
            },
        ),
        Err(CoreError::LightNotFound(group_id))
    );

    // Fill up to MAX_SCENE_LIGHT_NODES and verify cap enforcement.
    while scene.scene_lights.len() < MAX_SCENE_LIGHT_NODES {
        let idx = scene.scene_lights.len() + 1;
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: format!("L{idx}"),
                    light: SceneLight::default(),
                    transform: Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
    }
    assert_eq!(scene.scene_lights.len(), MAX_SCENE_LIGHT_NODES);
    assert_eq!(
        history.execute(
            &mut scene,
            Command::AddLightNode {
                name: "Overflow".into(),
                light: SceneLight::default(),
                transform: Transform::default(),
                parent: None,
            },
        ),
        Err(CoreError::OutOfBounds)
    );
}

#[test]
fn c2c_post_process_grading_vignette_dof_validation_serde_and_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    // Non-finite inputs must be rejected cleanly with CoreError::OutOfBounds.
    for bad in [
        crate::PostProcessSettings {
            contrast: f32::NAN,
            ..Default::default()
        },
        crate::PostProcessSettings {
            saturation: f32::INFINITY,
            ..Default::default()
        },
        crate::PostProcessSettings {
            shadow_tint: [1.0, f32::NAN, 1.0],
            ..Default::default()
        },
        crate::PostProcessSettings {
            highlight_tint: [f32::NEG_INFINITY, 1.0, 1.0],
            ..Default::default()
        },
        crate::PostProcessSettings {
            vignette_strength: f32::NAN,
            ..Default::default()
        },
        crate::PostProcessSettings {
            dof_focus_distance: f32::INFINITY,
            ..Default::default()
        },
        crate::PostProcessSettings {
            dof_aperture: f32::NAN,
            ..Default::default()
        },
    ] {
        assert_eq!(
            history.execute(&mut scene, Command::SetPostProcess(bad)),
            Err(CoreError::OutOfBounds)
        );
    }

    // Out-of-range finite values clamp safely into documented rendering bounds.
    let clamped = crate::PostProcessSettings {
        contrast: 5.0,
        saturation: -1.0,
        shadow_tint: [-0.2, 0.5, 1.8],
        highlight_tint: [2.0, -0.5, 0.9],
        vignette_strength: 2.5,
        dof_enabled: true,
        dof_focus_distance: 0.001,
        dof_aperture: 4.0,
        ..Default::default()
    };
    let g_before = scene.render_settings_gen();
    history
        .execute(&mut scene, Command::SetPostProcess(clamped))
        .unwrap();
    assert!(scene.render_settings_gen() > g_before);
    assert!((scene.post_process.contrast - 2.0).abs() < 1e-6);
    assert!((scene.post_process.saturation - 0.0).abs() < 1e-6);
    assert_eq!(scene.post_process.shadow_tint, [0.0, 0.5, 1.0]);
    assert_eq!(scene.post_process.highlight_tint, [1.0, 0.0, 0.9]);
    assert!((scene.post_process.vignette_strength - 1.0).abs() < 1e-6);
    assert!(scene.post_process.dof_enabled);
    assert!((scene.post_process.dof_focus_distance - 0.1).abs() < 1e-6);
    assert!((scene.post_process.dof_aperture - 1.0).abs() < 1e-6);

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.post_process, crate::PostProcessSettings::default());
    history.redo(&mut scene).unwrap();
    assert!(scene.post_process.dof_enabled);
}

#[test]
fn c2d_environment_reflection_probe_and_planar_validation_and_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    for bad in [
        crate::EnvironmentSettings {
            reflection_probe_intensity: f32::NAN,
            ..Default::default()
        },
        crate::EnvironmentSettings {
            planar_reflection_height: f32::INFINITY,
            ..Default::default()
        },
        crate::EnvironmentSettings {
            planar_reflection_intensity: f32::NEG_INFINITY,
            ..Default::default()
        },
        crate::EnvironmentSettings {
            planar_reflection_roughness_cutoff: f32::NAN,
            ..Default::default()
        },
    ] {
        assert_eq!(
            history.execute(&mut scene, Command::SetEnvironmentSettings(bad)),
            Err(CoreError::OutOfBounds)
        );
    }

    let clamped = crate::EnvironmentSettings {
        reflection_probe_enabled: false,
        reflection_probe_intensity: 9.0,
        planar_reflection_enabled: true,
        planar_reflection_height: 5000.0,
        planar_reflection_intensity: -1.0,
        planar_reflection_roughness_cutoff: 0.001,
        ..Default::default()
    };
    let g_before = scene.render_settings_gen();
    history
        .execute(&mut scene, Command::SetEnvironmentSettings(clamped))
        .unwrap();
    assert!(scene.render_settings_gen() > g_before);
    assert!(!scene.environment.reflection_probe_enabled);
    assert!((scene.environment.reflection_probe_intensity - 3.0).abs() < 1e-6);
    assert!(scene.environment.planar_reflection_enabled);
    assert!((scene.environment.planar_reflection_height - 1000.0).abs() < 1e-6);
    assert!((scene.environment.planar_reflection_intensity - 0.0).abs() < 1e-6);
    assert!((scene.environment.planar_reflection_roughness_cutoff - 0.05).abs() < 1e-6);

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.environment, crate::EnvironmentSettings::default());
    history.redo(&mut scene).unwrap();
    assert!(scene.environment.planar_reflection_enabled);
}

#[test]
fn c2e_add_update_duplicate_delete_decal_node_undo_redo_and_cap() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();
    assert!(scene.decals.is_empty());

    let crack = crate::DecalNode {
        box_extents: [0.8, 0.6, 0.25],
        preset: crate::DecalPreset::Crack,
        texture_id: Some("wall_crack_01".into()),
        color: [0.1, 0.09, 0.08],
        opacity: 0.9,
        blend_mode: crate::DecalBlendMode::Alpha,
        normal_fade: 0.2,
        seed: 13,
        enabled: true,
        ..crate::DecalNode::default()
    };
    let g_before = scene.render_settings_gen();
    history
        .execute(
            &mut scene,
            Command::AddDecalNode {
                name: "WallCrack".into(),
                decal: crack.clone(),
                transform: Transform {
                    translation: glam::Vec3::new(0.0, 1.5, 0.5),
                    rotation: crate::quat_from_decal_normal(glam::Vec3::Z).unwrap(),
                    scale: glam::Vec3::ONE,
                },
                parent: None,
            },
        )
        .unwrap();
    assert!(scene.render_settings_gen() > g_before);
    let decal_id = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&decal_id].kind, NodeKind::Decal);
    assert_eq!(scene.decals[&decal_id], crack);
    assert!(scene.has_authored_content());
    let (bmin, bmax) = scene
        .node_world_bounds(decal_id)
        .expect("decal must report world bounds");
    assert!((bmin.x - (-0.8)).abs() < 1e-4 && (bmax.x - 0.8).abs() < 1e-4);

    // UpdateDecalNode + Undo/Redo roundtrip.
    let moss = crate::DecalNode::default_for_preset(crate::DecalPreset::Moss);
    history
        .execute(
            &mut scene,
            Command::UpdateDecalNode {
                node_id: decal_id,
                decal: moss.clone(),
            },
        )
        .unwrap();
    assert_eq!(scene.decals[&decal_id], moss);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.decals[&decal_id], crack);
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.decals[&decal_id], moss);

    // DuplicateNode preserves decal payload.
    history
        .execute(
            &mut scene,
            Command::DuplicateNode {
                node_id: decal_id,
                name: Some("MossCopy".into()),
            },
        )
        .unwrap();
    let copy_id = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&copy_id].kind, NodeKind::Decal);
    assert_eq!(scene.decals[&copy_id], moss);

    // DeleteNode + Undo restores decal payload cleanly.
    history
        .execute(&mut scene, Command::DeleteNode(decal_id))
        .unwrap();
    assert!(!scene.decals.contains_key(&decal_id));
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.decals[&decal_id], moss);

    // Enforce MAX_SCENE_DECAL_NODES cap cleanly.
    while scene.decals.len() < crate::MAX_SCENE_DECAL_NODES {
        let idx = scene.decals.len() + 1;
        Command::AddDecalNode {
            name: format!("Decal_{idx}"),
            decal: crate::DecalNode::default(),
            transform: Transform::default(),
            parent: None,
        }
        .apply(&mut scene)
        .unwrap();
    }
    assert_eq!(scene.decals.len(), crate::MAX_SCENE_DECAL_NODES);
    assert_eq!(
        Command::AddDecalNode {
            name: "OverflowDecal".into(),
            decal: crate::DecalNode::default(),
            transform: Transform::default(),
            parent: None,
        }
        .apply(&mut scene),
        Err(CoreError::OutOfBounds)
    );
}

#[test]
fn so1_import_module_group_enforces_strict_main_child_object_hierarchy_and_undo_redo() {
    use crate::mesh::{ops as mesh_ops, PrimitiveKind};
    use crate::scene::{GroupPath, GroupTypeFile, PrefabSubtreeNode};

    let make_mesh_node =
        |local_id: u64, name: &str, parent_local_id: Option<u64>| PrefabSubtreeNode {
            local_id,
            name: name.to_string(),
            kind: NodeKind::LowPolyMesh,
            visible: true,
            parent_local_id,
            transform: Transform::default(),
            lowpoly_mesh: Some(mesh_ops::create_primitive(
                PrimitiveKind::Cube,
                1.0,
                PaletteIndex::DEFAULT_ACTIVE,
            )),
            voxel_volume: None,
            pixel_canvas: None,
            material_override: None,
            extras: None,
            collision_hull: None,
            mesh_instances: None,
            scene_light: None,
            decal: None,
        };
    let make_group_node = |local_id: u64, name: &str| PrefabSubtreeNode {
        local_id,
        name: name.to_string(),
        kind: NodeKind::Group,
        visible: true,
        parent_local_id: None,
        transform: Transform::default(),
        lowpoly_mesh: None,
        voxel_volume: None,
        pixel_canvas: None,
        material_override: None,
        extras: None,
        collision_hull: None,
        mesh_instances: None,
        scene_light: None,
        decal: None,
    };

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();

    // 1. Reject depth-2 studio Main Group target directly (objects cannot live directly under MainGroup).
    let depth2_err = history
        .execute(
            &mut scene,
            Command::ImportModuleGroup {
                group_path: GroupPath::studio_group("showroom").unwrap(),
                type_file: GroupTypeFile::LowPoly,
                nodes: vec![
                    make_group_node(1, "Showroom"),
                    make_mesh_node(2, "Floor", Some(1)),
                ],
                palette_entries: Vec::new(),
                root_parent: None,
                root_transform: None,
                rig: None,
                replace_existing_rig: false,
                render_ref_template: None,
                create_main_group: None,
            },
        )
        .unwrap_err();
    assert!(matches!(depth2_err, CoreError::InvalidGroupPath(_)));

    // 2. Reject depth-4 studio nested child-of-child target.
    let depth4_err = history
        .execute(
            &mut scene,
            Command::ImportModuleGroup {
                group_path: GroupPath::new("group-scenes/showroom/car/wheel").unwrap(),
                type_file: GroupTypeFile::LowPoly,
                nodes: vec![
                    make_group_node(1, "Wheel"),
                    make_mesh_node(2, "Rim", Some(1)),
                ],
                palette_entries: Vec::new(),
                root_parent: None,
                root_transform: None,
                rig: None,
                replace_existing_rig: false,
                render_ref_template: None,
                create_main_group: None,
            },
        )
        .unwrap_err();
    assert!(matches!(depth4_err, CoreError::InvalidGroupPath(_)));

    // 3. Reject unwrapped non-Group object root in studio mode.
    let unwrapped_err = history
        .execute(
            &mut scene,
            Command::ImportModuleGroup {
                group_path: GroupPath::new("group-scenes/showroom/car").unwrap(),
                type_file: GroupTypeFile::LowPoly,
                nodes: vec![make_mesh_node(1, "Body", None)],
                palette_entries: Vec::new(),
                root_parent: None,
                root_transform: None,
                rig: None,
                replace_existing_rig: false,
                render_ref_template: None,
                create_main_group: Some("Showroom".into()),
            },
        )
        .unwrap_err();
    assert!(matches!(unwrapped_err, CoreError::InvalidGroupPath(_)));

    // 4. Opsi 1: Atomically create MainGroup -> ChildGroup -> Object with Undo/Redo!
    let main_gp = GroupPath::studio_group("showroom").unwrap();
    let child_gp = main_gp.join("car").unwrap();
    history
        .execute(
            &mut scene,
            Command::ImportModuleGroup {
                group_path: child_gp.clone(),
                type_file: GroupTypeFile::MidPoly,
                nodes: vec![
                    make_group_node(1, "Car"),
                    make_mesh_node(2, "Chassis", Some(1)),
                ],
                palette_entries: Vec::new(),
                root_parent: None,
                root_transform: Some(Transform {
                    translation: glam::Vec3::new(3.0, 0.0, 0.0),
                    ..Transform::default()
                }),
                rig: None,
                replace_existing_rig: false,
                render_ref_template: None,
                create_main_group: Some("Showroom".into()),
            },
        )
        .unwrap();

    assert!(scene.render_refs.contains_key(&main_gp));
    assert!(scene.render_refs.contains_key(&child_gp));
    let main_id = scene.render_refs[&main_gp].root_node_id.unwrap();
    let child_id = scene.render_refs[&child_gp].root_node_id.unwrap();
    assert_eq!(scene.nodes[&main_id].kind, NodeKind::Group);
    assert_eq!(scene.nodes[&main_id].parent, None);
    assert_eq!(
        scene.nodes[&main_id].transform.translation,
        glam::Vec3::new(3.0, 0.0, 0.0)
    );
    assert_eq!(scene.render_refs[&main_gp].member_node_ids.len(), 1);
    assert_eq!(scene.nodes[&child_id].kind, NodeKind::Group);
    assert_eq!(scene.nodes[&child_id].parent, Some(main_id));
    assert_eq!(
        scene.nodes[&child_id].transform.translation,
        glam::Vec3::ZERO
    );
    let mesh_id = scene
        .nodes
        .iter()
        .find_map(|(&id, n)| (n.kind == NodeKind::LowPolyMesh).then_some(id))
        .unwrap();
    assert_eq!(scene.nodes[&mesh_id].parent, Some(child_id));

    // Undo removes both MainGroup & ChildGroup and all nodes cleanly.
    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.is_empty());
    assert!(scene.render_refs.is_empty());
    history.redo(&mut scene).unwrap();
    assert!(scene.render_refs.contains_key(&main_gp));
    assert!(scene.render_refs.contains_key(&child_gp));

    // 5. Opsi 2: Add a second ChildGroup beneath existing MainGroup.
    let main_id = scene.render_refs[&main_gp].root_node_id.unwrap();
    let child2_gp = main_gp.join("prop").unwrap();
    history
        .execute(
            &mut scene,
            Command::ImportModuleGroup {
                group_path: child2_gp.clone(),
                type_file: GroupTypeFile::LowPoly,
                nodes: vec![
                    make_group_node(1, "Prop"),
                    make_mesh_node(2, "Cone", Some(1)),
                ],
                palette_entries: Vec::new(),
                root_parent: Some(main_id),
                root_transform: Some(Transform {
                    translation: glam::Vec3::new(1.0, 0.0, 0.0),
                    ..Transform::default()
                }),
                rig: None,
                replace_existing_rig: false,
                render_ref_template: None,
                create_main_group: None,
            },
        )
        .unwrap();
    let child2_id = scene.render_refs[&child2_gp].root_node_id.unwrap();
    assert_eq!(scene.nodes[&child2_id].parent, Some(main_id));
    assert_eq!(
        scene.nodes[&child2_id].transform.translation,
        glam::Vec3::new(1.0, 0.0, 0.0)
    );

    // Undo removes only child2 while keeping MainGroup intact.
    history.undo(&mut scene).unwrap();
    assert!(scene.render_refs.contains_key(&main_gp));
    assert!(!scene.render_refs.contains_key(&child2_gp));

    // 6. Standalone `group-scene` remains free (ungrouped mesh at root allowed).
    let mut standalone = SceneState::new();
    Command::ImportModuleGroup {
        group_path: GroupPath::single_asset_root(),
        type_file: GroupTypeFile::LowPoly,
        nodes: vec![make_mesh_node(1, "LooseCube", None)],
        palette_entries: Vec::new(),
        root_parent: None,
        root_transform: None,
        rig: None,
        replace_existing_rig: false,
        render_ref_template: None,
        create_main_group: None,
    }
    .apply(&mut standalone)
    .unwrap();
    assert_eq!(standalone.nodes.len(), 1);
    assert_eq!(
        standalone.nodes.values().next().unwrap().kind,
        NodeKind::LowPolyMesh
    );
    assert_eq!(standalone.nodes.values().next().unwrap().parent, None);
}

#[test]
fn ar3_3_decal_texture_command_resolve_and_undo_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();
    let albedo = crate::MeshTexture {
        width: 2,
        height: 2,
        rgba: vec![
            255, 64, 32, 255, 255, 64, 32, 255, 255, 64, 32, 255, 255, 64, 32, 255,
        ],
    };
    let normal = crate::MeshTexture {
        width: 2,
        height: 2,
        rgba: vec![
            200, 128, 220, 255, 200, 128, 220, 255, 200, 128, 220, 255, 200, 128, 220, 255,
        ],
    };
    history
        .execute(
            &mut scene,
            Command::SetDecalTexture {
                texture_id: "brick_graffiti".into(),
                texture: Some(albedo.clone()),
                normal_map: Some(normal.clone()),
            },
        )
        .unwrap();
    let decal = crate::DecalNode {
        preset: crate::DecalPreset::Custom,
        texture_id: Some("brick_graffiti".into()),
        normal_strength: 1.4,
        ..crate::DecalNode::default()
    };
    let (res_a, res_n) = scene.resolve_decal_textures(&decal);
    assert_eq!(res_a, Some(&albedo));
    assert_eq!(res_n, Some(&normal));

    // Inline override wins over shared registry.
    let inline_albedo = crate::MeshTexture {
        width: 1,
        height: 1,
        rgba: vec![10, 240, 20, 255],
    };
    let inline_decal = crate::DecalNode {
        custom_texture: Some(inline_albedo.clone()),
        ..decal.clone()
    };
    let (res_a2, res_n2) = scene.resolve_decal_textures(&inline_decal);
    assert_eq!(res_a2, Some(&inline_albedo));
    assert_eq!(res_n2, Some(&normal));

    // Undo clears registered decal texture; redo restores it.
    history.undo(&mut scene).unwrap();
    assert!(scene.resolve_decal_textures(&decal).0.is_none());
    history.redo(&mut scene).unwrap();
    assert_eq!(scene.resolve_decal_textures(&decal).0, Some(&albedo));

    // Invalid empty / control-char texture_id rejected.
    assert!(history
        .execute(
            &mut scene,
            Command::SetDecalTexture {
                texture_id: "   ".into(),
                texture: None,
                normal_map: None,
            },
        )
        .is_err());
}

#[test]
fn arp4_move_mesh_modifier_single_delta_undo_redo_diff_and_bounds() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "ModCube".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();

    // Empty stack rejects any move.
    assert!(matches!(
        Command::MoveMeshModifier {
            node_id,
            from_index: 0,
            to_index: 0,
        }
        .apply(&mut scene),
        Err(CoreError::OutOfBounds)
    ));
    // Missing node rejects with LowPolyMeshNotFound.
    assert!(matches!(
        Command::MoveMeshModifier {
            node_id: NodeId(999_999),
            from_index: 0,
            to_index: 0,
        }
        .apply(&mut scene),
        Err(CoreError::LowPolyMeshNotFound(NodeId(999_999)))
    ));

    let m_mirror = crate::mesh::MeshModifier::Mirror {
        axis: 0,
        enabled: true,
    };
    let m_bevel = crate::mesh::MeshModifier::Bevel {
        width: 0.1,
        enabled: true,
    };
    let m_solidify = crate::mesh::MeshModifier::Solidify {
        thickness: 0.05,
        enabled: true,
    };
    for modifier in [m_mirror.clone(), m_bevel.clone(), m_solidify.clone()] {
        history
            .execute(&mut scene, Command::AddMeshModifier { node_id, modifier })
            .unwrap();
    }

    // Direct apply returns a single native UndoDelta::MoveMeshModifier (no Transaction).
    let ver_before = scene.lowpoly_meshes[&node_id].version();
    let geom_before = scene.geometry_gen();
    let delta = Command::MoveMeshModifier {
        node_id,
        from_index: 0,
        to_index: 2,
    }
    .apply(&mut scene)
    .unwrap();
    assert_eq!(
        delta,
        UndoDelta::MoveMeshModifier {
            node_id,
            from_index: 2,
            to_index: 0,
        }
    );
    assert_eq!(
        crate::command::estimate_undo_delta_bytes(&delta),
        std::mem::size_of::<UndoDelta>()
    );
    assert_eq!(
        scene.lowpoly_meshes[&node_id].modifiers,
        vec![m_bevel.clone(), m_solidify.clone(), m_mirror.clone()]
    );
    assert_eq!(scene.lowpoly_meshes[&node_id].version(), ver_before + 1);
    assert_eq!(scene.geometry_gen(), geom_before + 1);

    // Revert restores exact original order and advances mesh version & geometry_gen by 1.
    let ver_after_apply = scene.lowpoly_meshes[&node_id].version();
    let geom_after_apply = scene.geometry_gen();
    delta.revert(&mut scene).unwrap();
    assert_eq!(
        scene.lowpoly_meshes[&node_id].modifiers,
        vec![m_mirror.clone(), m_bevel.clone(), m_solidify.clone()]
    );
    assert_eq!(
        scene.lowpoly_meshes[&node_id].version(),
        ver_after_apply + 1
    );
    assert_eq!(scene.geometry_gen(), geom_after_apply + 1);

    // HistoryStack execute + scene_diff + undo + redo roundtrip (backward move 2 -> 0).
    let snap_before = crate::command::SceneDiffSnapshot::capture(&scene);
    history
        .execute(
            &mut scene,
            Command::MoveMeshModifier {
                node_id,
                from_index: 2,
                to_index: 0,
            },
        )
        .unwrap();
    assert_eq!(
        scene.lowpoly_meshes[&node_id].modifiers,
        vec![m_solidify.clone(), m_mirror.clone(), m_bevel.clone()]
    );
    let snap_after = crate::command::SceneDiffSnapshot::capture(&scene);
    let diff = crate::command::compute_scene_diff(&snap_before, &snap_after);
    assert!(
        diff.modified
            .iter()
            .any(|m| m.id == node_id && m.changes.iter().any(|c| c == "material_or_mesh")),
        "scene_diff must detect modifier reorder"
    );

    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.lowpoly_meshes[&node_id].modifiers,
        vec![m_mirror.clone(), m_bevel.clone(), m_solidify.clone()]
    );
    history.redo(&mut scene).unwrap();
    assert_eq!(
        scene.lowpoly_meshes[&node_id].modifiers,
        vec![m_solidify.clone(), m_mirror.clone(), m_bevel.clone()]
    );

    // No-op in-bounds move (from == to) succeeds, avoids Arc clone, and keeps version/gen steady.
    let shared_before = std::sync::Arc::clone(&scene.lowpoly_meshes[&node_id]);
    let ver_noop = shared_before.version();
    let geom_noop = scene.geometry_gen();
    history
        .execute(
            &mut scene,
            Command::MoveMeshModifier {
                node_id,
                from_index: 1,
                to_index: 1,
            },
        )
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &shared_before,
        &scene.lowpoly_meshes[&node_id]
    ));
    assert_eq!(scene.lowpoly_meshes[&node_id].version(), ver_noop);
    assert_eq!(scene.geometry_gen(), geom_noop);
    assert_eq!(
        scene.lowpoly_meshes[&node_id].modifiers,
        vec![m_solidify.clone(), m_mirror.clone(), m_bevel.clone()]
    );

    // Out-of-bounds indices rejected cleanly.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::MoveMeshModifier {
                node_id,
                from_index: 0,
                to_index: 3,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::MoveMeshModifier {
                node_id,
                from_index: 3,
                to_index: 0,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    // View Renderer read-only lock rejects MoveMeshModifier apply & revert.
    scene.view_renderer.active = true;
    assert!(matches!(
        Command::MoveMeshModifier {
            node_id,
            from_index: 0,
            to_index: 1,
        }
        .apply(&mut scene),
        Err(CoreError::ViewRendererReadOnly)
    ));
    assert!(matches!(
        delta.revert(&mut scene),
        Err(CoreError::ViewRendererReadOnly)
    ));
}

#[test]
fn pt1_project_and_studio_group_init_helpers_produce_valid_scenes() {
    use crate::command::bus::{
        build_standalone_project_init_command, build_studio_group_init_commands,
        build_studio_project_init_command,
    };
    use crate::scene::{GroupPath, GroupTypeFile, StudioRenderConfig};
    use crate::HistoryStack;

    // Standalone init with explicit MidPoly tier.
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let cmd = build_standalone_project_init_command(AppMode::LowPoly, Some(GroupTypeFile::MidPoly))
        .unwrap();
    history.execute(&mut scene, cmd).unwrap();
    assert_eq!(scene.active_mode, AppMode::LowPoly);
    assert!(!scene.is_studio_workspace());
    assert_eq!(
        scene.standalone_asset_type_file_lock(),
        Some(GroupTypeFile::MidPoly)
    );

    // Incompatible mode/type_file rejected before command execution.
    assert!(
        build_standalone_project_init_command(AppMode::Pixel, Some(GroupTypeFile::LowPoly))
            .is_err()
    );

    // Studio workspace + MainGroup -> ChildGroup init.
    let mut studio_scene = SceneState::new();
    let mut studio_history = HistoryStack::new();
    studio_history
        .execute(
            &mut studio_scene,
            build_studio_project_init_command(AppMode::LowPoly),
        )
        .unwrap();
    assert!(studio_scene.is_studio_workspace());
    assert_eq!(
        studio_scene.studio_render_config,
        StudioRenderConfig::studio_default()
    );

    let group_cmds =
        build_studio_group_init_commands("zone_a", Some("hero"), GroupTypeFile::LowMidPoly)
            .unwrap();
    studio_history
        .execute(&mut studio_scene, Command::Transaction(group_cmds))
        .unwrap();
    let main_gp = GroupPath::studio_group("zone_a").unwrap();
    let child_gp = main_gp.join("hero").unwrap();
    assert_eq!(
        studio_scene.render_refs[&main_gp].type_file,
        GroupTypeFile::LowMidPoly
    );
    assert_eq!(
        studio_scene.render_refs[&child_gp].type_file,
        GroupTypeFile::LowMidPoly
    );
}

#[test]
fn dp4_rv01_voxel_defaults_to_rigid_segment_binding_and_opt_in_smooth() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    history
        .execute(
            &mut scene,
            Command::CreateVoxelVolume {
                name: "VoxHero".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::FillVoxelBox {
                node_id: vox_id,
                min: VoxelCoord::new(0, 0, 0),
                max: VoxelCoord::new(2, 4, 2),
                color: Some(PaletteIndex::new(1).unwrap()),
                hollow: false,
            },
        )
        .unwrap();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();

    // Unbound VoxelVolume is NOT smooth-skinned by default (`RV-01`).
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node_in_scene(&scene, vox_id));

    // Rigid segment binding activates skinning cleanly (1-bone rigid weight = 1.0).
    let root_bone = scene.character_rig.as_ref().unwrap().bones[0].id;
    history
        .execute(
            &mut scene,
            Command::BindNodeToBone {
                node_id: vox_id,
                bone_id: Some(root_bone),
            },
        )
        .unwrap();
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node_in_scene(&scene, vox_id));

    // Unbinding returns it to static unless explicitly opted into smooth voxel skinning.
    history
        .execute(
            &mut scene,
            Command::BindNodeToBone {
                node_id: vox_id,
                bone_id: None,
            },
        )
        .unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node_in_scene(&scene, vox_id));

    // Explicit opt-in smooth skinning + Undo/Redo.
    history
        .execute(
            &mut scene,
            Command::SetNodeRigSkinned {
                node_id: vox_id,
                skinned: true,
            },
        )
        .unwrap();
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .is_voxel_smooth_skinned(vox_id));
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node_in_scene(&scene, vox_id));

    history.undo(&mut scene).unwrap();
    assert!(!scene
        .character_rig
        .as_ref()
        .unwrap()
        .is_voxel_smooth_skinned(vox_id));
    history.redo(&mut scene).unwrap();
    assert!(scene
        .character_rig
        .as_ref()
        .unwrap()
        .is_voxel_smooth_skinned(vox_id));
}

#[test]
fn dp4_rv02_split_voxel_by_rig_and_flipbook_commands_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    history
        .execute(
            &mut scene,
            Command::CreateVoxelVolume {
                name: "BlockMan".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::FillVoxelBox {
                node_id: vox_id,
                min: VoxelCoord::new(-2, 0, -1),
                max: VoxelCoord::new(2, 16, 1),
                color: Some(PaletteIndex::new(2).unwrap()),
                hollow: false,
            },
        )
        .unwrap();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();

    let head_bone = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .find(|b| b.name == "Head")
        .unwrap()
        .id;
    let initial_node_count = scene.nodes.len();
    history
        .execute(
            &mut scene,
            Command::SplitVoxelVolumeByRig {
                node_id: vox_id,
                regions: vec![crate::voxel::VoxelBoneRegion {
                    bone_id: head_bone,
                    min: VoxelCoord::new(-2, 14, -1),
                    max: VoxelCoord::new(2, 16, 1),
                }],
                hide_source: true,
            },
        )
        .unwrap();

    assert!(scene.nodes.len() > initial_node_count);
    assert!(!scene.nodes[&vox_id].visible);
    let rig = scene.character_rig.as_ref().unwrap();
    assert!(rig.bindings.iter().any(|b| b.bone_id == head_bone));

    // Undo restores original visibility, removes split parts, and restores rig bindings.
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes.len(), initial_node_count);
    assert!(scene.nodes[&vox_id].visible);
    assert!(scene.character_rig.as_ref().unwrap().bindings.is_empty());

    // Voxel Flipbook add/switch/fps/remove + Undo/Redo.
    let orig_count = scene.voxel_volumes[&vox_id].voxel_count();
    history
        .execute(
            &mut scene,
            Command::AddVoxelFlipbookFrame {
                node_id: vox_id,
                name: Some("PoseB".into()),
                duplicate_current: false,
            },
        )
        .unwrap();
    assert_eq!(scene.voxel_flipbooks[&vox_id].frames.len(), 2);
    assert_eq!(scene.voxel_flipbooks[&vox_id].active_frame, 1);
    assert_eq!(scene.voxel_volumes[&vox_id].voxel_count(), 0);

    history
        .execute(
            &mut scene,
            Command::SetVoxels {
                node_id: vox_id,
                edits: vec![VoxelEdit {
                    coord: VoxelCoord::new(0, 0, 0),
                    color: Some(PaletteIndex::new(3).unwrap()),
                }],
            },
        )
        .unwrap();
    assert_eq!(scene.voxel_volumes[&vox_id].voxel_count(), 1);

    history
        .execute(
            &mut scene,
            Command::SetVoxelFlipbookFrame {
                node_id: vox_id,
                frame_index: 0,
            },
        )
        .unwrap();
    assert_eq!(scene.voxel_volumes[&vox_id].voxel_count(), orig_count);

    history
        .execute(
            &mut scene,
            Command::SetVoxelFlipbookFrame {
                node_id: vox_id,
                frame_index: 1,
            },
        )
        .unwrap();
    assert_eq!(scene.voxel_volumes[&vox_id].voxel_count(), 1);

    history
        .execute(
            &mut scene,
            Command::SetVoxelFlipbookFps {
                node_id: vox_id,
                fps: 12.0,
                looping: false,
            },
        )
        .unwrap();
    assert_eq!(scene.voxel_flipbooks[&vox_id].fps, 12.0);
    assert!(!scene.voxel_flipbooks[&vox_id].looping);

    history
        .execute(
            &mut scene,
            Command::RemoveVoxelFlipbookFrame {
                node_id: vox_id,
                frame_index: 1,
            },
        )
        .unwrap();
    assert_eq!(scene.voxel_flipbooks[&vox_id].frames.len(), 1);
    assert_eq!(scene.voxel_volumes[&vox_id].voxel_count(), orig_count);

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.voxel_flipbooks[&vox_id].frames.len(), 2);
}

#[test]
fn dp4_rv04_poly_tier_capabilities_and_mesh_weight_utilities() {
    use crate::GroupTypeFile;

    assert_eq!(GroupTypeFile::Voxel.max_skin_influences(), 1);
    assert_eq!(GroupTypeFile::LowPoly.max_skin_influences(), 2);
    assert_eq!(GroupTypeFile::LowMidPoly.max_skin_influences(), 4);
    assert!(!GroupTypeFile::LowPoly.allows_advanced_weight_paint());
    assert!(GroupTypeFile::LowMidPoly.allows_advanced_weight_paint());
    assert!(!GroupTypeFile::LowPoly.allows_morph_targets());
    assert!(GroupTypeFile::MidPoly.allows_morph_targets());
    assert!(!GroupTypeFile::LowPoly.allows_cloth_bone_grid());
    assert!(GroupTypeFile::MidHighPoly.allows_cloth_bone_grid());
    assert!(!GroupTypeFile::LowPoly.allows_volumetric_sdf_remesh());
    assert!(GroupTypeFile::LowMidPoly.allows_volumetric_sdf_remesh());

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Cube".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let mesh_id = scene.selected_node.unwrap();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();

    // Paint a +X vertex with 3 bones, then test Normalize(2), Smooth, and MirrorX.
    let left_arm_idx = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .position(|b| b.name == "LeftArm")
        .unwrap() as u16;
    let right_arm_idx = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .position(|b| b.name == "RightArm")
        .unwrap() as u16;
    let pos_x_vert = scene.lowpoly_meshes[&mesh_id]
        .vertices
        .iter()
        .position(|v| v.x > 0.1)
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetMeshVertexWeights {
                node_id: mesh_id,
                vertex_ids: vec![pos_x_vert],
                joints: [left_arm_idx, 0, 1, 0],
                weights: [0.6, 0.25, 0.15, 0.0],
            },
        )
        .unwrap();

    history
        .execute(
            &mut scene,
            Command::ProcessMeshSkinWeights {
                node_id: mesh_id,
                op: crate::mesh::MeshWeightOp::Normalize { max_influences: 2 },
            },
        )
        .unwrap();
    let w_norm = scene.lowpoly_meshes[&mesh_id].skin_weights[&pos_x_vert];
    assert_eq!(w_norm.weights[2], 0.0);
    assert!((w_norm.weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);

    history
        .execute(
            &mut scene,
            Command::ProcessMeshSkinWeights {
                node_id: mesh_id,
                op: crate::mesh::MeshWeightOp::MirrorX {
                    left_to_right: true,
                },
            },
        )
        .unwrap();
    let mirrored_found = scene.lowpoly_meshes[&mesh_id]
        .skin_weights
        .iter()
        .any(|(&vi, sw)| {
            scene.lowpoly_meshes[&mesh_id].vertices[vi].x < -0.1 && sw.joints[0] == right_arm_idx
        });
    assert!(
        mirrored_found,
        "MirrorX must copy +X LeftArm weights to -X vertex with RightArm joint"
    );

    history
        .execute(
            &mut scene,
            Command::ProcessMeshSkinWeights {
                node_id: mesh_id,
                op: crate::mesh::MeshWeightOp::Smooth {
                    iterations: 1,
                    factor: 0.5,
                    max_influences: 4,
                },
            },
        )
        .unwrap();
    history.undo(&mut scene).unwrap();
}

#[test]
fn d04_grouptype_runtime_enforcement_morph_cloth_and_weights() {
    use crate::GroupTypeFile;

    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            crate::build_standalone_project_init_command(
                crate::scene::AppMode::LowPoly,
                Some(GroupTypeFile::LowPoly),
            )
            .unwrap(),
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "LpCube".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();

    // LowPoly rejects morph target commands at the command bus boundary.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::AddMorphDelta {
                node_id,
                name: "Smile".into(),
                vertex_ids: vec![0],
                delta: glam::Vec3::Y * 0.1,
            }
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::ClearMorphs {
                node_id,
                name: None,
            }
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetMorphTargetDeltas {
                node_id,
                name: "Smile".into(),
                position_deltas: vec![(0, glam::Vec3::Y * 0.1)],
                normal_deltas: Vec::new(),
                replace: true,
            }
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetMorphDefaultWeight {
                node_id,
                name: "Smile".into(),
                weight: 0.5,
            }
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));

    // LowPoly rejects dense Cloth Bone Grid.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::CreateBoneGrid {
                spec: crate::character::BoneGridSpec::default(),
                bind_node: Some(node_id),
            }
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));

    // LowPoly rejects >2 active bone weights, Smooth, MirrorX, and Normalize(>2),
    // while still permitting 2-bone hard skinning & Normalize(2).
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetMeshVertexWeights {
                node_id,
                vertex_ids: vec![0],
                joints: [0, 1, 2, 0],
                weights: [0.5, 0.3, 0.2, 0.0],
            }
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));
    history
        .execute(
            &mut scene,
            Command::SetMeshVertexWeights {
                node_id,
                vertex_ids: vec![0],
                joints: [0, 1, 0, 0],
                weights: [0.6, 0.4, 0.0, 0.0],
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::ProcessMeshSkinWeights {
                node_id,
                op: crate::mesh::MeshWeightOp::Normalize { max_influences: 2 },
            },
        )
        .unwrap();
    for bad_op in [
        crate::mesh::MeshWeightOp::Normalize { max_influences: 4 },
        crate::mesh::MeshWeightOp::Smooth {
            iterations: 1,
            factor: 0.5,
            max_influences: 2,
        },
        crate::mesh::MeshWeightOp::MirrorX {
            left_to_right: true,
        },
    ] {
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::ProcessMeshSkinWeights {
                    node_id,
                    op: bad_op,
                }
            ),
            Err(CoreError::GroupTypeMismatch { .. })
        ));
    }

    // Upgrading standalone tier to LowMidPoly unlocks all three capabilities.
    history
        .execute(
            &mut scene,
            Command::SetGroupTypeFile {
                group_path: crate::scene::GroupPath::single_asset_root(),
                type_file: GroupTypeFile::LowMidPoly,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::AddMorphDelta {
                node_id,
                name: "Smile".into(),
                vertex_ids: vec![0],
                delta: glam::Vec3::Y * 0.1,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateBoneGrid {
                spec: crate::character::BoneGridSpec::default(),
                bind_node: Some(node_id),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::ProcessMeshSkinWeights {
                node_id,
                op: crate::mesh::MeshWeightOp::Smooth {
                    iterations: 1,
                    factor: 0.5,
                    max_influences: 4,
                },
            },
        )
        .unwrap();
}

fn make_triangle_strip_mesh(tri_count: usize) -> crate::mesh::LowPolyMesh {
    let mut vertices = Vec::with_capacity(tri_count * 3);
    let mut faces = Vec::with_capacity(tri_count);
    for i in 0..tri_count {
        let base = i * 3;
        let x = i as f32 * 0.01;
        vertices.push(glam::Vec3::new(x, 0.0, 0.0));
        vertices.push(glam::Vec3::new(x + 0.005, 0.0, 0.0));
        vertices.push(glam::Vec3::new(x, 0.005, 0.0));
        faces.push(crate::mesh::Face::new(
            vec![base, base + 1, base + 2],
            PaletteIndex::DEFAULT_ACTIVE,
        ));
    }
    let mut mesh = crate::mesh::LowPolyMesh::new();
    mesh.vertices = vertices;
    mesh.faces = faces;
    mesh
}

#[test]
fn pt01_set_group_type_file_and_upsert_render_ref_enforce_standalone_poly_limits() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    // Start as standalone MidPoly asset (100k limit) with an empty member_node_ids root entry.
    let root_gp = crate::scene::GroupPath::single_asset_root();
    history
        .execute(
            &mut scene,
            Command::UpsertRenderRef(crate::scene::RenderRefEntry::new(
                root_gp.clone(),
                GroupTypeFile::MidPoly,
            )),
        )
        .unwrap();

    // Import a 12,000-triangle mesh (valid in MidPoly, exceeds LowPoly 10,000 limit).
    history
        .execute(
            &mut scene,
            Command::ImportLowPolyMesh {
                name: "DenseProp".into(),
                mesh: Box::new(make_triangle_strip_mesh(12_000)),
            },
        )
        .unwrap();

    // Downgrading via SetGroupTypeFile must scan scene.nodes and reject with PolycountGuardExceeded.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::SetGroupTypeFile {
                group_path: root_gp.clone(),
                type_file: GroupTypeFile::LowPoly,
            },
        ),
        Err(CoreError::PolycountGuardExceeded { .. })
    ));

    // UpsertRenderRef attempting to relabel group-scene to LowPoly or Pixel must also be rejected.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::UpsertRenderRef(crate::scene::RenderRefEntry::new(
                root_gp.clone(),
                GroupTypeFile::LowPoly,
            )),
        ),
        Err(CoreError::PolycountGuardExceeded { .. })
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::UpsertRenderRef(crate::scene::RenderRefEntry::new(
                root_gp,
                GroupTypeFile::Pixel,
            )),
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));
}

#[test]
fn dp01_reference_image_plane_validation_remove_and_clear_scene_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    let mk_plane = |name: &str, path: &str| crate::scene::ReferenceImagePlane {
        name: name.to_string(),
        path: path.to_string(),
        position: [0.0, 0.0, 0.0],
        size: [1.0, 1.0],
        opacity: 0.5,
    };

    // Reject empty path, NUL bytes, and `..` traversal components (POSIX and Windows).
    for bad_path in ["", "   ", "ref\0.png", "../secret.png", "a\\..\\b.png"] {
        assert_eq!(
            history.execute(
                &mut scene,
                Command::AddReferenceImagePlane {
                    plane: mk_plane("Ref", bad_path),
                },
            ),
            Err(CoreError::OutOfBounds)
        );
    }

    // Fill up to MAX_REFERENCE_IMAGE_PLANES and reject the next one.
    for i in 0..crate::scene::MAX_REFERENCE_IMAGE_PLANES {
        history
            .execute(
                &mut scene,
                Command::AddReferenceImagePlane {
                    plane: mk_plane(&format!("Ref{i}"), &format!("refs/img_{i}.png")),
                },
            )
            .unwrap();
    }
    assert_eq!(
        history.execute(
            &mut scene,
            Command::AddReferenceImagePlane {
                plane: mk_plane("Overflow", "refs/overflow.png"),
            },
        ),
        Err(CoreError::OutOfBounds)
    );

    // RemoveReferenceImagePlane bounds check + remove + undo/redo.
    assert_eq!(
        history.execute(
            &mut scene,
            Command::RemoveReferenceImagePlane {
                index: crate::scene::MAX_REFERENCE_IMAGE_PLANES,
            },
        ),
        Err(CoreError::OutOfBounds)
    );
    history
        .execute(&mut scene, Command::RemoveReferenceImagePlane { index: 0 })
        .unwrap();
    assert_eq!(
        scene.reference_planes.len(),
        crate::scene::MAX_REFERENCE_IMAGE_PLANES - 1
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.reference_planes.len(),
        crate::scene::MAX_REFERENCE_IMAGE_PLANES
    );

    // ClearScene clears reference_planes and Undo restores them.
    history.execute(&mut scene, Command::ClearScene).unwrap();
    assert!(scene.reference_planes.is_empty());
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.reference_planes.len(),
        crate::scene::MAX_REFERENCE_IMAGE_PLANES
    );
}

#[test]
fn dp03_poly_tier_cap_enforced_across_import_mirror_join_and_modifiers() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    let root_gp = crate::scene::GroupPath::single_asset_root();
    history
        .execute(
            &mut scene,
            Command::UpsertRenderRef(crate::scene::RenderRefEntry::new(
                root_gp,
                GroupTypeFile::LowPoly,
            )),
        )
        .unwrap();

    // 1. ImportLowPolyMesh exceeding 10,000 triangles is rejected in standalone LowPoly lock.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::ImportLowPolyMesh {
                name: "TooDense".into(),
                mesh: Box::new(make_triangle_strip_mesh(10_001)),
            },
        ),
        Err(CoreError::PolycountGuardExceeded { .. })
    ));

    // 2. Import two 6,000-triangle meshes (each valid on its own in LowPoly).
    history
        .execute(
            &mut scene,
            Command::ImportLowPolyMesh {
                name: "HalfA".into(),
                mesh: Box::new(make_triangle_strip_mesh(6_000)),
            },
        )
        .unwrap();
    let id_a = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::ImportLowPolyMesh {
                name: "HalfB".into(),
                mesh: Box::new(make_triangle_strip_mesh(6_000)),
            },
        )
        .unwrap();
    let id_b = scene.selected_node.unwrap();

    // 3. MirrorLowPolyMesh with merge_original=true (12,000 tris) is rejected.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::MirrorLowPolyMesh {
                node_id: id_a,
                axis: 0,
                merge_original: true,
            },
        ),
        Err(CoreError::PolycountGuardExceeded { .. })
    ));

    // 4. JoinLowPolyMeshes (12,000 tris) is rejected and keeps both nodes intact.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::JoinLowPolyMeshes {
                target_node_id: id_a,
                source_node_ids: vec![id_b],
            },
        ),
        Err(CoreError::PolycountGuardExceeded { .. })
    ));
    assert!(scene.nodes.contains_key(&id_b));

    // 5. ApplyMeshModifiers with Mirror modifier (12,000 tris) is rejected.
    history
        .execute(
            &mut scene,
            Command::AddMeshModifier {
                node_id: id_a,
                modifier: crate::mesh::MeshModifier::Mirror {
                    axis: 0,
                    enabled: true,
                },
            },
        )
        .unwrap();
    assert!(matches!(
        history.execute(&mut scene, Command::ApplyMeshModifiers { node_id: id_a }),
        Err(CoreError::PolycountGuardExceeded { .. })
    ));
}

#[test]
fn dp07_proxy_cage_bake_as_morph_blocked_on_low_poly_allowed_on_low_mid_poly() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();

    let root_gp = crate::scene::GroupPath::single_asset_root();
    history
        .execute(
            &mut scene,
            Command::UpsertRenderRef(crate::scene::RenderRefEntry::new(
                root_gp.clone(),
                GroupTypeFile::LowPoly,
            )),
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "CageCube".into(),
                kind: crate::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();

    // Baking a morph target via proxy cage deform must be rejected on pure LowPoly.
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::ApplyProxyCageDeform {
                node_id,
                divisions: [2, 2, 2],
                control_deltas: vec![(0, glam::Vec3::new(0.0, 0.1, 0.0))],
                floor_y: None,
                bake_as_morph: Some("Squash".into()),
            },
        ),
        Err(CoreError::GroupTypeMismatch { .. })
    ));

    // Direct vertex deformation (bake_as_morph = None) remains allowed on LowPoly.
    history
        .execute(
            &mut scene,
            Command::ApplyProxyCageDeform {
                node_id,
                divisions: [2, 2, 2],
                control_deltas: vec![(0, glam::Vec3::new(0.0, 0.1, 0.0))],
                floor_y: None,
                bake_as_morph: None,
            },
        )
        .unwrap();

    // Upgrading to LowMidPoly unlocks bake_as_morph.
    history
        .execute(
            &mut scene,
            Command::SetGroupTypeFile {
                group_path: root_gp,
                type_file: GroupTypeFile::LowMidPoly,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::ApplyProxyCageDeform {
                node_id,
                divisions: [2, 2, 2],
                control_deltas: vec![(0, glam::Vec3::new(0.0, 0.1, 0.0))],
                floor_y: None,
                bake_as_morph: Some("Squash".into()),
            },
        )
        .unwrap();
    assert_eq!(scene.lowpoly_meshes[&node_id].morphs.len(), 1);
}

#[test]
fn dp08_split_voxel_volume_by_rig_updates_and_reverts_render_refs() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "main".into(),
                transform: Transform::default(),
                parent: None,
            },
        )
        .unwrap();
    let main_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "hero".into(),
                transform: Transform::default(),
                parent: Some(main_id),
            },
        )
        .unwrap();
    let hero_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateVoxelVolume {
                name: "HeroVox".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: vox_id,
                parent: Some(hero_id),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::FillVoxelBox {
                node_id: vox_id,
                min: VoxelCoord::new(0, 0, 0),
                max: VoxelCoord::new(1, 2, 1),
                color: Some(PaletteIndex::DEFAULT_ACTIVE),
                hollow: false,
            },
        )
        .unwrap();

    let gp = crate::scene::GroupPath::new("group-scenes/main/hero").unwrap();
    let mut entry = crate::scene::RenderRefEntry::new(gp.clone(), GroupTypeFile::Voxel);
    entry.root_node_id = Some(hero_id);
    entry.member_node_ids.insert(vox_id);
    scene.render_refs.insert(gp.clone(), entry);

    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    let head_bone = scene
        .character_rig
        .as_ref()
        .unwrap()
        .bones
        .iter()
        .find(|b| b.name == "Head")
        .unwrap()
        .id;

    history
        .execute(
            &mut scene,
            Command::SplitVoxelVolumeByRig {
                node_id: vox_id,
                regions: vec![crate::voxel::VoxelBoneRegion {
                    bone_id: head_bone,
                    min: VoxelCoord::new(0, 0, 0),
                    max: VoxelCoord::new(1, 2, 1),
                }],
                hide_source: true,
            },
        )
        .unwrap();

    let created_id = scene.selected_node.unwrap();
    assert_ne!(created_id, vox_id);
    assert!(scene.render_refs[&gp].member_node_ids.contains(&created_id));
    assert!(scene.render_refs[&gp].dirty);

    history.undo(&mut scene).unwrap();
    assert!(!scene.render_refs[&gp].member_node_ids.contains(&created_id));
    assert!(scene.render_refs[&gp].member_node_ids.contains(&vox_id));
    assert!(scene.render_refs[&gp].dirty);
}

#[test]
fn dp10_set_voxels_and_fill_voxel_box_sync_active_flipbook_frame_and_undo() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreateVoxelVolume {
                name: "AnimVox".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::AddVoxelFlipbookFrame {
                node_id: vox_id,
                name: Some("Frame 2".into()),
                duplicate_current: false,
            },
        )
        .unwrap();

    let c1 = PaletteIndex::new(2).unwrap();
    let p0 = VoxelCoord::new(1, 1, 1);
    history
        .execute(
            &mut scene,
            Command::SetVoxels {
                node_id: vox_id,
                edits: vec![VoxelEdit {
                    coord: p0,
                    color: Some(c1),
                }],
            },
        )
        .unwrap();
    assert_eq!(
        scene.voxel_flipbooks[&vox_id].frames[1].volume.get(p0),
        Some(c1)
    );

    let c2 = PaletteIndex::new(3).unwrap();
    let p1 = VoxelCoord::new(2, 2, 2);
    history
        .execute(
            &mut scene,
            Command::FillVoxelBox {
                node_id: vox_id,
                min: p1,
                max: p1,
                color: Some(c2),
                hollow: false,
            },
        )
        .unwrap();
    assert_eq!(
        scene.voxel_flipbooks[&vox_id].frames[1].volume.get(p1),
        Some(c2)
    );

    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.voxel_flipbooks[&vox_id].frames[1].volume.get(p1),
        None
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.voxel_flipbooks[&vox_id].frames[1].volume.get(p0),
        None
    );
}

#[test]
fn px06_rename_pixel_layer_unicode_and_control_and_merge_hidden_layer_down() {
    let mut scene = SceneState::new();
    let mut history = crate::HistoryStack::default();
    history
        .execute(
            &mut scene,
            Command::CreatePixelCanvas {
                name: "Sprite".into(),
                width: 4,
                height: 4,
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    let frame = FrameIndex(0);
    let base_layer = scene.pixel_canvases[&node_id].frames[0].layers[0].id;

    // 64 multi-byte Unicode chars must be accepted (chars().count() == 64, byte len > 64).
    let ok_unicode = "あ".repeat(64);
    history
        .execute(
            &mut scene,
            Command::RenamePixelLayer {
                node_id,
                frame,
                layer_id: base_layer,
                name: ok_unicode,
            },
        )
        .unwrap();

    // 65 chars and control characters must be rejected.
    let too_long_unicode = "あ".repeat(65);
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::RenamePixelLayer {
                node_id,
                frame,
                layer_id: base_layer,
                name: too_long_unicode,
            },
        ),
        Err(CoreError::OutOfBounds)
    ));
    assert!(matches!(
        history.execute(
            &mut scene,
            Command::RenamePixelLayer {
                node_id,
                frame,
                layer_id: base_layer,
                name: "Layer\nEvil".into(),
            },
        ),
        Err(CoreError::OutOfBounds)
    ));

    // MergePixelLayerDown on a hidden upper layer removes upper without materializing its pixels.
    history
        .execute(
            &mut scene,
            Command::AddPixelLayer {
                node_id,
                frame,
                name: "HiddenUpper".into(),
            },
        )
        .unwrap();
    let upper_layer = scene.pixel_canvases[&node_id].frames[0].layers[1].id;
    let pt = PixelCoord::new(1, 1);
    history
        .execute(
            &mut scene,
            Command::DrawPixels {
                node_id,
                frame,
                layer_id: upper_layer,
                edits: vec![PixelEdit {
                    coord: pt,
                    color: Some(PaletteIndex::DEFAULT_ACTIVE),
                }],
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetPixelLayerVisible {
                node_id,
                frame,
                layer_id: upper_layer,
                visible: false,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::MergePixelLayerDown {
                node_id,
                frame,
                layer_id: upper_layer,
            },
        )
        .unwrap();

    let f0 = &scene.pixel_canvases[&node_id].frames[0];
    assert_eq!(f0.layers.len(), 1);
    assert_eq!(f0.layers[0].get(pt), None);
}
