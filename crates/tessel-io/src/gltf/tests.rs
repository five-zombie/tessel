use super::helpers::{expand_mixed_step_keyframes, has_group_ancestor, pack_cubicspline};
use super::writer::export_glb_bytes;
use crate::ExportPreset;
use glam::Vec3;
use serde_json::Value;
use tessel_core::{Command, PaletteIndex, PrimitiveKind, Rgba8, SceneState, VoxelCoord};

#[test]
fn glb_export_embeds_painted_mesh_rgba_texture() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "PaintedCube".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::PaintMeshTexture {
        node_id,
        uv: [0.5, 0.75],
        radius_px: 12.0,
        color: Rgba8::rgb(255, 255, 255),
        falloff: tessel_core::SculptFalloff::Constant,
        hardness: 1.0,
        opacity: 1.0,
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, tris) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    assert_eq!(tris, 12);
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    assert_eq!(parsed.images().count(), 1);
    assert_eq!(parsed.materials().count(), 1);

    // Verify PBR metallic, roughness, emissive, and doubleSided factors export cleanly into glTF 2.0
    Command::SetMeshMaterial {
        node_id,
        material: tessel_core::MeshMaterial {
            metallic: 0.9,
            roughness: 0.2,
            emissive: [0.1, 0.5, 0.8],
            double_sided: true,
            ..Default::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_pbr, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed_pbr = gltf::Gltf::from_slice(&glb_pbr).unwrap();
    let mat = parsed_pbr.materials().next().unwrap();
    assert!((mat.pbr_metallic_roughness().metallic_factor() - 0.9).abs() < 1e-4);
    assert!(mat.double_sided());
    assert!((mat.pbr_metallic_roughness().roughness_factor() - 0.2).abs() < 1e-4);
    assert!((mat.emissive_factor()[2] - 0.8).abs() < 1e-4);

    // Verify Normal Map embeds as glTF normalTexture
    Command::SetMeshNormalMap {
        node_id,
        normal_map: Some(tessel_core::MeshTexture::solid(
            16,
            16,
            Rgba8::rgb(128, 128, 255),
        )),
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_norm, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed_norm = gltf::Gltf::from_slice(&glb_norm).unwrap();
    assert!(parsed_norm
        .materials()
        .next()
        .unwrap()
        .normal_texture()
        .is_some());

    // Verify AO Map embeds as glTF occlusionTexture (shares TEXCOORD_0 when base texture exists)
    Command::SetMeshAoMap {
        node_id,
        ao_map: Some(tessel_core::MeshTexture::solid(
            16,
            16,
            Rgba8::rgb(200, 200, 200),
        )),
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_ao, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed_ao = gltf::Gltf::from_slice(&glb_ao).unwrap();
    let occ = parsed_ao
        .materials()
        .next()
        .unwrap()
        .occlusion_texture()
        .expect("expected glTF occlusionTexture");
    assert_eq!(occ.tex_coord(), 0);

    // When base texture is cleared (palette UV on TEXCOORD_0), occlusionTexture uses TEXCOORD_1
    Command::SetMeshTexture {
        node_id,
        texture: None,
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_ao_pal, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed_ao_pal = gltf::Gltf::from_slice(&glb_ao_pal).unwrap();
    let occ_pal = parsed_ao_pal
        .materials()
        .next()
        .unwrap()
        .occlusion_texture()
        .expect("expected glTF occlusionTexture with palette base");
    assert_eq!(occ_pal.tex_coord(), 1);
}

#[test]
fn glb_export_passes_gltf_parser_validation_with_animations() {
    let mut scene = SceneState::new();
    Command::CreateVoxelVolume {
        name: "Hero".into(),
    }
    .apply(&mut scene)
    .unwrap();
    let id = scene.active_voxel_node().unwrap();
    Command::FillVoxelBox {
        node_id: id,
        min: VoxelCoord::new(0, 0, 0),
        max: VoxelCoord::new(1, 2, 1),
        color: Some(PaletteIndex::new(4).unwrap()),
        hollow: false,
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    let root_bone = scene.character_rig.as_ref().unwrap().bones[0].id;
    Command::BindNodeToBone {
        node_id: id,
        bone_id: Some(root_bone),
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, tris) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    assert_eq!(tris, 12);

    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    assert_eq!(parsed.meshes().count(), 1);
    assert_eq!(parsed.materials().count(), 1);
    assert_eq!(parsed.images().count(), 1);
    assert_eq!(parsed.animations().count(), 2); // Idle + Walk
    assert_eq!(parsed.skins().count(), 1);
    let skin = parsed.skins().next().unwrap();
    assert_eq!(skin.joints().count(), 7);
    assert!(skin.inverse_bind_matrices().is_some());
    assert!(parsed.nodes().next().unwrap().skin().is_some());
    assert!(parsed.nodes().count() >= 8); // Mesh + 7 biped bones
    let blob = parsed.blob.as_ref().unwrap();
    let prim = parsed.meshes().next().unwrap().primitives().next().unwrap();
    let reader = prim.reader(|_| Some(blob.as_slice()));
    let joints: Vec<[u16; 4]> = reader.read_joints(0).unwrap().into_u16().collect();
    let weights: Vec<[f32; 4]> = reader.read_weights(0).unwrap().into_f32().collect();
    assert!(!joints.is_empty());
    assert_eq!(joints.len(), weights.len());
    for w in &weights {
        let sum: f32 = w.iter().sum();
        assert!((sum - 1.0).abs() < 1e-4, "weights must sum to 1.0: {w:?}");
    }
}

#[test]
fn glb_export_writes_translation_and_scale_channels_for_trs_keyframes() {
    use tessel_core::{BoneId, Keyframe};

    let mut scene = SceneState::new();
    Command::CreateVoxelVolume {
        name: "Hero".into(),
    }
    .apply(&mut scene)
    .unwrap();
    let id = scene.active_voxel_node().unwrap();
    Command::FillVoxelBox {
        node_id: id,
        min: tessel_core::VoxelCoord::new(0, 0, 0),
        max: tessel_core::VoxelCoord::new(0, 0, 0),
        color: Some(PaletteIndex::new(4).unwrap()),
        hollow: false,
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    Command::AddAnimationClip {
        name: "Bounce".into(),
        duration_secs: 1.0,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetAnimationKeyframe {
        clip_index: 2, // Idle + Walk ship with the rig
        bone_id: BoneId(1),
        keyframe: Keyframe {
            time_secs: 0.5,
            translation: Vec3::new(0.0, 0.1, 0.0),
            rotation: glam::Quat::IDENTITY,
            scale: Vec3::new(1.0, 1.0, 2.0),
            interpolation: Default::default(),
        },
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let animations = json["animations"].as_array().unwrap();
    let bounce = animations
        .iter()
        .find(|a| a["name"] == "Bounce")
        .expect("Bounce clip must export");
    let mut paths: Vec<&str> = bounce["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["target"]["path"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, vec!["rotation", "scale", "translation"]);

    // The built-in Idle clip breathes via translation offsets: those were
    // silently dropped before and must now export as absolute values.
    let idle = animations
        .iter()
        .find(|a| a["name"] == "Idle")
        .expect("Idle clip must export");
    let idle_paths: Vec<&str> = idle["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["target"]["path"].as_str().unwrap())
        .collect();
    assert!(idle_paths.contains(&"translation"));
    // No scale keyframes exist anywhere in the starter clips.
    assert!(!idle_paths.contains(&"scale"));

    // Rotation-only Walk stays rotation-only (skip rule).
    let walk = animations
        .iter()
        .find(|a| a["name"] == "Walk")
        .expect("Walk clip must export");
    let walk_paths: Vec<&str> = walk["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["target"]["path"].as_str().unwrap())
        .collect();
    assert!(walk_paths.iter().all(|p| *p == "rotation"));
}

#[test]
fn glb_export_prefers_manual_weights_over_auto_solver() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "PaintedCube".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::SetMeshVertexWeights {
        node_id,
        vertex_ids: (0..8).collect(),
        joints: [3, 0, 0, 0],
        weights: [1.0, 0.0, 0.0, 0.0],
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let blob = parsed.blob.as_ref().unwrap();
    let prim = parsed.meshes().next().unwrap().primitives().next().unwrap();
    let reader = prim.reader(|_| Some(blob.as_slice()));
    let joints: Vec<[u16; 4]> = reader.read_joints(0).unwrap().into_u16().collect();
    let weights: Vec<[f32; 4]> = reader.read_weights(0).unwrap().into_f32().collect();
    assert!(!joints.is_empty());
    assert_eq!(joints.len(), weights.len());
    for (j, w) in joints.iter().zip(weights.iter()) {
        assert_eq!(*j, [3, 0, 0, 0]);
        assert_eq!(*w, [1.0, 0.0, 0.0, 0.0]);
    }
}

#[test]
fn glb_export_writes_morph_targets_for_morphed_mesh() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Smiler".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::AddMorphDelta {
        node_id,
        name: "Smile".into(),
        vertex_ids: vec![0],
        delta: Vec3::new(0.0, 0.5, 0.0),
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    // The binary must stay parseable with morphs present.
    gltf::Gltf::from_slice(&glb).unwrap();
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let mesh_json = json["meshes"].as_array().unwrap().last().unwrap();
    let prim = mesh_json["primitives"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p.get("targets").is_some())
        .expect("a primitive with morph targets must export");
    let targets = prim["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(mesh_json["weights"], serde_json::json!([0.0]));

    // Target deltas land on the welded face-corners of source vertex 0 (`24` welded cube vertices
    // instead of `36` unwelded corners under B7 deduplication; vertex 0 touches 3 cube faces).
    let mesh = scene.lowpoly_meshes.get(&node_id).unwrap();
    let tri = mesh.to_triangulated_flat();
    let pos_acc_idx = prim["attributes"]["POSITION"].as_u64().unwrap() as usize;
    let pos_count = json["accessors"].as_array().unwrap()[pos_acc_idx]["count"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(pos_count, 24);
    assert!(pos_count < tri.vertices.len());
    let acc_idx = targets[0]["POSITION"].as_u64().unwrap() as usize;
    let acc = json["accessors"].as_array().unwrap()[acc_idx].clone();
    assert_eq!(acc["count"], pos_count);
    assert_eq!(acc["type"], "VEC3");
    // Sum of absolute y deltas equals |delta.y| * 3 welded face-corners sharing cube vertex 0.
    // BIN data starts right after the 12-byte header + 8-byte JSON chunk
    // header + padded JSON (BIN chunk header is 8 bytes).
    let bv = acc["bufferView"].as_u64().unwrap() as usize;
    let bvs = json["bufferViews"].as_array().unwrap();
    let byte_offset: usize = bvs[bv]["byteOffset"].as_u64().unwrap_or(0) as usize;
    let bin_start = 12 + 8 + json_len + 8;
    let mut sum = 0.0f32;
    for i in 0..pos_count {
        let off = bin_start + byte_offset + i * 12 + 4; // y component
        let y = f32::from_le_bytes(glb[off..off + 4].try_into().unwrap()).abs();
        sum += y;
    }
    assert!((sum - 0.5 * 3.0).abs() < 1e-3, "sum {sum}");
}

#[test]
fn glb_export_writes_morph_weight_channels() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Talker".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::AddMorphDelta {
        node_id,
        name: "Smile".into(),
        vertex_ids: vec![0],
        delta: Vec3::new(0.0, 0.5, 0.0),
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    Command::AddAnimationClip {
        name: "Talk".into(),
        duration_secs: 1.0,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetMorphWeightKeyframe {
        clip_index: 2,
        node_id,
        target: "Smile".into(),
        time_secs: 0.0,
        weight: 0.0,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetMorphWeightKeyframe {
        clip_index: 2,
        node_id,
        target: "Smile".into(),
        time_secs: 1.0,
        weight: 1.0,
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    // Clips export in order: Idle, Walk, Talk.
    let anim = parsed.animations().nth(2).expect("Talk clip must export");
    let mut found_weights = false;
    for ch in anim.channels() {
        use gltf::animation::{util::ReadOutputs, Property};
        if ch.target().property() == Property::MorphTargetWeights {
            found_weights = true;
            let reader = ch.reader(|_| parsed.blob.as_deref());
            let inputs: Vec<f32> = reader.read_inputs().unwrap().collect();
            assert_eq!(inputs, vec![0.0, 1.0]);
            let Some(ReadOutputs::MorphTargetWeights(out)) = reader.read_outputs() else {
                panic!("weights output must be morph weights");
            };
            let outputs: Vec<f32> = out.into_f32().collect();
            assert_eq!(outputs, vec![0.0, 1.0]);
        }
    }
    assert!(found_weights, "weights channel must export");
}

#[test]
fn glb_export_survives_bone_and_clip_removal() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Hero".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    // Drop RightArm (leaf) and the Walk clip, then export must parse.
    Command::RemoveBone {
        bone_id: tessel_core::BoneId(4),
    }
    .apply(&mut scene)
    .unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    assert_eq!(rig.bones.len(), 6);
    Command::RemoveAnimationClip { clip_index: 1 }
        .apply(&mut scene)
        .unwrap();
    assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 1);

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    assert_eq!(parsed.animations().count(), 1);
    assert_eq!(parsed.skins().count(), 1);
}

#[test]
fn glb_export_applies_node_transform_to_mesh_positions() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "ShiftedCube".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::SetNodeTransform {
        node_id,
        transform: tessel_core::Transform {
            translation: Vec3::new(5.0, 2.0, -3.0),
            rotation: glam::Quat::IDENTITY,
            scale: Vec3::new(2.0, 1.0, 1.0),
        },
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let blob = parsed.blob.as_ref().unwrap();
    let prim = parsed.meshes().next().unwrap().primitives().next().unwrap();
    let reader = prim.reader(|_| Some(blob.as_slice()));
    let positions: Vec<[f32; 3]> = reader.read_positions().unwrap().collect();
    let min_x = positions.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let max_x = positions
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = positions.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    assert!((min_x - 4.0).abs() < 1e-4);
    assert!((max_x - 6.0).abs() < 1e-4);
    assert!((min_y - 2.0).abs() < 1e-4);
}

#[test]
fn glb_export_deduplicates_identical_pbr_materials() {
    let mut scene = SceneState::new();
    let mat = tessel_core::MeshMaterial {
        metallic: 0.45,
        roughness: 0.5,
        emissive: [0.0; 3],
        double_sided: false,
        ..Default::default()
    };
    for i in 0..4 {
        Command::CreatePrimitiveMesh {
            name: format!("Part_{i}"),
            kind: PrimitiveKind::Cube,
            size: 0.5,
            material: PaletteIndex::new((i + 1) as u8).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let id = scene.active_lowpoly_node().unwrap();
        Command::SetMeshMaterial {
            node_id: id,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
    }
    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    // All 4 parts share identical PBR parameters + palette texture -> deduplicated to 1 material!
    assert_eq!(parsed.materials().count(), 1);
}

#[test]
fn glb_export_writes_step_scale_channels_for_visibility_keyframes() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "MuzzleFlash".into(),
        kind: PrimitiveKind::Sphere,
        size: 0.1,
        material: PaletteIndex::new(6).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let flash_id = scene.active_lowpoly_node().unwrap();
    Command::ApplyHumanoidRig.apply(&mut scene).unwrap();
    Command::SetVisibilityKeyframe {
        clip_index: 0,
        node_id: flash_id,
        time_secs: 0.0,
        visible: false,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetVisibilityKeyframe {
        clip_index: 0,
        node_id: flash_id,
        time_secs: 0.25,
        visible: true,
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let idle = parsed.animations().next().expect("Idle clip must export");
    let vis_chan = idle
        .channels()
        .find(|c| {
            c.target().property() == gltf::animation::Property::Scale
                && c.sampler().interpolation() == gltf::animation::Interpolation::Step
        })
        .expect("visibility track should export as STEP scale channel");
    // Node 0 = merged mesh, nodes 1..=19 = 19 humanoid bones, node 20 = dedicated MuzzleFlash
    assert_eq!(vis_chan.target().node().index(), 20);
}

#[test]
fn glb_export_hidden_visibility_animated_node_matches_morphed_order() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "HiddenFlash".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let flash_id = scene.active_lowpoly_node().unwrap();
    Command::ApplyHumanoidRig.apply(&mut scene).unwrap();
    // Hide the node *before* export: it must still export a dedicated node
    // because a visibility track animates it (morphed_order includes it).
    Command::SetNodeVisibility {
        node_id: flash_id,
        visible: false,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetVisibilityKeyframe {
        clip_index: 0,
        node_id: flash_id,
        time_secs: 0.0,
        visible: false,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetVisibilityKeyframe {
        clip_index: 0,
        node_id: flash_id,
        time_secs: 0.25,
        visible: true,
    }
    .apply(&mut scene)
    .unwrap();
    // A second, visible morphed node keeps `morphed` non-empty so the
    // order mismatch surfaces as the assert panic (not EmptyCanvas).
    Command::CreatePrimitiveMesh {
        name: "Smiler".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let smiler_id = scene.active_lowpoly_node().unwrap();
    Command::AddMorphDelta {
        node_id: smiler_id,
        name: "Smile".into(),
        vertex_ids: vec![0],
        delta: Vec3::new(0.0, 0.5, 0.0),
    }
    .apply(&mut scene)
    .unwrap();

    // Pre-fix this panicked on the morphed/morphed_order debug_assert!.
    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    assert!(parsed.meshes().len() >= 2);
    let idle = parsed.animations().next().expect("Idle clip must export");
    assert!(
        idle.channels().any(|c| {
            c.target().property() == gltf::animation::Property::Scale
                && c.sampler().interpolation() == gltf::animation::Interpolation::Step
        }),
        "hidden visibility-animated node must keep its STEP scale channel"
    );
}

#[test]
fn glb_export_writes_npr_color0_alpha_unlit_and_cubicspline() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "InkBanner".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::SetMeshMaterial {
        node_id,
        material: tessel_core::MeshMaterial {
            alpha_mode: tessel_core::AlphaMode::Mask { cutoff: 0.45 },
            unlit: true,
            ..tessel_core::MeshMaterial::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetMeshVertexColors {
        node_id,
        updates: vec![(0, [0.8, 0.5, 0.9, 1.0])],
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    Command::SetAnimationKeyframe {
        clip_index: 0,
        bone_id: tessel_core::BoneId(1),
        keyframe: tessel_core::Keyframe {
            time_secs: 0.0,
            translation: Vec3::ZERO,
            rotation: glam::Quat::IDENTITY,
            scale: Vec3::ONE,
            interpolation: tessel_core::KeyframeInterpolation::CubicBezier {
                p1x: 0.25,
                p1y: 0.1,
                p2x: 0.25,
                p2y: 1.0,
            },
        },
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    // Verify COLOR_0 attribute on primitive
    let has_color0 = parsed.meshes().any(|m| {
        m.primitives()
            .any(|p| p.get(&gltf::Semantic::Colors(0)).is_some())
    });
    assert!(
        has_color0,
        "expected COLOR_0 vertex color attribute in glTF"
    );
    // Verify alphaMode MASK + KHR_materials_unlit
    let has_mask = parsed
        .materials()
        .any(|m| m.alpha_mode() == gltf::material::AlphaMode::Mask);
    assert!(has_mask, "expected alphaMode MASK in glTF material");
    let root_json = parsed.as_json();
    assert!(
        root_json
            .extensions_used
            .iter()
            .any(|e| e == "KHR_materials_unlit"),
        "expected KHR_materials_unlit in extensionsUsed"
    );
    // Verify CUBICSPLINE sampler exported for CubicBezier channel with 3*N packed outputs
    let mut cubic_channels = 0usize;
    for anim in parsed.animations() {
        for ch in anim.channels() {
            let sampler = ch.sampler();
            if sampler.interpolation() == gltf::animation::Interpolation::CubicSpline {
                assert_eq!(
                    sampler.output().count(),
                    sampler.input().count() * 3,
                    "CUBICSPLINE output accessor must be 3x input count"
                );
                assert!(
                    sampler.input().count() >= 2,
                    "CUBICSPLINE requires at least 2 keyframes"
                );
                cubic_channels += 1;
            } else {
                assert_eq!(
                    sampler.output().count(),
                    sampler.input().count(),
                    "LINEAR/STEP output accessor must match input count"
                );
            }
        }
    }
    assert!(
        cubic_channels >= 2,
        "expected CUBICSPLINE on both rotation and translation channels, got {cubic_channels}"
    );
}

#[test]
fn obj_export_keeps_vertex_color_meshes_and_glb_respects_stepped_fps() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "ColoredCube".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(3).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::SetMeshVertexColors {
        node_id,
        updates: vec![(0, [1.0, 0.5, 0.5, 1.0])],
    }
    .apply(&mut scene)
    .unwrap();
    // OBJ export must NOT drop meshes that only have vertex_colors
    let (obj, _) = crate::export_obj_string(&scene, ExportPreset::Godot4).unwrap();
    assert!(obj.contains("v ") && obj.contains("f "));

    // Stepped FPS on a clip must automatically export STEP channels to GLB
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    if let Some(rig) = scene.character_rig.as_mut() {
        rig.animations[1].stepped_fps = Some(8.0);
    }
    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let walk = parsed.animations().nth(1).unwrap();
    assert!(walk
        .channels()
        .all(|c| c.sampler().interpolation() == gltf::animation::Interpolation::Step));
}

#[test]
fn gltf_easing_interpolations_export_as_cubicspline_with_tangents() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "RigMesh".into(),
        kind: PrimitiveKind::Cube,
        size: 0.5,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    let bone = tessel_core::BoneId(1);
    for (clip_idx, interp) in [
        (0usize, tessel_core::KeyframeInterpolation::EaseIn),
        (1usize, tessel_core::KeyframeInterpolation::EaseOut),
    ] {
        Command::SetAnimationKeyframe {
            clip_index: clip_idx,
            bone_id: bone,
            keyframe: tessel_core::Keyframe {
                time_secs: 0.0,
                translation: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
                interpolation: interp,
            },
        }
        .apply(&mut scene)
        .unwrap();
        Command::SetAnimationKeyframe {
            clip_index: clip_idx,
            bone_id: bone,
            keyframe: tessel_core::Keyframe {
                time_secs: 1.0,
                translation: Vec3::new(0.0, 1.0, 0.0),
                rotation: glam::Quat::from_rotation_x(0.5),
                scale: Vec3::ONE,
                interpolation: tessel_core::KeyframeInterpolation::EaseInOut,
            },
        }
        .apply(&mut scene)
        .unwrap();
    }

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let mut cubic_count = 0usize;
    for anim in parsed.animations() {
        for ch in anim.channels() {
            let sampler = ch.sampler();
            if sampler.interpolation() == gltf::animation::Interpolation::CubicSpline {
                assert_eq!(sampler.output().count(), sampler.input().count() * 3);
                cubic_count += 1;
            }
        }
    }
    assert!(
        cubic_count >= 4,
        "EaseIn/EaseOut/EaseInOut channels must export as CUBICSPLINE (got {cubic_count})"
    );

    // Verify exact Hermite tangents for EaseIn (0, 2) and EaseOut (2, 0) on [0 -> 1] over dt=1.0
    let packed_in = pack_cubicspline(
        &[0.0, 1.0],
        &[
            tessel_core::KeyframeInterpolation::EaseIn,
            tessel_core::KeyframeInterpolation::EaseIn,
        ],
        &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    );
    assert!((packed_in[2][1] - 0.0).abs() < 1e-6); // out-tangent at k=0 is 0
    assert!((packed_in[3][1] - 2.0).abs() < 1e-6); // in-tangent at k=1 is 2*delta/dt = 2

    let packed_out = pack_cubicspline(
        &[0.0, 1.0],
        &[
            tessel_core::KeyframeInterpolation::EaseOut,
            tessel_core::KeyframeInterpolation::EaseOut,
        ],
        &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    );
    assert!((packed_out[2][1] - 2.0).abs() < 1e-6); // out-tangent at k=0 is 2*delta/dt = 2
    assert!((packed_out[3][1] - 0.0).abs() < 1e-6); // in-tangent at k=1 is 0

    // Mixed Step + EaseInOut expands Step segment with a hold keyframe at t_next - 1e-4
    let (exp_t, _, exp_v) = expand_mixed_step_keyframes(
        &[0.0, 0.5, 1.0],
        &[
            tessel_core::KeyframeInterpolation::Step,
            tessel_core::KeyframeInterpolation::EaseInOut,
            tessel_core::KeyframeInterpolation::EaseInOut,
        ],
        &[0.0f32, 1.0, 2.0],
    );
    assert_eq!(exp_t.len(), 4);
    assert!((exp_t[1] - (0.5 - 1e-4)).abs() < 1e-6);
    assert!((exp_v[1] - 0.0).abs() < 1e-6);

    // NodeTransformTrack easing also exports as CUBICSPLINE
    let node_id = scene.active_lowpoly_node().unwrap();
    if let Some(rig) = scene.character_rig.as_mut() {
        rig.animations[0]
            .node_transform_tracks
            .push(tessel_core::NodeTransformTrack {
                node: node_id,
                keyframes: vec![
                    tessel_core::Keyframe {
                        time_secs: 0.0,
                        translation: Vec3::ZERO,
                        rotation: glam::Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: tessel_core::KeyframeInterpolation::Step,
                    },
                    tessel_core::Keyframe {
                        time_secs: 0.5,
                        translation: Vec3::new(0.0, 1.0, 0.0),
                        rotation: glam::Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: tessel_core::KeyframeInterpolation::EaseInOut,
                    },
                    tessel_core::Keyframe {
                        time_secs: 1.0,
                        translation: Vec3::new(0.0, 2.0, 0.0),
                        rotation: glam::Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: tessel_core::KeyframeInterpolation::EaseInOut,
                    },
                ],
            });
    }
    let (glb2, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed2 = gltf::Gltf::from_slice(&glb2).unwrap();
    let idle = parsed2.animations().next().unwrap();
    let has_expanded_nt_cubic = idle.channels().any(|c| {
        let s = c.sampler();
        s.interpolation() == gltf::animation::Interpolation::CubicSpline
            && s.input().count() == 4
            && s.output().count() == 12
    });
    assert!(
        has_expanded_nt_cubic,
        "mixed Step+EaseInOut NodeTransformTrack must export as expanded CUBICSPLINE"
    );
}

#[test]
fn v5_4_bone_grid_morph_normals_cage_ribbon_and_stick_gizmo_export_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();

    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "CapeMesh".to_string(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let cape_id = scene.active_lowpoly_node().unwrap();

    // 1. Bone Grid + Cloth Wind Bake
    history
        .execute(
            &mut scene,
            Command::CreateBoneGrid {
                spec: tessel_core::BoneGridSpec {
                    prefix: "Cape".to_string(),
                    cols: 3,
                    rows: 3,
                    ..Default::default()
                },
                bind_node: Some(cape_id),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::BakeClothGridAnimation {
                bone_prefix: "Cape".to_string(),
                params: tessel_core::ClothWindParams {
                    clip_name: "CapeWind".to_string(),
                    duration_secs: 1.0,
                    fps: 6.0,
                    ..Default::default()
                },
            },
        )
        .unwrap();

    // 2. Proxy Cage baked into MorphTarget (with position + normal deltas) + default weight
    history
        .execute(
            &mut scene,
            Command::ApplyProxyCageDeform {
                node_id: cape_id,
                divisions: [2, 2, 2],
                control_deltas: vec![
                    (0, Vec3::new(0.0, -0.3, 0.2)),
                    (7, Vec3::new(0.2, 0.3, 0.0)),
                ],
                floor_y: Some(-0.5),
                bake_as_morph: Some("CageFlutter".to_string()),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetMorphDefaultWeight {
                node_id: cape_id,
                name: "CageFlutter".to_string(),
                weight: 0.45,
            },
        )
        .unwrap();

    // 3. Procedural Ribbon with STEP visibility track
    history
        .execute(
            &mut scene,
            Command::BakeProceduralRibbon {
                params: tessel_core::RibbonParams {
                    name: "SwordTrail".to_string(),
                    source_bone: Some(tessel_core::BoneId(2)),
                    source_node: None,
                    explicit_points: Vec::new(),
                    clip_index: 0,
                    start_time: 0.1,
                    end_time: 0.9,
                    samples: 8,
                    width_start: 0.15,
                    width_end: 0.02,
                    material: PaletteIndex::new(2).unwrap(),
                    bake_visibility_track: true,
                },
            },
        )
        .unwrap();

    // 4. Stick Gizmo Twist + Undo/Redo
    let prev_rot = scene.character_rig.as_ref().unwrap().bones[0]
        .pose_local
        .rotation;
    history
        .execute(
            &mut scene,
            Command::ApplyStickGizmoPose {
                params: tessel_core::StickGizmoParams {
                    bone_id: tessel_core::BoneId(0),
                    mode: tessel_core::StickGizmoMode::Twist,
                    angle_deg: 45.0,
                    chain_len: 3,
                    snap_deg: 15.0,
                    mirror_lr: false,
                    axis_lock: None,
                },
            },
        )
        .unwrap();
    assert_ne!(
        scene.character_rig.as_ref().unwrap().bones[0]
            .pose_local
            .rotation,
        prev_rot
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.character_rig.as_ref().unwrap().bones[0]
            .pose_local
            .rotation,
        prev_rot
    );
    history.redo(&mut scene).unwrap();

    // 5. Round-trip .tessel archive & glTF 2.0 .glb validation
    let archive = crate::encode_tessel_project(&scene).unwrap();
    let decoded = crate::decode_tessel_project(&archive).unwrap();
    assert_eq!(
        decoded.lowpoly_meshes[&cape_id].morphs[0].name,
        "CageFlutter"
    );
    assert!((decoded.lowpoly_meshes[&cape_id].morphs[0].default_weight - 0.45).abs() < 1e-4);

    let (glb, _) = export_glb_bytes(&decoded, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    assert!(parsed.skins().count() >= 1);
    assert!(parsed.animations().count() >= 1);
    let morphed_mesh = parsed
        .meshes()
        .find(|m| m.weights().is_some_and(|w| !w.is_empty()))
        .expect("morphed mesh with weights must export");
    assert!((morphed_mesh.weights().unwrap()[0] - 0.45).abs() < 1e-4);
    let prim = morphed_mesh.primitives().next().unwrap();
    let target = prim.morph_targets().next().unwrap();
    assert!(target.positions().is_some());
    assert!(target.normals().is_some());

    // 6. Verify GLB re-import preserves normal_deltas and default_weight
    let reimported = crate::import_glb_bytes(&glb, PaletteIndex::new(1).unwrap()).unwrap();
    assert!(!reimported.morphs.is_empty());
    assert!(!reimported.morphs[0].normal_deltas.is_empty());
    assert!((reimported.morphs[0].default_weight - 0.45).abs() < 1e-4);

    // 7. Verify SetMorphDefaultWeight undo also clears rig.morph_weights cache
    history
        .execute(
            &mut scene,
            Command::SetMorphDefaultWeight {
                node_id: cape_id,
                name: "CageFlutter".to_string(),
                weight: 0.9,
            },
        )
        .unwrap();
    assert!(
        (scene.character_rig.as_ref().unwrap().morph_weights
            [&(cape_id, "CageFlutter".to_string())]
            - 0.9)
            .abs()
            < 1e-4
    );
    history.undo(&mut scene).unwrap();
    assert!(
        (scene.character_rig.as_ref().unwrap().morph_weights
            [&(cape_id, "CageFlutter".to_string())]
            - 0.45)
            .abs()
            < 1e-4
    );
}

#[test]
fn e5_gltf_spec_invariants_and_deep_group_hierarchy_beyond_16_levels() {
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::default();

    // Build an 18-level nested Group hierarchy (g0 -> g1 -> ... -> g17) via CreateGroupNode
    let mut groups: Vec<tessel_core::NodeId> = Vec::with_capacity(18);
    let mut prev_group: Option<tessel_core::NodeId> = None;
    for depth in 0..18 {
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: format!("Group_{depth}"),
                    transform: tessel_core::Transform::default(),
                    parent: prev_group,
                },
            )
            .unwrap();
        let gid = scene.selected_node.expect("group created");
        groups.push(gid);
        prev_group = Some(gid);
    }

    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "DeepCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let mesh_id = scene.selected_node.unwrap();

    // Parenting to Group_14 (15 ancestors) succeeds under unified MAX_NODE_HIERARCHY_DEPTH (64).
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: mesh_id,
                parent: Some(groups[14]),
            },
        )
        .unwrap();

    // Verify exceeding unified MAX_NODE_HIERARCHY_DEPTH (64) fails closed with OutOfBounds
    // on both CreateGroupNode and SetNodeParent.
    {
        let mut deep_scene = SceneState::new();
        let mut deep_hist = tessel_core::HistoryStack::new();
        let mut last_g = None;
        for d in 0..tessel_core::MAX_NODE_HIERARCHY_DEPTH {
            deep_hist
                .execute(
                    &mut deep_scene,
                    Command::CreateGroupNode {
                        name: format!("Cap_{d}"),
                        transform: tessel_core::Transform::default(),
                        parent: last_g,
                    },
                )
                .unwrap();
            last_g = deep_scene.selected_node;
        }
        assert!(matches!(
            deep_hist.execute(
                &mut deep_scene,
                Command::CreateGroupNode {
                    name: "CapOverflow".into(),
                    transform: tessel_core::Transform::default(),
                    parent: last_g,
                },
            ),
            Err(tessel_core::CoreError::OutOfBounds)
        ));
        deep_hist
            .execute(
                &mut deep_scene,
                Command::CreatePrimitiveMesh {
                    name: "CapMesh".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let cap_mesh = deep_scene.selected_node.unwrap();
        assert!(matches!(
            deep_hist.execute(
                &mut deep_scene,
                Command::SetNodeParent {
                    node_id: cap_mesh,
                    parent: last_g,
                },
            ),
            Err(tessel_core::CoreError::OutOfBounds)
        ));
    }

    assert!(has_group_ancestor(&scene, mesh_id));

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();

    // Full gltf crate document + GLB binary buffer + accessor/node validation
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let doc = &parsed.document;
    assert_eq!(doc.as_json().asset.version, "2.0");
    let bin_len = parsed.blob.as_ref().map_or(0, |b| b.len());
    for bv in doc.views() {
        assert!(bv.offset() + bv.length() <= bin_len);
    }
    for acc in doc.accessors() {
        if let Some(bv) = acc.view() {
            assert!(acc.offset() + acc.count() * acc.size() <= bv.length());
        }
    }

    // Verify all 18 group nodes are present and linked in parent -> child chain via GLB JSON
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let raw_json: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let json_nodes = raw_json["nodes"].as_array().unwrap();
    let group_count = json_nodes
        .iter()
        .filter(|n| n["name"].as_str().is_some_and(|s| s.starts_with("Group_")))
        .count();
    assert_eq!(group_count, 18);

    let mut curr_idx = json_nodes
        .iter()
        .position(|n| n["name"].as_str() == Some("Group_0"))
        .expect("Group_0 root node");
    let mut group14_idx = None;
    for expected_depth in 1..18 {
        let expected_name = format!("Group_{expected_depth}");
        let children = json_nodes[curr_idx]["children"]
            .as_array()
            .expect("expected nested group children");
        curr_idx = children
            .iter()
            .filter_map(|v| v.as_u64().map(|u| u as usize))
            .find(|&i| json_nodes[i]["name"].as_str() == Some(expected_name.as_str()))
            .expect("expected nested group child");
        if expected_depth == 14 {
            group14_idx = Some(curr_idx);
        }
    }
    let g14 = group14_idx.expect("Group_14 node index");
    assert!(
        json_nodes[g14]["children"]
            .as_array()
            .is_some_and(|cs| cs.iter().any(|v| {
                v.as_u64()
                    .is_some_and(|i| json_nodes[i as usize]["mesh"].is_u64())
            })),
        "Group_14 should parent the exported mesh node"
    );
}

#[test]
fn glb_export_omits_empty_primitives_mesh_and_validates_cubicspline_step_scale() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "MorphedOnly".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    Command::SetMorphTargetDeltas {
        node_id,
        name: "Blink".into(),
        position_deltas: vec![(0, Vec3::new(0.0, 0.1, 0.0))],
        normal_deltas: vec![],
        replace: true,
    }
    .apply(&mut scene)
    .unwrap();

    Command::AddBone {
        name: "Root".into(),
        parent: None,
        position: Vec3::ZERO,
    }
    .apply(&mut scene)
    .unwrap();
    let bone_id = scene.character_rig.as_ref().unwrap().bones[0].id;
    Command::AddAnimationClip {
        name: "ScaleCubicStep".into(),
        duration_secs: 1.0,
    }
    .apply(&mut scene)
    .unwrap();
    let clip_idx = scene.character_rig.as_ref().unwrap().active_animation;
    for (t, s, interp) in [
        (
            0.0,
            Vec3::ONE,
            tessel_core::KeyframeInterpolation::CubicBezier {
                p1x: 0.42,
                p1y: 0.0,
                p2x: 0.58,
                p2y: 1.0,
            },
        ),
        (
            0.5,
            Vec3::splat(1.5),
            tessel_core::KeyframeInterpolation::Step,
        ),
        (1.0, Vec3::ONE, tessel_core::KeyframeInterpolation::Linear),
    ] {
        Command::SetAnimationKeyframe {
            clip_index: clip_idx,
            bone_id,
            keyframe: tessel_core::Keyframe {
                time_secs: t,
                rotation: glam::Quat::IDENTITY,
                translation: Vec3::ZERO,
                scale: s,
                interpolation: interp,
            },
        }
        .apply(&mut scene)
        .unwrap();
    }

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::default()).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).expect("GLB must be valid glTF 2.0");
    // Every exported mesh must have at least 1 primitive (no empty primitives: []).
    for mesh in parsed.meshes() {
        assert!(
            mesh.primitives().len() >= 1,
            "mesh {} must have >= 1 primitive",
            mesh.index()
        );
    }
    // For the CUBICSPLINE + mixed Step scale channel, output count must equal input count * 3.
    let scale_ch = parsed
        .animations()
        .flat_map(|a| a.channels())
        .find(|c| c.target().property() == gltf::animation::Property::Scale)
        .expect("scale channel");
    assert_eq!(
        scale_ch.sampler().interpolation(),
        gltf::animation::Interpolation::CubicSpline
    );
    assert_eq!(
        scale_ch.sampler().output().count(),
        scale_ch.sampler().input().count() * 3
    );
}

#[test]
fn gltf_export_is_byte_deterministic_across_repeated_runs() {
    let build_scene = || {
        let mut scene = SceneState::new();
        let mut history = tessel_core::HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: "RootGroup".into(),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let group_id = scene.selected_node.unwrap();

        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "HeroBody".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let mesh_id = scene.active_lowpoly_node().unwrap();
        history
            .execute(
                &mut scene,
                Command::SetNodeParent {
                    node_id: mesh_id,
                    parent: Some(group_id),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetMeshVertexColors {
                    node_id: mesh_id,
                    updates: vec![(0, [1.0, 0.25, 0.5, 1.0]), (1, [0.5, 0.75, 1.0, 1.0])],
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetMorphTargetDeltas {
                    node_id: mesh_id,
                    name: "Smile".into(),
                    position_deltas: vec![(0, Vec3::new(0.0, 0.05, 0.0))],
                    normal_deltas: vec![],
                    replace: true,
                },
            )
            .unwrap();
        history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
        scene
    };

    let scene_a = build_scene();
    let scene_b = build_scene();

    let (glb_a1, tris_a1) = export_glb_bytes(&scene_a, ExportPreset::Godot4).unwrap();
    let (glb_a2, tris_a2) = export_glb_bytes(&scene_a, ExportPreset::Godot4).unwrap();
    let (glb_b1, tris_b1) = export_glb_bytes(&scene_b, ExportPreset::Godot4).unwrap();

    assert_eq!(tris_a1, tris_a2);
    assert_eq!(tris_a1, tris_b1);
    assert_eq!(
        glb_a1, glb_a2,
        "repeated GLB export on same scene must be byte-identical"
    );
    assert_eq!(
        glb_a1, glb_b1,
        "GLB export on equivalent scenes must be byte-identical"
    );
}

#[test]
fn g1_glb_export_separates_unrigged_nodes_from_skinned_nodes() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Hero".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let hero_id = scene.selected_node.unwrap();

    Command::CreatePrimitiveMesh {
        name: "StaticTerrain".into(),
        kind: PrimitiveKind::Cube,
        size: 2.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let terrain_id = scene.selected_node.unwrap();

    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    Command::SetNodeRigSkinned {
        node_id: terrain_id,
        skinned: false,
    }
    .apply(&mut scene)
    .unwrap();

    // Mixed scene: Hero (skinned) + StaticTerrain (unrigged)
    let (glb, tris) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    assert_eq!(tris, 24);
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let skinned_nodes: Vec<_> = parsed
        .nodes()
        .filter(|n| n.mesh().is_some() && n.skin().is_some())
        .collect();
    let static_nodes: Vec<_> = parsed
        .nodes()
        .filter(|n| n.mesh().is_some() && n.skin().is_none())
        .collect();
    assert_eq!(skinned_nodes.len(), 1, "Hero must be exported as skinned");
    assert_eq!(
        static_nodes.len(),
        1,
        "StaticTerrain must be exported as a separate unskinned node"
    );
    let skinned_prim = skinned_nodes[0]
        .mesh()
        .unwrap()
        .primitives()
        .next()
        .unwrap();
    assert!(skinned_prim.get(&gltf::Semantic::Joints(0)).is_some());
    assert!(skinned_prim.get(&gltf::Semantic::Weights(0)).is_some());

    let static_prim = static_nodes[0].mesh().unwrap().primitives().next().unwrap();
    assert!(static_prim.get(&gltf::Semantic::Joints(0)).is_none());
    assert!(static_prim.get(&gltf::Semantic::Weights(0)).is_none());

    // All-unrigged scene: neither node should carry skin or JOINTS_0/WEIGHTS_0
    Command::SetNodeRigSkinned {
        node_id: hero_id,
        skinned: false,
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_all_static, tris_static) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    assert_eq!(tris_static, 24);
    let parsed_static = gltf::Gltf::from_slice(&glb_all_static).unwrap();
    assert_eq!(
        parsed_static.skins().count(),
        0,
        "all-unrigged export must not emit orphaned glTF skins"
    );
    for node in parsed_static.nodes() {
        assert!(
            node.skin().is_none(),
            "no node should carry skin when all scene objects are unrigged"
        );
        if let Some(mesh) = node.mesh() {
            for prim in mesh.primitives() {
                assert!(prim.get(&gltf::Semantic::Joints(0)).is_none());
                assert!(prim.get(&gltf::Semantic::Weights(0)).is_none());
            }
        }
    }

    // Backward-compatibility: legacy rig JSON without `unrigged_nodes` deserializes cleanly.
    let mut rig_json = serde_json::to_value(scene.character_rig.as_ref().unwrap()).unwrap();
    rig_json.as_object_mut().unwrap().remove("unrigged_nodes");
    let legacy_rig: tessel_core::CharacterRig = serde_json::from_value(rig_json).unwrap();
    assert!(legacy_rig.unrigged_nodes.is_empty());
    assert!(legacy_rig.should_skin_node(terrain_id));
}

#[test]
fn h1_glb_export_writes_hdr_emissive_transmission_and_ior_extensions() {
    // Legacy PaletteEntry & MeshMaterial JSON without H1 fields deserialize with safe defaults.
    let legacy_pal_json = r#"{"name":"Clay","color":{"r":200,"g":150,"b":100,"a":255},"roughness":0.8,"metallic":0.0,"emissive":0.0}"#;
    let legacy_pal: tessel_core::PaletteEntry = serde_json::from_str(legacy_pal_json).unwrap();
    assert_eq!(legacy_pal.transmission, 0.0);
    assert!((legacy_pal.ior - 1.5).abs() < 1e-6);

    let legacy_mat_json = r#"{"metallic":0.2,"roughness":0.6,"emissive":[0.5,0.0,0.0]}"#;
    let legacy_mat: tessel_core::MeshMaterial = serde_json::from_str(legacy_mat_json).unwrap();
    assert!((legacy_mat.emissive_intensity - 1.0).abs() < 1e-6);
    assert_eq!(legacy_mat.transmission, 0.0);
    assert!((legacy_mat.ior - 1.5).abs() < 1e-6);

    let mut scene = SceneState::new();
    let neon_idx = PaletteIndex::new(10).unwrap();
    let glass_idx = PaletteIndex::new(11).unwrap();
    let matte_idx = PaletteIndex::new(1).unwrap();

    // Configure glowing neon voxel palette slot & glass voxel palette slot.
    let mut neon = tessel_core::PaletteEntry::matte("NeonCyan", Rgba8::rgb(40, 220, 255));
    neon.emissive = 6.0;
    Command::SetPaletteEntry {
        index: neon_idx,
        entry: neon,
    }
    .apply(&mut scene)
    .unwrap();

    let mut glass = tessel_core::PaletteEntry::matte("Crystal", Rgba8::rgb(180, 235, 255));
    glass.transmission = 0.85;
    glass.ior = 1.45;
    Command::SetPaletteEntry {
        index: glass_idx,
        entry: glass,
    }
    .apply(&mut scene)
    .unwrap();

    Command::CreateVoxelVolume {
        name: "MixedVoxels".into(),
    }
    .apply(&mut scene)
    .unwrap();
    let vox_id = scene.selected_node.unwrap();
    Command::SetVoxels {
        node_id: vox_id,
        edits: vec![
            tessel_core::VoxelEdit {
                coord: VoxelCoord::new(0, 0, 0),
                color: Some(matte_idx),
            },
            tessel_core::VoxelEdit {
                coord: VoxelCoord::new(2, 0, 0),
                color: Some(neon_idx),
            },
            tessel_core::VoxelEdit {
                coord: VoxelCoord::new(4, 0, 0),
                color: Some(glass_idx),
            },
        ],
    }
    .apply(&mut scene)
    .unwrap();

    // Add two Low-Poly meshes with identical base PBR but different emissive_intensity so
    // MaterialKey deduplication must keep them as distinct materials.
    for (name, intensity) in [("LampLow", 2.0_f32), ("LampHigh", 8.5_f32)] {
        Command::CreatePrimitiveMesh {
            name: name.into(),
            kind: PrimitiveKind::Cube,
            size: 0.5,
            material: matte_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let nid = scene.selected_node.unwrap();
        Command::SetMeshMaterial {
            node_id: nid,
            material: tessel_core::MeshMaterial {
                emissive: [1.0, 0.5, 0.1],
                emissive_intensity: intensity,
                transmission: 0.25,
                ior: 1.6,
                ..Default::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
    }

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    // Validate GLB container and schema with gltf parser, and inspect raw JSON chunk for KHR extensions.
    let _parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let json_len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
    let json_val: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();

    // Verify conditional extensionsUsed contains all three H1 extensions (and NOT unlit).
    let ext_used = json_val["extensionsUsed"]
        .as_array()
        .expect("extensionsUsed must be present");
    let ext_names: Vec<&str> = ext_used.iter().filter_map(|v| v.as_str()).collect();
    assert!(ext_names.contains(&"KHR_materials_emissive_strength"));
    assert!(ext_names.contains(&"KHR_materials_transmission"));
    assert!(ext_names.contains(&"KHR_materials_ior"));
    assert!(!ext_names.contains(&"KHR_materials_unlit"));

    // 3 voxel palette material groups (matte, neon, glass) + 2 distinct LowPoly materials = 5 materials.
    let mats = json_val["materials"].as_array().unwrap();
    assert_eq!(
        mats.len(),
        5,
        "expected 3 palette groups + 2 distinct lowpoly materials, got {mats:?}"
    );

    // Verify emissiveStrength values (6.0 for neon voxel, 2.0 & 8.5 for lowpoly lamps).
    let strengths: Vec<f64> = mats
        .iter()
        .filter_map(|m| {
            m.get("extensions")?
                .get("KHR_materials_emissive_strength")?
                .get("emissiveStrength")?
                .as_f64()
        })
        .collect();
    assert!(strengths.iter().any(|&s| (s - 6.0).abs() < 1e-3));
    assert!(strengths.iter().any(|&s| (s - 2.0).abs() < 1e-3));
    assert!(strengths.iter().any(|&s| (s - 8.5).abs() < 1e-3));

    // Verify transmission & IOR extensions are populated.
    assert!(mats.iter().any(|m| {
        m.get("extensions")
            .and_then(|e| e.get("KHR_materials_transmission"))
            .and_then(|t| t.get("transmissionFactor"))
            .and_then(|v| v.as_f64())
            .is_some_and(|tf| (tf - 0.85).abs() < 1e-3)
    }));
    assert!(mats.iter().any(|m| {
        m.get("extensions")
            .and_then(|e| e.get("KHR_materials_ior"))
            .and_then(|t| t.get("ior"))
            .and_then(|v| v.as_f64())
            .is_some_and(|ior| (ior - 1.45).abs() < 1e-3)
    }));
}

#[test]
fn empty_scene_glb_returns_empty_canvas_instead_of_zero_length_buffer() {
    let scene = SceneState::default();
    assert!(matches!(
        export_glb_bytes(&scene, ExportPreset::Godot4),
        Err(crate::IoError::EmptyCanvas)
    ));
}

#[test]
fn c2b_glb_export_writes_safe_alpha_fallback_and_roundtrips_wrap_sss_and_dissolve_extras() {
    let mut scene = SceneState::default();
    let mut history = tessel_core::HistoryStack::new();
    let pal_idx = PaletteIndex::new(11).unwrap();
    let mut steam_pal = tessel_core::PaletteEntry::matte("SteamMist", Rgba8::rgb(230, 235, 240));
    steam_pal.fresnel_fade_power = 2.5;
    steam_pal.dissolve_noise_scale = 10.0;
    steam_pal.dissolve_threshold = 0.25;
    history
        .execute(
            &mut scene,
            Command::SetPaletteEntry {
                index: pal_idx,
                entry: steam_pal,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateVoxelVolume {
                name: "SteamCloud".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetVoxels {
                node_id: vox_id,
                edits: vec![tessel_core::VoxelEdit {
                    coord: VoxelCoord::new(0, 0, 0),
                    color: Some(pal_idx),
                }],
            },
        )
        .unwrap();

    // Organic low-poly mesh with Wrap/SSS + dissolve (AlphaMode::Opaque -> safe MASK fallback).
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "OrganicLeaf".into(),
                kind: PrimitiveKind::Sphere,
                size: 1.0,
                material: PaletteIndex::new(2).unwrap(),
            },
        )
        .unwrap();
    let leaf_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id: leaf_id,
                material: tessel_core::MeshMaterial {
                    wrap_sss_strength: 0.72,
                    sss_tint: [0.85, 0.95, 0.25],
                    dissolve_noise_scale: 14.0,
                    dissolve_threshold: 0.3,
                    ..Default::default()
                },
            },
        )
        .unwrap();

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).expect("C2b GLB export");
    let _gltf_doc = gltf::Gltf::from_slice(&glb).expect("GLB must remain valid glTF 2.0");
    let json_len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
    let root: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let mats = root["materials"].as_array().expect("materials array");

    // Steam palette group exports safe alphaMode="BLEND" + fresnel/dissolve extras.
    assert!(
        mats.iter().any(|m| {
            m.get("alphaMode").and_then(|v| v.as_str()) == Some("BLEND")
                && m.get("extras")
                    .and_then(|e| e.get("tessel_fresnel_fade_power"))
                    .and_then(|v| v.as_f64())
                    .is_some_and(|p| (p - 2.5).abs() < 1e-3)
        }),
        "fresnel_fade_power palette group must emit safe glTF alphaMode=BLEND + extras"
    );

    // OrganicLeaf exports safe alphaMode="MASK" + wrap_sss/sss_tint/dissolve extras.
    assert!(
        mats.iter().any(|m| {
            m.get("alphaMode").and_then(|v| v.as_str()) == Some("MASK")
                && m.get("extras")
                    .and_then(|e| e.get("tessel_wrap_sss_strength"))
                    .and_then(|v| v.as_f64())
                    .is_some_and(|w| (w - 0.72).abs() < 1e-3)
                && m.get("extras")
                    .and_then(|e| e.get("tessel_dissolve_threshold"))
                    .and_then(|v| v.as_f64())
                    .is_some_and(|t| (t - 0.3).abs() < 1e-3)
        }),
        "wrap_sss + dissolve mesh must emit safe glTF alphaMode=MASK + extras"
    );

    // Roundtrip GLB module import recovers C2b material extras cleanly.
    let imported = crate::mesh_io::import_glb_module_bytes(&glb, PaletteIndex::new(1).unwrap())
        .expect("import C2b GLB");
    assert!(
        imported.parts.iter().any(|p| {
            (p.mesh.material.wrap_sss_strength - 0.72).abs() < 1e-3
                && (p.mesh.material.dissolve_threshold - 0.3).abs() < 1e-3
                && (p.mesh.material.dissolve_noise_scale - 14.0).abs() < 1e-3
        }),
        "GLB roundtrip must preserve C2b extras into MeshMaterial"
    );
}

#[test]
fn d2b_billboard_glb_export_and_roundtrip_preserves_alpha_and_mode() {
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    scene.active_mode = tessel_core::AppMode::Poly;
    history
        .execute(
            &mut scene,
            Command::CreateBillboardMesh {
                name: "SteamBillboard".into(),
                params: tessel_core::BillboardParams {
                    width: 2.0,
                    height: 2.0,
                    style: tessel_core::BillboardStyle::CameraSpherical,
                    anchor: tessel_core::PrimitiveAnchor::Center,
                    material: PaletteIndex::new(2).unwrap(),
                    preset: tessel_core::BillboardTexturePreset::SoftPuff,
                    texture_size: 32,
                    ..tessel_core::BillboardParams::default()
                },
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();

    let (glb, _) =
        export_glb_bytes(&scene, ExportPreset::Godot4).expect("D2b billboard GLB export");
    let imported = crate::mesh_io::import_glb_module_bytes(&glb, PaletteIndex::new(1).unwrap())
        .expect("import billboard GLB");
    assert!(
        imported.parts.iter().any(|p| {
            p.mesh.material.billboard_mode == tessel_core::BillboardMode::Spherical
                && p.mesh.material.double_sided
                && p.mesh.material.alpha_mode == tessel_core::AlphaMode::Blend
                && p.mesh.texture.is_some()
        }),
        "GLB roundtrip must preserve billboard_mode, double_sided, alpha_mode, and alpha texture"
    );
}

#[test]
fn d2d_gi_lightmap_and_vertex_gi_glb_export_roundtrip() {
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    scene.active_mode = tessel_core::AppMode::Poly;
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "LitBox".into(),
                kind: PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(3).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();

    let baked = tessel_core::bake_mesh_maps_in_scene(
        &scene,
        node_id,
        &tessel_core::BakeParams {
            resolution: 32,
            samples: 8,
            max_distance: 2.0,
            bias: 1e-3,
            dilation_px: 2,
            maps: vec![
                tessel_core::BakeMapKind::Lightmap,
                tessel_core::BakeMapKind::VertexGi,
            ],
            max_triangles: None,
        },
        &tessel_core::GiBakeParams::default(),
    )
    .unwrap();
    let lm_tex = baked.lightmap.expect("baked lightmap");
    let vgi = baked.vertex_gi.expect("baked vertex_gi");

    history
        .execute(
            &mut scene,
            Command::SetMeshLightmap {
                node_id,
                lightmap: Some(lm_tex.clone()),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetMeshVertexColors {
                node_id,
                updates: vgi.into_iter().collect(),
            },
        )
        .unwrap();
    let mut mat = scene.lowpoly_meshes[&node_id].material;
    mat.lightmap_intensity = 1.45;
    history
        .execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id,
                material: mat,
            },
        )
        .unwrap();

    // 1. Untextured palette mesh with lightmap -> emits TEXCOORD_1 + embedded lightmap PNG + COLOR_0.
    let (glb_pal, _) =
        export_glb_bytes(&scene, ExportPreset::Godot4).expect("D2d palette+lightmap GLB export");
    let parsed_pal = gltf::Gltf::from_slice(&glb_pal).expect("valid GLB");
    let prim_pal = parsed_pal
        .meshes()
        .next()
        .unwrap()
        .primitives()
        .next()
        .unwrap();
    assert!(
        prim_pal.get(&gltf::Semantic::TexCoords(1)).is_some(),
        "palette-based mesh with lightmap must emit TEXCOORD_1"
    );
    assert!(
        prim_pal.get(&gltf::Semantic::Colors(0)).is_some(),
        "vertex_gi must export standard glTF COLOR_0"
    );
    let raw_glb = gltf::Glb::from_slice(&glb_pal).unwrap();
    let raw_json: Value = serde_json::from_slice(&raw_glb.json).unwrap();
    let mat0_extras = &raw_json["materials"][0]["extras"];
    assert_eq!(mat0_extras["tessel_lightmap_texture"]["texCoord"], 1);
    assert!(
        (mat0_extras["tessel_lightmap_intensity"]
            .as_f64()
            .unwrap_or(0.0)
            - 1.45)
            .abs()
            < 1e-3
    );

    // 2. Roundtrip GLB module import recovers lightmap texture, lightmap_intensity, and COLOR_0 vertex GI!
    let imported = crate::mesh_io::import_glb_module_bytes(&glb_pal, PaletteIndex::new(1).unwrap())
        .expect("import D2d GLB");
    let part = &imported.parts[0];
    assert_eq!(
        part.mesh.lightmap.as_ref().map(|t| (t.width, t.height)),
        Some((32, 32))
    );
    assert!((part.mesh.material.lightmap_intensity - 1.45).abs() < 1e-3);
    assert!(
        !part.mesh.vertex_colors.is_empty(),
        "roundtrip import must preserve vertex_gi COLOR_0"
    );

    // 3. Textured mesh with lightmap shares TEXCOORD_0 cleanly (no redundant TEXCOORD_1).
    history
        .execute(
            &mut scene,
            Command::FillMeshTexture {
                node_id,
                color: Rgba8::rgb(220, 220, 220),
            },
        )
        .unwrap();
    let (glb_tex, _) =
        export_glb_bytes(&scene, ExportPreset::Godot4).expect("D2d textured+lightmap GLB export");
    let raw_tex_glb = gltf::Glb::from_slice(&glb_tex).unwrap();
    let raw_tex_json: Value = serde_json::from_slice(&raw_tex_glb.json).unwrap();
    assert!(
        raw_tex_json["materials"][0]["extras"]["tessel_lightmap_texture"]
            .get("texCoord")
            .is_none(),
        "textured mesh lightmap shares TEXCOORD_0"
    );
}

#[test]
fn d3b_glb_export_preserves_palette_material_names_shared_mesh_instancing_lods_and_atlas() {
    use super::{export_glb_with_metadata, GlbExportOptions};

    // 1. Consistent palette slot material names + shared mesh instancing (`mesh_instances` & `DuplicateNode`).
    let mut scene = SceneState::new();
    let stone_idx = PaletteIndex::new(1).unwrap();
    let roof_idx = PaletteIndex::new(2).unwrap();
    Command::SetPaletteEntry {
        index: stone_idx,
        entry: tessel_core::PaletteEntry::matte("Stone Wall", Rgba8::rgb(140, 138, 132)),
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetPaletteEntry {
        index: roof_idx,
        entry: tessel_core::PaletteEntry::matte("Terracotta Roof", Rgba8::rgb(185, 88, 62)),
    }
    .apply(&mut scene)
    .unwrap();

    Command::CreatePrimitiveMesh {
        name: "WallPillar".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: stone_idx,
    }
    .apply(&mut scene)
    .unwrap();
    let pillar_id = scene.selected_node.unwrap();
    // Paint top face with roof_idx so one instanced mesh spans 2 named palette materials.
    Command::SetMeshFaceMaterials {
        node_id: pillar_id,
        face_ids: vec![tessel_core::FaceId(0)],
        material: roof_idx,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetMeshInstances {
        node_id: pillar_id,
        transforms: vec![
            tessel_core::Transform {
                translation: glam::Vec3::new(3.0, 0.0, 0.0),
                ..Default::default()
            },
            tessel_core::Transform {
                translation: glam::Vec3::new(6.0, 0.0, 0.0),
                ..Default::default()
            },
        ],
    }
    .apply(&mut scene)
    .unwrap();
    // Also duplicate node (shared Arc<PolyMesh>) to confirm linked-node instancing shares the same glTF mesh.
    Command::DuplicateNode {
        node_id: pillar_id,
        name: Some("WallPillarLinked".into()),
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, meta) = export_glb_with_metadata(&scene, GlbExportOptions::default(), None).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let mat_names: Vec<String> = parsed
        .materials()
        .filter_map(|m| m.name().map(str::to_string))
        .collect();
    assert!(
        mat_names.contains(&"Palette_001_Stone_Wall".to_string()),
        "missing named stone material: {mat_names:?}"
    );
    assert!(
        mat_names.contains(&"Palette_002_Terracotta_Roof".to_string()),
        "missing named roof material: {mat_names:?}"
    );
    // All 4 placed copies (master + 2 mesh_instances + 1 linked DuplicateNode) share ONE glTF mesh!
    assert_eq!(parsed.meshes().count(), 1);
    let mesh_node_count = parsed.nodes().filter(|n| n.mesh().is_some()).count();
    assert_eq!(mesh_node_count, 4);
    assert_eq!(meta.instanced_node_count, 3); // 1 linked Arc + 2 extra mesh_instances
    assert_eq!(meta.triangles, 12 * 4);

    // 2. Auto-LOD (`generate_lods: [1.0, 0.5, 0.25]`) embeds MSFT_lod + standalone sibling .glb files.
    let mut lod_scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "TowerDome".into(),
        kind: PrimitiveKind::Sphere,
        size: 2.0,
        material: stone_idx,
    }
    .apply(&mut lod_scene)
    .unwrap();
    let dome_id = lod_scene.selected_node.unwrap();
    Command::SmoothSubdivideMesh {
        node_id: dome_id,
        max_triangles: None,
    }
    .apply(&mut lod_scene)
    .unwrap();

    let dir = std::env::temp_dir().join("tessel_d3b_lod_export_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lod_opts = GlbExportOptions {
        generate_lods: vec![1.0, 0.5, 0.25],
        ..GlbExportOptions::default()
    };
    let report = crate::export_scene_to_dir_in_sandbox_with_glb_options(
        &lod_scene,
        &dir,
        "dome.glb",
        crate::ExportFormat::Glb,
        lod_opts,
        false,
    )
    .unwrap();
    assert_eq!(report.lod_outputs.len(), 3);
    let t0 = report.lod_outputs[0].triangles;
    let t1 = report.lod_outputs[1].triangles;
    let t2 = report.lod_outputs[2].triangles;
    assert!(t1 < t0, "expected LOD1 ({t1}) < LOD0 ({t0})");
    assert!(t2 < t1, "expected LOD2 ({t2}) < LOD1 ({t1})");
    assert!(dir.join("dome.glb").exists());
    assert!(dir.join("dome_lod1.glb").exists());
    assert!(dir.join("dome_lod2.glb").exists());

    let primary_bytes = std::fs::read(dir.join("dome.glb")).unwrap();
    let primary_glb = gltf::Glb::from_slice(&primary_bytes).unwrap();
    let primary_json: Value = serde_json::from_slice(&primary_glb.json).unwrap();
    let parsed_primary = gltf::Gltf::from_slice(&primary_bytes).unwrap();
    assert_eq!(parsed_primary.meshes().count(), 3); // LOD0 + LOD1 + LOD2
    assert!(primary_json["extensionsUsed"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str() == Some("MSFT_lod")));
    assert!(primary_json.get("extensionsRequired").is_none());
    let lod_meta = primary_json["nodes"][0]["extras"]["tessel_lods"]
        .as_array()
        .expect("tessel_lods metadata");
    assert_eq!(lod_meta.len(), 2);
    // Standalone LOD1 file parses cleanly.
    let lod1_bytes = std::fs::read(dir.join("dome_lod1.glb")).unwrap();
    assert!(gltf::Gltf::from_slice(&lod1_bytes).is_ok());
    let _ = std::fs::remove_dir_all(&dir);

    // 3. Texture Atlas Merging collapses 3 separate textured meshes (albedo + normal) into 1 material & 2 images.
    let mut atlas_scene = SceneState::new();
    for (idx, color) in [
        Rgba8::rgb(220, 60, 60),
        Rgba8::rgb(60, 220, 60),
        Rgba8::rgb(60, 60, 220),
    ]
    .into_iter()
    .enumerate()
    {
        Command::CreatePrimitiveMesh {
            name: format!("SmartProp_{idx}"),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: stone_idx,
        }
        .apply(&mut atlas_scene)
        .unwrap();
        let nid = atlas_scene.selected_node.unwrap();
        Command::SetNodeTransform {
            node_id: nid,
            transform: tessel_core::Transform {
                translation: glam::Vec3::new((idx as f32) * 2.5, 0.0, 0.0),
                ..Default::default()
            },
        }
        .apply(&mut atlas_scene)
        .unwrap();
        Command::ProjectMeshUvs {
            node_id: nid,
            mode: tessel_core::mesh::UvProjection::Box,
        }
        .apply(&mut atlas_scene)
        .unwrap();
        let mut rgba = Vec::with_capacity(32 * 32 * 4);
        let mut norm = Vec::with_capacity(32 * 32 * 4);
        for _ in 0..(32 * 32) {
            rgba.extend_from_slice(&[color.r, color.g, color.b, 255]);
            norm.extend_from_slice(&[128 + idx as u8 * 10, 128, 255, 255]);
        }
        Command::SetMeshTexture {
            node_id: nid,
            texture: Some(tessel_core::MeshTexture {
                width: 32,
                height: 32,
                rgba,
            }),
        }
        .apply(&mut atlas_scene)
        .unwrap();
        Command::SetMeshNormalMap {
            node_id: nid,
            normal_map: Some(tessel_core::MeshTexture {
                width: 32,
                height: 32,
                rgba: norm,
            }),
        }
        .apply(&mut atlas_scene)
        .unwrap();
    }

    let (unmerged_glb, unmerged_meta) =
        export_glb_with_metadata(&atlas_scene, GlbExportOptions::default(), None).unwrap();
    let parsed_unmerged = gltf::Gltf::from_slice(&unmerged_glb).unwrap();
    assert_eq!(unmerged_meta.material_count, 3);
    assert_eq!(parsed_unmerged.images().count(), 6); // 3 albedos + 3 normals

    let atlas_opts = GlbExportOptions {
        merge_texture_atlas: true,
        atlas_options: tessel_core::AtlasOptions {
            max_size: 512,
            padding_px: 2,
        },
        ..GlbExportOptions::default()
    };
    let (merged_glb, merged_meta) =
        export_glb_with_metadata(&atlas_scene, atlas_opts, None).unwrap();
    let parsed_merged = gltf::Gltf::from_slice(&merged_glb).unwrap();
    assert_eq!(merged_meta.atlas_merged_textures, 3);
    assert!(merged_meta.atlas_dimensions.is_some());
    assert_eq!(merged_meta.material_count, 1);
    assert_eq!(parsed_merged.materials().count(), 1);
    assert_eq!(parsed_merged.images().count(), 2); // 1 Albedo Atlas + 1 Normal Atlas!
}

#[test]
fn ar4_1_glb_exports_orm_roughness_map_and_rebaked_lod_normals() {
    use super::{export_glb_with_metadata, GlbExportOptions};
    use tessel_core::mesh::ops::{create_primitive, smooth_subdivide_mesh};
    use tessel_core::{
        generate_smart_material_texture, NodeKind, PaletteIndex, PrimitiveKind, Rgba8, SceneNode,
        SceneState, SmartMaterialNoiseKind, SmartMaterialParams, Transform,
    };

    let mut scene = SceneState::new();
    let mat = PaletteIndex::new(1).unwrap();
    let mut mesh = create_primitive(PrimitiveKind::Sphere, 1.0, mat);
    mesh = smooth_subdivide_mesh(&mesh).unwrap();
    mesh.smooth_shading = true;
    let mut sm_params = SmartMaterialParams::from_base(Rgba8::rgb(160, 150, 140));
    sm_params.resolution = 32;
    sm_params.samples = 8;
    sm_params.noise_kind = SmartMaterialNoiseKind::StoneGrain;
    sm_params.roughness_variation = 0.35;
    let sm = generate_smart_material_texture(&mesh, &sm_params).unwrap();
    mesh.texture = Some(sm.albedo);
    mesh.ao_map = sm.ao_map;
    mesh.roughness_map = sm.roughness_map;
    assert!(mesh.roughness_map.is_some());

    let nid = scene.allocate_node_id();
    scene.nodes.insert(
        nid,
        SceneNode {
            id: nid,
            name: "SmartStone".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    scene.lowpoly_meshes.insert(nid, mesh.share());

    let opts = GlbExportOptions {
        generate_lods: vec![1.0, 0.3],
        rebake_lod_normals: true,
        lod_normal_resolution: 64,
        ..GlbExportOptions::default()
    };
    let (glb, meta) = export_glb_with_metadata(&scene, opts, None).unwrap();
    assert_eq!(meta.embedded_lod_count, 1);

    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let lod0_mat = parsed
        .materials()
        .find(|m| {
            m.pbr_metallic_roughness()
                .metallic_roughness_texture()
                .is_some()
        })
        .expect(
            "LOD0 material must export ORM metallicRoughnessTexture when roughness_map is present",
        );
    let mr_info = lod0_mat
        .pbr_metallic_roughness()
        .metallic_roughness_texture()
        .unwrap();
    let occ_info = lod0_mat
        .occlusion_texture()
        .expect("matching ao_map must share packed ORM texture for occlusionTexture");
    assert_eq!(
        mr_info.texture().index(),
        occ_info.texture().index(),
        "AO and Roughness must share one packed ORM texture without duplication"
    );
    assert!(
        (lod0_mat.pbr_metallic_roughness().roughness_factor() - 1.0).abs() < 1e-5,
        "roughnessFactor must be 1.0 when ORM metallicRoughnessTexture carries per-texel roughness"
    );

    let lod1_mat = parsed
        .materials()
        .find(|m| {
            m.name()
                .is_some_and(|n| n.starts_with("TesselLodMaterial_"))
        })
        .expect("LOD1 material must be emitted when rebake_lod_normals is enabled");
    assert!(
        lod1_mat.normal_texture().is_some(),
        "re-baked LOD1 tangent-space normal map must be bound as normalTexture"
    );
}

#[test]
fn dp4_rv01_glb_export_voxel_rigid_default_vs_opt_in_smooth() {
    let mut scene = SceneState::new();
    Command::CreateVoxelVolume {
        name: "BlockProp".into(),
    }
    .apply(&mut scene)
    .unwrap();
    let vox_id = scene.selected_node.unwrap();
    Command::FillVoxelBox {
        node_id: vox_id,
        min: tessel_core::VoxelCoord::new(0, 0, 0),
        max: tessel_core::VoxelCoord::new(1, 3, 1),
        color: Some(PaletteIndex::new(1).unwrap()),
        hollow: false,
    }
    .apply(&mut scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();

    // 1. Unbound VoxelVolume exports unskinned (static) by default.
    let (glb_static, tris) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    assert!(tris > 0);
    let parsed_static = gltf::Gltf::from_slice(&glb_static).unwrap();
    assert_eq!(
        parsed_static.skins().count(),
        0,
        "unbound VoxelVolume must not emit auto-skinned glTF skin by default (RV-01)"
    );

    // 2. Rigidly-bound VoxelVolume exports skinned to its bound bone (1.0 rigid weight).
    let root_bone = scene.character_rig.as_ref().unwrap().bones[0].id;
    Command::BindNodeToBone {
        node_id: vox_id,
        bone_id: Some(root_bone),
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_rigid, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed_rigid = gltf::Gltf::from_slice(&glb_rigid).unwrap();
    assert_eq!(
        parsed_rigid.skins().count(),
        1,
        "rigidly-bound VoxelVolume must export with skeletal skinning"
    );

    // 3. Unbound VoxelVolume with explicit opt-in smooth skinning also exports skinned.
    Command::BindNodeToBone {
        node_id: vox_id,
        bone_id: None,
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetNodeRigSkinned {
        node_id: vox_id,
        skinned: true,
    }
    .apply(&mut scene)
    .unwrap();
    let (glb_smooth, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed_smooth = gltf::Gltf::from_slice(&glb_smooth).unwrap();
    assert_eq!(
        parsed_smooth.skins().count(),
        1,
        "explicit smooth opt-in VoxelVolume must export skinned"
    );
}

#[test]
fn d12_01_02_nan_morph_weight_sanitized_to_zero_and_empty_quantize_bounds() {
    // D12-02: Empty position slice returns zero bounds instead of q_min=u16::MAX > q_max=0.
    let (bytes, q_min, q_max) = super::quantize::quantize_positions_u16x4(&[], [0.0; 3], [1.0; 3]);
    assert!(bytes.is_empty());
    assert_eq!(q_min, [0, 0, 0]);
    assert_eq!(q_max, [0, 0, 0]);

    // D12-01: Non-finite morph default_weight must serialize as 0.0 (never JSON null).
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "MorphCube".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut scene)
    .unwrap();
    let id = scene.selected_node.unwrap();
    let mesh = tessel_core::PolyMesh::cow_mut(scene.lowpoly_meshes.get_mut(&id).unwrap());
    let mut deltas = std::collections::BTreeMap::new();
    deltas.insert(0, glam::Vec3::new(0.0, 0.25, 0.0));
    let morph = tessel_core::MorphTarget {
        name: "BrokenWeight".into(),
        deltas,
        normal_deltas: std::collections::BTreeMap::new(),
        default_weight: f32::NAN,
    };
    mesh.morphs.push(morph);

    let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    let first_mesh = parsed.meshes().next().expect("exported mesh");
    assert_eq!(first_mesh.weights(), Some([0.0f32].as_slice()));
}

#[test]
fn issue17_scoped_studio_rig_glb_export_excludes_static_trimesh_and_unrelated_groups() {
    let mut scene = SceneState::new();
    Command::SetStudioWorkspace(true).apply(&mut scene).unwrap();

    for (gp, name) in [
        ("group-scenes/highway", "Highway"),
        ("group-scenes/highway/circuit", "Circuit"),
        ("group-scenes/hero", "Hero"),
        ("group-scenes/hero/body", "Body"),
    ] {
        Command::CreateStudioGroup {
            group_path: tessel_core::GroupPath::new(gp).unwrap(),
            name: name.into(),
            type_file: tessel_core::GroupTypeFile::LowPoly,
            transform: tessel_core::Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
    }

    let circuit_gp = tessel_core::GroupPath::new("group-scenes/highway/circuit").unwrap();
    scene
        .render_refs
        .get_mut(&circuit_gp)
        .unwrap()
        .collision_profile = tessel_core::CollisionProfile::StaticTrimesh;

    Command::CreateInStudioChildGroup {
        child_group_path: circuit_gp.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "StaticRoad".into(),
            kind: PrimitiveKind::Cube,
            size: 10.0,
            material: PaletteIndex::new(1).unwrap(),
        }),
    }
    .apply(&mut scene)
    .unwrap();
    let road_id = scene.selected_node.unwrap();

    let hero_gp = tessel_core::GroupPath::new("group-scenes/hero/body").unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: hero_gp.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "HeroBody".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(2).unwrap(),
        }),
    }
    .apply(&mut scene)
    .unwrap();
    let hero_id = scene.selected_node.unwrap();

    Command::ApplyHumanoidRig.apply(&mut scene).unwrap();
    let rig = scene.character_rig.as_ref().unwrap();
    assert!(rig.should_skin_node_in_scene(&scene, hero_id));
    assert!(!rig.should_skin_node_in_scene(&scene, road_id));

    // Verify RigSkeletonPayload preserves skin_scope across bundle serialization roundtrip.
    let payload = crate::bundle::schema::RigSkeletonPayload::from_rig(rig);
    let json = serde_json::to_string(&payload).unwrap();
    let restored_payload: crate::bundle::schema::RigSkeletonPayload =
        serde_json::from_str(&json).unwrap();
    let restored_rig = restored_payload.into_rig(rig.animations.clone());
    assert_eq!(restored_rig.skin_scope, rig.skin_scope);
    assert!(restored_rig.should_skin_node_in_scene(&scene, hero_id));
    assert!(!restored_rig.should_skin_node_in_scene(&scene, road_id));

    // Verify standalone glTF 2.0 .glb parse-back with RigSkinScope:
    // 1 skinned primitive (HeroBody with JOINTS_0/WEIGHTS_0) and 1 static unskinned primitive (StaticProp).
    let mut glb_scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "StaticProp".into(),
        kind: PrimitiveKind::Cube,
        size: 10.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut glb_scene)
    .unwrap();
    let prop_id = glb_scene.selected_node.unwrap();

    Command::CreatePrimitiveMesh {
        name: "ScopedHero".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut glb_scene)
    .unwrap();
    let scoped_hero_id = glb_scene.selected_node.unwrap();

    let mut scoped_rig = tessel_core::CharacterRig::humanoid_template();
    scoped_rig.configure_scene_auto_skin_scope(
        &glb_scene,
        None,
        Some(&[scoped_hero_id]),
        true,
        false,
    );
    Command::SetCharacterRig {
        rig: Some(scoped_rig),
    }
    .apply(&mut glb_scene)
    .unwrap();
    assert!(glb_scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node_in_scene(&glb_scene, scoped_hero_id));
    assert!(!glb_scene
        .character_rig
        .as_ref()
        .unwrap()
        .should_skin_node_in_scene(&glb_scene, prop_id));

    let (glb, _) = export_glb_bytes(&glb_scene, ExportPreset::Godot4).unwrap();
    let parsed = gltf::Gltf::from_slice(&glb).unwrap();
    assert_eq!(parsed.skins().count(), 1, "scoped rig must export 1 skin");
    let mut skinned_prims = 0usize;
    let mut static_prims = 0usize;
    for node in parsed.nodes() {
        if let Some(mesh) = node.mesh() {
            for prim in mesh.primitives() {
                if node.skin().is_some() {
                    assert!(prim.get(&gltf::Semantic::Joints(0)).is_some());
                    assert!(prim.get(&gltf::Semantic::Weights(0)).is_some());
                    skinned_prims += 1;
                } else {
                    assert!(prim.get(&gltf::Semantic::Joints(0)).is_none());
                    assert!(prim.get(&gltf::Semantic::Weights(0)).is_none());
                    static_prims += 1;
                }
            }
        }
    }
    assert_eq!(
        skinned_prims, 1,
        "only ScopedHero primitive should be skinned"
    );
    assert_eq!(
        static_prims, 1,
        "StaticProp primitive must remain unskinned static geometry"
    );
}

#[test]
fn issue_19_obj_and_stl_exporters_expand_mesh_instances_matching_glb_triangle_count() {
    use super::{export_glb_with_metadata, GlbExportOptions};
    use crate::mesh_io::{export_obj_string, export_stl_bytes};
    use crate::ExportPreset;
    use glam::{Quat, Vec3};
    use tessel_core::{
        Command, MeshTexture, PaletteIndex, PrimitiveKind, Rgba8, SceneState, Transform,
    };

    let mut scene = SceneState::new();
    // 1. Untextured palette low-poly cube (12 tris) + 3 GPU mesh_instances = 48 tris.
    Command::CreatePrimitiveMesh {
        name: "InstancedPillar".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut scene)
    .unwrap();
    let pillar_id = scene.selected_node.unwrap();
    Command::SetMeshInstances {
        node_id: pillar_id,
        transforms: vec![
            Transform {
                translation: Vec3::new(3.0, 0.0, 0.0),
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_4),
                scale: Vec3::new(1.0, 2.0, 1.0),
            },
            Transform {
                translation: Vec3::new(6.0, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            Transform {
                translation: Vec3::new(-3.0, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::new(-1.0, 1.0, 1.0), // negative determinant mirror test
            },
        ],
    }
    .apply(&mut scene)
    .unwrap();

    // 2. Textured custom low-poly cube (12 tris) + 2 GPU mesh_instances = 36 tris.
    Command::CreatePrimitiveMesh {
        name: "TexturedCrate".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut scene)
    .unwrap();
    let crate_id = scene.selected_node.unwrap();
    Command::SetMeshTexture {
        node_id: crate_id,
        texture: Some(MeshTexture::solid(16, 16, Rgba8::rgb(200, 140, 80))),
    }
    .apply(&mut scene)
    .unwrap();
    Command::SetMeshInstances {
        node_id: crate_id,
        transforms: vec![
            Transform {
                translation: Vec3::new(0.0, 0.0, 4.0),
                ..Transform::default()
            },
            Transform {
                translation: Vec3::new(0.0, 0.0, 8.0),
                ..Transform::default()
            },
        ],
    }
    .apply(&mut scene)
    .unwrap();

    let (glb, glb_meta) =
        export_glb_with_metadata(&scene, GlbExportOptions::default(), None).unwrap();
    let parsed_glb = gltf::Gltf::from_slice(&glb).expect("valid GLB parse-back");
    assert!(parsed_glb.nodes().count() >= 5);
    assert_eq!(glb_meta.triangles, 84);

    let (obj_str, obj_tris) = export_obj_string(&scene, ExportPreset::ThreeJs).unwrap();
    let obj_face_lines = obj_str.lines().filter(|l| l.starts_with("f ")).count();
    assert_eq!(
        obj_tris, glb_meta.triangles,
        "OBJ triangle count must match GLB with GPU mesh_instances"
    );
    assert_eq!(obj_face_lines, 84);
    // Verify far instanced vertex coordinate (x ≈ 6.5) is present in OBJ output.
    assert!(
        obj_str.lines().any(|l| {
            l.strip_prefix("v ")
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|xs| xs.parse::<f32>().ok())
                .is_some_and(|x| x > 6.0)
        }),
        "OBJ must realize mesh_instance world transforms"
    );

    let (stl_bytes, stl_tris) = export_stl_bytes(&scene, ExportPreset::ThreeJs).unwrap();
    assert_eq!(
        stl_tris, glb_meta.triangles,
        "STL triangle count must match GLB with GPU mesh_instances"
    );
    let stl_header_tris = u32::from_le_bytes(stl_bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(stl_header_tris, 84);
    assert_eq!(stl_bytes.len(), 84 + 84 * 50);
}
