use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tessel_core::Transform;

use glam::Vec3;
use tessel_core::{
    BatchingMode, BoneId, CollisionProfile, Command, FrameIndex, GroupPath, GroupTypeFile,
    MeshTexture, NodeKind, OccluderRole, PaletteIndex, PixelCoord, PixelEdit, PrimitiveKind,
    RenderRefEntry, Rgba8, SceneState, SkinBinding, StudioRenderConfig, VoxelCoord,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::bundle::codec::{compress_zstd, decompress_zstd_bounded, encode_msgpack_named};
use crate::bundle::{
    convert_legacy_tessel, decode_studio_manifest_json, diagnose_studio_bundle_on_disk,
    inspect_bundle_kind, load_asset_bundle, load_modular_bundle, load_studio_bundle,
    repair_studio_bundle_on_disk, save_asset_bundle, save_modular_bundle, save_studio_bundle,
    save_studio_bundle_and_mark_clean, BundleKind, LegacyConversionOptions, SaveBundleOptions,
    STUDIO_MANIFEST_FILENAME,
};
use crate::error::IoError;
use crate::project::{save_tessel_project_atomic, save_tessel_project_with_thumbnail};

fn unique_test_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("tessel_mf2a_{tag}_{pid}_{id}"));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn mf2a_asset_bundle_roundtrip_mesh_texture_rig_animations_and_layout() {
    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Sports Coupe Body".into(),
        kind: PrimitiveKind::Cube,
        size: 1.5,
        material: PaletteIndex::new(3).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let mesh_id = scene.selected_node.unwrap();

    // Attach painted diffuse + normal map textures (exercises compact_rgba RLE & b64 under rmp_serde).
    let tex = MeshTexture::solid(64, 64, Rgba8::rgba(220, 40, 40, 255));
    Command::SetMeshTexture {
        node_id: mesh_id,
        texture: Some(tex),
    }
    .apply(&mut scene)
    .unwrap();
    let mut noisy = Vec::with_capacity(16 * 16 * 4);
    for i in 0..(16 * 16) {
        noisy.extend_from_slice(&[(i & 255) as u8, ((i * 11) & 255) as u8, 255, 255]);
    }
    Command::SetMeshNormalMap {
        node_id: mesh_id,
        normal_map: Some(MeshTexture {
            width: 16,
            height: 16,
            rgba: noisy,
        }),
    }
    .apply(&mut scene)
    .unwrap();

    // Add a full humanoid rig + animations.
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    let rig_anim_count = scene.character_rig.as_ref().unwrap().animations.len();
    assert!(rig_anim_count >= 1);

    let bundle_dir = unique_test_dir("asset_coupe.tessel");
    let thumb = vec![
        0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', // IHDR chunk (13 bytes)
        0x00, 0x00, 0x00, 0x01, // width = 1
        0x00, 0x00, 0x00, 0x01, // height = 1
        0x08, 0x06, 0x00, 0x00, 0x00, // 8-bit RGBA
    ];
    let opts = SaveBundleOptions::default()
        .with_asset_type_file(GroupTypeFile::MidPoly)
        .with_thumbnail(thumb.clone());

    let report = save_asset_bundle(&bundle_dir, &scene, &opts).unwrap();
    assert_eq!(report.kind, BundleKind::Asset);
    assert_eq!(report.commit_seq, 1);
    assert_eq!(report.written_groups, 1);
    assert_eq!(report.written_items, scene.nodes.len());
    assert_eq!(report.written_animations, rig_anim_count);

    // Verify exact directory structure mandated by §2.2.
    assert!(bundle_dir.join("meta").is_file());
    assert!(bundle_dir.join("thumbnail.png").is_file());
    assert!(bundle_dir.join("group-scene").is_dir());
    assert_eq!(
        fs::read_to_string(bundle_dir.join("group-scene/type_file")).unwrap(),
        "mid-poly\n"
    );
    assert!(bundle_dir.join("group-scene/rig").is_file());
    assert!(bundle_dir.join("group-scene/animations").is_dir());
    assert!(!bundle_dir.join("studio").exists());

    // Reload via primary modular loader and verify full fidelity.
    assert_eq!(inspect_bundle_kind(&bundle_dir).unwrap(), BundleKind::Asset);
    let loaded = load_modular_bundle(&bundle_dir).unwrap();
    assert_eq!(loaded.kind, BundleKind::Asset);
    assert_eq!(loaded.commit_seq, 1);
    assert_eq!(loaded.thumbnail_png.as_deref(), Some(thumb.as_slice()));
    assert_eq!(loaded.scene.nodes, scene.nodes);
    assert_eq!(loaded.scene.lowpoly_meshes, scene.lowpoly_meshes);
    let mut expected_rig = scene.character_rig.clone();
    expected_rig
        .as_mut()
        .unwrap()
        .validate_and_sanitize()
        .unwrap();
    assert_eq!(loaded.scene.character_rig, expected_rig);
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::single_asset_root()].type_file,
        GroupTypeFile::MidPoly
    );

    // Ensure next_node_id was synchronized cleanly so new allocations never collide.
    let mut loaded_scene = loaded.scene;
    let fresh_id = loaded_scene.allocate_node_id();
    assert!(!loaded_scene.nodes.contains_key(&fresh_id));

    let _ = fs::remove_dir_all(&bundle_dir);
}

#[test]
fn mf2a_asset_bundle_roundtrip_pixel_and_voxel_mediums() {
    // 1. Pixel asset bundle (exercises PixelLayer RLE under rmp_serde::to_vec_named).
    let mut px_scene = SceneState::new();
    Command::CreatePixelCanvas {
        name: "MenuSign".into(),
        width: 32,
        height: 16,
    }
    .apply(&mut px_scene)
    .unwrap();
    let px_id = px_scene.active_pixel_node().unwrap();
    let layer_id = px_scene.pixel_canvases[&px_id].frames[0].layers[0].id;
    Command::DrawPixels {
        node_id: px_id,
        frame: FrameIndex(0),
        layer_id,
        edits: vec![
            PixelEdit {
                coord: PixelCoord::new(0, 0),
                color: Some(PaletteIndex::new(2).unwrap()),
            },
            PixelEdit {
                coord: PixelCoord::new(31, 15),
                color: Some(PaletteIndex::new(5).unwrap()),
            },
        ],
    }
    .apply(&mut px_scene)
    .unwrap();

    let px_dir = unique_test_dir("pixel_sign.tessel");
    save_asset_bundle(&px_dir, &px_scene, &SaveBundleOptions::default()).unwrap();
    assert_eq!(
        fs::read_to_string(px_dir.join("group-scene/type_file")).unwrap(),
        "pixel\n"
    );
    let px_loaded = load_asset_bundle(&px_dir).unwrap();
    assert_eq!(px_loaded.scene.pixel_canvases, px_scene.pixel_canvases);
    let _ = fs::remove_dir_all(&px_dir);

    // 2. Voxel asset bundle.
    let mut vx_scene = SceneState::new();
    Command::CreateVoxelVolume {
        name: "Crate".into(),
    }
    .apply(&mut vx_scene)
    .unwrap();
    let vx_id = vx_scene.active_voxel_node().unwrap();
    Command::FillVoxelBox {
        node_id: vx_id,
        min: VoxelCoord::new(0, 0, 0),
        max: VoxelCoord::new(2, 2, 2),
        color: Some(PaletteIndex::new(6).unwrap()),
        hollow: false,
    }
    .apply(&mut vx_scene)
    .unwrap();

    let vx_dir = unique_test_dir("voxel_crate.tessel");
    save_asset_bundle(&vx_dir, &vx_scene, &SaveBundleOptions::default()).unwrap();
    assert_eq!(
        fs::read_to_string(vx_dir.join("group-scene/type_file")).unwrap(),
        "voxel\n"
    );
    let vx_loaded = load_asset_bundle(&vx_dir).unwrap();
    assert_eq!(vx_loaded.scene.voxel_volumes[&vx_id].voxel_count(), 27);
    let _ = fs::remove_dir_all(&vx_dir);
}

#[test]
fn mf2a_asset_bundle_rejects_child_group_mixed_medium_and_tampered_type_file() {
    // 1. Mixed medium in standalone .tessel must fail.
    let mut mixed = SceneState::new();
    Command::CreatePixelCanvas {
        name: "Sprite".into(),
        width: 8,
        height: 8,
    }
    .apply(&mut mixed)
    .unwrap();
    Command::CreatePrimitiveMesh {
        name: "Box".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut mixed)
    .unwrap();

    let mixed_dir = unique_test_dir("mixed_reject.tessel");
    assert!(matches!(
        save_asset_bundle(&mixed_dir, &mixed, &SaveBundleOptions::default()),
        Err(IoError::InvalidBundleLayout(_))
    ));
    let _ = fs::remove_dir_all(&mixed_dir);

    // 2. Valid .tessel with injected child-group directory must be rejected on load.
    let mut valid = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Chair".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut valid)
    .unwrap();

    let dir = unique_test_dir("child_reject.tessel");
    save_asset_bundle(&dir, &valid, &SaveBundleOptions::default()).unwrap();
    fs::create_dir_all(dir.join("group-scene/illegal_child_group")).unwrap();
    assert!(matches!(
        load_asset_bundle(&dir),
        Err(IoError::InvalidBundleLayout(_))
    ));

    // Remove illegal child-group, tamper type_file to forbidden "high-poly" -> rejected.
    fs::remove_dir_all(dir.join("group-scene/illegal_child_group")).unwrap();
    fs::write(dir.join("group-scene/type_file"), "high-poly\n").unwrap();
    assert!(matches!(
        load_asset_bundle(&dir),
        Err(IoError::InvalidFormat(_))
    ));

    // Tamper type_file to valid value disagreeing with meta.type_file -> rejected.
    fs::write(dir.join("group-scene/type_file"), "mid-poly\n").unwrap();
    assert!(matches!(
        load_asset_bundle(&dir),
        Err(IoError::InvalidBundleLayout(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}

fn build_multi_group_studio_scene() -> (SceneState, GroupPath, GroupPath, GroupPath, GroupPath) {
    let mut scene = SceneState::new();
    scene.studio_render_config = StudioRenderConfig::studio_default();
    scene.studio_workspace = true;

    let gp_showroom = GroupPath::studio_group("zona_f_showroom").unwrap();
    let gp_showroom_arch = gp_showroom.join("architecture").unwrap();
    let gp_coupe = gp_showroom.join("sports_coupe").unwrap();
    let gp_sign_main = GroupPath::studio_group("papan_menu_digital").unwrap();
    let gp_sign = gp_sign_main.join("screens").unwrap();
    let gp_voxel_main = GroupPath::studio_group("voxel_props").unwrap();
    let gp_voxel = gp_voxel_main.join("benches").unwrap();

    // Main Group 1: low-poly showroom + Child Group `architecture`
    Command::CreateStudioGroup {
        group_path: gp_showroom.clone(),
        name: "zona_f_showroom".into(),
        type_file: GroupTypeFile::LowPoly,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateStudioGroup {
        group_path: gp_showroom_arch.clone(),
        name: "architecture".into(),
        type_file: GroupTypeFile::LowPoly,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_showroom_arch.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "Lantai dan Dinding".into(),
            kind: PrimitiveKind::Cube,
            size: 8.0,
            material: PaletteIndex::new(2).unwrap(),
        }),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_showroom_arch.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "sports_coupe".into(),
            kind: PrimitiveKind::Cube,
            size: 0.5,
            material: PaletteIndex::new(4).unwrap(),
        }),
    }
    .apply(&mut scene)
    .unwrap();
    {
        let ref_showroom = scene.render_refs.get_mut(&gp_showroom_arch).unwrap();
        ref_showroom.zone_id = "floor_1_showroom".into();
        ref_showroom.connected_zones.insert("atrium".into());
        ref_showroom.occluder_role = OccluderRole::Occluder;
        ref_showroom.collision_profile = CollisionProfile::StaticTrimesh;
        ref_showroom.batching_mode = BatchingMode::StaticBatch;
        ref_showroom.macro_landmark = true;
        ref_showroom.set_world_aabb(Vec3::new(-4.0, 0.0, -4.0), Vec3::new(4.0, 4.0, 4.0));
    }

    // Child-group 1b: mid-poly sports_coupe with rig + animations.
    Command::CreateStudioGroup {
        group_path: gp_coupe.clone(),
        name: "sports_coupe".into(),
        type_file: GroupTypeFile::MidPoly,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    let coupe_root_id = scene.selected_node.unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_coupe.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "Body dan Roda".into(),
            kind: PrimitiveKind::Sphere,
            size: 2.0,
            material: PaletteIndex::new(5).unwrap(),
        }),
    }
    .apply(&mut scene)
    .unwrap();
    let coupe_id = scene.selected_node.unwrap();
    Command::ApplyBipedRig.apply(&mut scene).unwrap();
    if let Some(rig) = scene.character_rig.as_mut() {
        rig.bindings.push(SkinBinding {
            node_id: coupe_id,
            bone_id: BoneId(0),
        });
    }
    let rig_root_id = scene
        .nodes
        .iter()
        .find_map(|(&id, n)| (n.kind == tessel_core::NodeKind::RigRoot).then_some(id));
    if let Some(rr) = rig_root_id {
        if let Some(n) = scene.nodes.get_mut(&rr) {
            n.parent = Some(coupe_root_id);
        }
        scene
            .render_refs
            .get_mut(&gp_coupe)
            .unwrap()
            .member_node_ids
            .insert(rr);
    }
    {
        let ref_coupe = scene.render_refs.get_mut(&gp_coupe).unwrap();
        ref_coupe.zone_id = "floor_1_showroom".into();
        ref_coupe.occluder_role = OccluderRole::Occludee;
        ref_coupe.collision_profile = CollisionProfile::ConvexOrBox;
        ref_coupe.batching_mode = BatchingMode::Instanced;
        ref_coupe.view_range_override = Some([12.0, 35.0, 80.0]);
    }

    // Group 2: pixel papan_menu_digital -> screens.
    Command::CreateStudioGroup {
        group_path: gp_sign_main,
        name: "papan_menu_digital".into(),
        type_file: GroupTypeFile::Pixel,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateStudioGroup {
        group_path: gp_sign.clone(),
        name: "screens".into(),
        type_file: GroupTypeFile::Pixel,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_sign.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePixelCanvas {
            name: "Layar Promo".into(),
            width: 16,
            height: 16,
        }),
    }
    .apply(&mut scene)
    .unwrap();
    scene.render_refs.get_mut(&gp_sign).unwrap().zone_id = "floor_1_showroom".into();

    // Group 3: voxel props -> benches.
    Command::CreateStudioGroup {
        group_path: gp_voxel_main,
        name: "voxel_props".into(),
        type_file: GroupTypeFile::Voxel,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateStudioGroup {
        group_path: gp_voxel.clone(),
        name: "benches".into(),
        type_file: GroupTypeFile::Voxel,
        transform: Transform::default(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_voxel.clone(),
        parent_node: None,
        command: Box::new(Command::CreateVoxelVolume {
            name: "Kiosk Bench".into(),
        }),
    }
    .apply(&mut scene)
    .unwrap();
    let voxel_id = scene.active_voxel_node().unwrap();
    Command::FillVoxelBox {
        node_id: voxel_id,
        min: VoxelCoord::new(0, 0, 0),
        max: VoxelCoord::new(1, 0, 1),
        color: Some(PaletteIndex::new(7).unwrap()),
        hollow: false,
    }
    .apply(&mut scene)
    .unwrap();
    scene.render_refs.get_mut(&gp_voxel).unwrap().zone_id = "atrium".into();

    (scene, gp_showroom, gp_coupe, gp_sign, gp_voxel)
}

#[test]
fn mf2a_studio_bundle_roundtrip_cross_medium_child_groups_and_dirty_incremental_save() {
    let (mut scene, gp_showroom, gp_coupe, gp_sign, gp_voxel) = build_multi_group_studio_scene();
    let studio_dir = unique_test_dir("mall_kobar.tesselstudio");

    // 1. Initial full save and mark all groups clean.
    let rep1 =
        save_studio_bundle_and_mark_clean(&studio_dir, &mut scene, &SaveBundleOptions::default())
            .unwrap();
    assert_eq!(rep1.kind, BundleKind::Studio);
    assert_eq!(rep1.commit_seq, 1);
    assert_eq!(rep1.written_groups, 7);
    assert_eq!(rep1.skipped_groups, 0);
    assert_eq!(rep1.written_items, scene.nodes.len());
    assert!(scene.render_refs.values().all(|r| !r.dirty));

    // Verify exact §2.3 on-disk structure.
    assert!(studio_dir.join("studio/config").is_file());
    assert!(studio_dir.join("studio/ref").is_file());
    assert_eq!(
        fs::read_to_string(studio_dir.join("group-scenes/zona_f_showroom/type_file")).unwrap(),
        "low-poly\n"
    );
    assert_eq!(
        fs::read_to_string(studio_dir.join("group-scenes/zona_f_showroom/sports_coupe/type_file"))
            .unwrap(),
        "mid-poly\n"
    );
    assert!(studio_dir
        .join("group-scenes/zona_f_showroom/sports_coupe/rig")
        .is_file());
    assert!(studio_dir
        .join("group-scenes/zona_f_showroom/sports_coupe/animations")
        .is_dir());
    assert_eq!(
        fs::read_to_string(studio_dir.join("group-scenes/papan_menu_digital/type_file")).unwrap(),
        "pixel\n"
    );
    assert_eq!(
        fs::read_to_string(studio_dir.join("group-scenes/voxel_props/type_file")).unwrap(),
        "voxel\n"
    );

    // 2. Reload via primary modular loader & verify every field roundtrips identically.
    assert_eq!(
        inspect_bundle_kind(&studio_dir).unwrap(),
        BundleKind::Studio
    );
    let loaded = load_modular_bundle(&studio_dir).unwrap();
    assert_eq!(loaded.kind, BundleKind::Studio);
    assert_eq!(loaded.commit_seq, 1);
    assert_eq!(
        loaded.scene.studio_render_config,
        scene.studio_render_config
    );
    assert_eq!(loaded.scene.render_refs, scene.render_refs);
    assert_eq!(loaded.scene.nodes, scene.nodes);
    assert_eq!(loaded.scene.lowpoly_meshes, scene.lowpoly_meshes);
    assert_eq!(loaded.scene.pixel_canvases, scene.pixel_canvases);
    assert_eq!(
        loaded.scene.voxel_volumes.keys().collect::<Vec<_>>(),
        scene.voxel_volumes.keys().collect::<Vec<_>>()
    );
    for (vid, orig_vol) in &scene.voxel_volumes {
        let loaded_vol = &loaded.scene.voxel_volumes[vid];
        assert_eq!(loaded_vol.voxel_count(), orig_vol.voxel_count());
        assert_eq!(loaded_vol.chunks(), orig_vol.chunks());
    }
    let mut expected_rig = scene.character_rig.clone();
    expected_rig
        .as_mut()
        .unwrap()
        .validate_and_sanitize()
        .unwrap();
    assert_eq!(loaded.scene.character_rig, expected_rig);

    // 3. Re-save with NO changes (default content-hash mode): 0 items & 0 animations rewritten!
    let rep2 = save_studio_bundle(&studio_dir, &scene, &SaveBundleOptions::default()).unwrap();
    assert_eq!(rep2.commit_seq, 2);
    assert_eq!(rep2.written_items, 0);
    assert_eq!(rep2.skipped_items, scene.nodes.len());
    assert_eq!(rep2.written_animations, 0);
    assert_eq!(rep2.skipped_groups, 7);

    // 4. Mutate ONLY `voxel_props`, mark ONLY `voxel_props` dirty, save with O(1) incremental_dirty_only().
    let vx_id = scene.active_voxel_node().unwrap();
    Command::FillVoxelBox {
        node_id: vx_id,
        min: VoxelCoord::new(0, 1, 0),
        max: VoxelCoord::new(1, 1, 1),
        color: Some(PaletteIndex::new(8).unwrap()),
        hollow: false,
    }
    .apply(&mut scene)
    .unwrap();
    scene.render_refs.get_mut(&gp_voxel).unwrap().dirty = true;

    let rep3 = save_studio_bundle_and_mark_clean(
        &studio_dir,
        &mut scene,
        &SaveBundleOptions::incremental_dirty_only(),
    )
    .unwrap();
    assert_eq!(rep3.commit_seq, 3);
    assert_eq!(rep3.written_groups, 1);
    assert_eq!(rep3.skipped_groups, 6);
    assert_eq!(rep3.written_items, 1);
    assert_eq!(rep3.skipped_items, scene.nodes.len() - 1);

    // Verify mutated voxel survived reload while untouched groups stayed intact.
    let loaded_after_edit = load_studio_bundle(&studio_dir).unwrap();
    assert_eq!(
        loaded_after_edit.scene.voxel_volumes[&vx_id].voxel_count(),
        8
    );
    assert!(loaded_after_edit
        .scene
        .render_refs
        .contains_key(&gp_showroom));
    assert!(loaded_after_edit.scene.render_refs.contains_key(&gp_coupe));
    assert!(loaded_after_edit.scene.render_refs.contains_key(&gp_sign));

    // 5. Remove `voxel_props` group subtree & node -> post-commit GC removes stale files & directory.
    let gp_voxel_main = gp_voxel.parent().unwrap();
    let voxel_child_root = scene.render_refs[&gp_voxel].root_node_id.unwrap();
    let voxel_main_root = scene.render_refs[&gp_voxel_main].root_node_id.unwrap();
    scene.render_refs.remove(&gp_voxel);
    scene.render_refs.remove(&gp_voxel_main);
    scene.nodes.remove(&vx_id);
    scene.nodes.remove(&voxel_child_root);
    scene.nodes.remove(&voxel_main_root);
    scene.voxel_volumes.remove(&vx_id);
    let rep4 = save_studio_bundle(&studio_dir, &scene, &SaveBundleOptions::default()).unwrap();
    assert_eq!(rep4.commit_seq, 4);
    assert!(rep4.removed_files >= 2);
    assert!(!studio_dir.join("group-scenes/voxel_props").exists());

    let loaded_after_gc = load_studio_bundle(&studio_dir).unwrap();
    assert!(!loaded_after_gc.scene.render_refs.contains_key(&gp_voxel));
    assert!(!loaded_after_gc.scene.nodes.contains_key(&vx_id));

    let _ = fs::remove_dir_all(&studio_dir);
}

#[test]
fn mf2a_primary_loader_rejects_legacy_v1_and_v2_zip_archives() {
    let dir = unique_test_dir("legacy_reject");
    fs::create_dir_all(&dir).unwrap();

    // 1. Legacy v2 ZIP+JSON archive written by `save_tessel_project_atomic`.
    let scene = SceneState::new();
    let v2_path = dir.join("old_v2.tessel");
    save_tessel_project_atomic(&v2_path, &scene).unwrap();
    assert!(matches!(
        inspect_bundle_kind(&v2_path),
        Err(IoError::LegacyFormatRequiresConverter { schema_version: 2 })
    ));
    assert!(matches!(
        load_modular_bundle(&v2_path),
        Err(IoError::LegacyFormatRequiresConverter { schema_version: 2 })
    ));

    // 2. Legacy v1 ZIP+JSON archive.
    let v1_path = dir.join("old_v1.tessel");
    let scene_json = serde_json::to_vec(&scene).unwrap();
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(br#"{"format":"tessel-project","schema_version":1,"app_version":"0.1.0"}"#)
            .unwrap();
        zip.start_file("scene.json", opts).unwrap();
        zip.write_all(&scene_json).unwrap();
        zip.finish().unwrap();
    }
    fs::write(&v1_path, buf.into_inner()).unwrap();
    assert!(matches!(
        load_modular_bundle(&v1_path),
        Err(IoError::LegacyFormatRequiresConverter { schema_version: 1 })
    ));

    // 3. Ambiguous directory containing both `meta` and `studio/ref` must be rejected.
    let hybrid_dir = dir.join("hybrid_invalid");
    fs::create_dir_all(hybrid_dir.join("studio")).unwrap();
    fs::write(hybrid_dir.join("meta"), b"x").unwrap();
    fs::write(hybrid_dir.join("studio/ref"), b"y").unwrap();
    assert!(matches!(
        load_modular_bundle(&hybrid_dir),
        Err(IoError::InvalidBundleLayout(_))
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mf2a_parallel_decode_many_groups_is_deterministic_and_zstd_bomb_fails_closed() {
    // 1. Parallel decode across 8 MainGroups x ChildGroup x 6 items = 64 nodes (48 meshes + 16 group anchors).
    let mut scene = SceneState::new();
    scene.studio_render_config = StudioRenderConfig::studio_default();
    scene.studio_workspace = true;
    for g in 0..8 {
        let main_gp = GroupPath::studio_group(&format!("zone_{g}")).unwrap();
        let child_gp = main_gp.join("props").unwrap();
        Command::CreateStudioGroup {
            group_path: main_gp,
            name: format!("zone_{g}"),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateStudioGroup {
            group_path: child_gp.clone(),
            name: "props".into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        scene.render_refs.get_mut(&child_gp).unwrap().zone_id = format!("z{g}");
        for i in 0..6 {
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: format!("Prop_{g}_{i}"),
                    kind: PrimitiveKind::Cube,
                    size: 0.5 + (i as f32) * 0.1,
                    material: PaletteIndex::new(((g + i) % 12 + 1) as u8).unwrap(),
                }),
            }
            .apply(&mut scene)
            .unwrap();
        }
    }

    let bundle_dir = unique_test_dir("parallel_48.tesselstudio");
    save_modular_bundle(
        &bundle_dir,
        BundleKind::Studio,
        &scene,
        &SaveBundleOptions::autosave(),
    )
    .unwrap();

    let first = load_modular_bundle(&bundle_dir).unwrap();
    let second = load_modular_bundle(&bundle_dir).unwrap();
    assert_eq!(first.scene.lowpoly_meshes.len(), 48);
    assert_eq!(first.scene.nodes.len(), 64);
    assert_eq!(first.scene, second.scene);
    assert_eq!(first.scene.lowpoly_meshes, scene.lowpoly_meshes);

    let _ = fs::remove_dir_all(&bundle_dir);

    // 2. Zstd decompression bomb protection: 512 KiB of zeroes compresses to tiny bytes,
    //    must fail closed when decoded under a 4 KiB cap.
    let zeros = vec![0u8; 512 * 1024];
    let tiny_zstd = compress_zstd(&zeros, 3).unwrap();
    assert!(tiny_zstd.len() < 1024);
    assert!(matches!(
        decompress_zstd_bounded(&tiny_zstd, 4096),
        Err(IoError::PayloadTooLarge(_))
    ));

    // 3. Verify named MessagePack preserves field names on wire (schema evolution resilience).
    let named = encode_msgpack_named(&StudioRenderConfig::studio_default()).unwrap();
    let wire_str = String::from_utf8_lossy(&named);
    assert!(wire_str.contains("structural_clay_only"));
    assert!(wire_str.contains("near_max_m"));
    assert!(wire_str.contains("fog_height_falloff"));
}

#[test]
fn mf2b_convert_single_medium_legacy_creates_bak_cleans_palette_and_loads_v3_asset() {
    let work_dir = unique_test_dir("mf2b_single");
    fs::create_dir_all(&work_dir).unwrap();
    let legacy_path = work_dir.join("hero_voxel.tessel");

    let mut scene = SceneState::new();
    Command::CreateVoxelVolume {
        name: "HeroBrick".into(),
    }
    .apply(&mut scene)
    .unwrap();
    let vox_id = scene.active_voxel_node().unwrap();
    // Use an unpopulated palette index (42) to exercise dangling palette repair,
    // while leaving unused default slots (1..=3, 5..=8) to exercise unused pruning.
    let dangling_idx = PaletteIndex::new(42).unwrap();
    Command::SetVoxels {
        node_id: vox_id,
        edits: vec![tessel_core::VoxelEdit {
            coord: VoxelCoord::new(0, 0, 0),
            color: Some(dangling_idx),
        }],
    }
    .apply(&mut scene)
    .unwrap();

    let thumb = vec![
        0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', // IHDR chunk (13 bytes)
        0x00, 0x00, 0x00, 0x01, // width = 1
        0x00, 0x00, 0x00, 0x01, // height = 1
        0x08, 0x06, 0x00, 0x00, 0x00, // 8-bit RGBA
    ];
    save_tessel_project_with_thumbnail(&legacy_path, &scene, Some(&thumb)).unwrap();
    let original_bytes = fs::read(&legacy_path).unwrap();

    // Primary modular loader must still reject the legacy file before conversion.
    assert!(matches!(
        load_modular_bundle(&legacy_path),
        Err(IoError::LegacyFormatRequiresConverter { schema_version: 2 })
    ));

    let report =
        convert_legacy_tessel(&legacy_path, None, &LegacyConversionOptions::default()).unwrap();

    assert_eq!(report.source_schema_version, 2);
    assert_eq!(report.target_kind, BundleKind::Asset);
    assert_eq!(report.output_path, legacy_path);
    assert_eq!(
        report.assigned_groups,
        vec![(GroupPath::single_asset_root(), GroupTypeFile::Voxel)]
    );
    assert_eq!(report.repaired_palette_entries, 1);
    assert!(report.pruned_palette_entries >= 6);

    let bak_path = report.backup_path.as_ref().unwrap();
    assert!(bak_path.is_file());
    assert_eq!(fs::read(bak_path).unwrap(), original_bytes);

    // Converted path is now a valid v3 directory bundle loadable by `load_modular_bundle`.
    assert!(legacy_path.is_dir());
    let loaded = load_modular_bundle(&legacy_path).unwrap();
    assert_eq!(loaded.kind, BundleKind::Asset);
    assert_eq!(loaded.thumbnail_png.as_deref(), Some(thumb.as_slice()));
    assert!(loaded.scene.palette.get(dangling_idx).is_some());
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::single_asset_root()].type_file,
        GroupTypeFile::Voxel
    );

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn mf2b_convert_mixed_medium_legacy_splits_into_studio_group_scenes() {
    let work_dir = unique_test_dir("mf2b_mixed");
    fs::create_dir_all(&work_dir).unwrap();
    let legacy_path = work_dir.join("mixed_diorama.tessel");

    let mut scene = SceneState::new();
    Command::CreatePixelCanvas {
        name: "Signage".into(),
        width: 8,
        height: 8,
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreateVoxelVolume {
        name: "Terrain".into(),
    }
    .apply(&mut scene)
    .unwrap();
    Command::CreatePrimitiveMesh {
        name: "Pillar".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(3).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();

    save_tessel_project_atomic(&legacy_path, &scene).unwrap();
    let original_bytes = fs::read(&legacy_path).unwrap();

    let report =
        convert_legacy_tessel(&legacy_path, None, &LegacyConversionOptions::default()).unwrap();

    assert_eq!(report.target_kind, BundleKind::Studio);
    assert_eq!(
        report.output_path,
        work_dir.join("mixed_diorama.tesselstudio")
    );
    assert_eq!(report.assigned_groups.len(), 3);
    assert!(!legacy_path.exists());

    let bak_path = report.backup_path.as_ref().unwrap();
    assert!(bak_path.is_file());
    assert_eq!(fs::read(bak_path).unwrap(), original_bytes);

    let loaded = load_modular_bundle(&report.output_path).unwrap();
    assert_eq!(loaded.kind, BundleKind::Studio);
    assert!(tessel_core::validate_studio_hierarchy(&loaded.scene).is_ok());
    // 3 objects + 3 MainGroup anchors + 3 ChildGroup anchors = 9 nodes.
    assert_eq!(loaded.scene.nodes.len(), 9);
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::new("group-scenes/pixel_assets/pixel_items").unwrap()]
            .type_file,
        GroupTypeFile::Pixel
    );
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::new("group-scenes/voxel_assets/voxel_items").unwrap()]
            .type_file,
        GroupTypeFile::Voxel
    );
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::new("group-scenes/poly_assets/poly_items").unwrap()]
            .type_file,
        GroupTypeFile::LowPoly
    );

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn mf2b_convert_v1_preserves_existing_bak_and_rejects_non_legacy() {
    let work_dir = unique_test_dir("mf2b_v1_bak");
    fs::create_dir_all(&work_dir).unwrap();
    let legacy_path = work_dir.join("v1_mesh.tessel");
    let pre_existing_bak = work_dir.join("v1_mesh.tessel.bak");
    fs::write(&pre_existing_bak, b"existing-backup").unwrap();

    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Crate".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(br#"{"format":"tessel-project","schema_version":1,"app_version":"1.0.0"}"#)
            .unwrap();
        zip.start_file("scene.json", opts).unwrap();
        zip.write_all(&serde_json::to_vec(&scene).unwrap()).unwrap();
        zip.finish().unwrap();
    }
    fs::write(&legacy_path, cursor.into_inner()).unwrap();

    let report =
        convert_legacy_tessel(&legacy_path, None, &LegacyConversionOptions::default()).unwrap();
    assert_eq!(report.source_schema_version, 1);
    assert_eq!(
        report.backup_path,
        Some(work_dir.join("v1_mesh.tessel.bak.1"))
    );
    assert_eq!(fs::read(&pre_existing_bak).unwrap(), b"existing-backup");

    // Converting an already-v3 directory bundle must fail cleanly with InvalidFormat.
    assert!(matches!(
        convert_legacy_tessel(&legacy_path, None, &LegacyConversionOptions::default()),
        Err(IoError::InvalidFormat(_))
    ));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn mf3_contextual_tessel_import_remaps_ids_and_palette_supports_child_group_and_undo_redo() {
    use crate::bundle::{
        import_module_into_scene, ContextualGroupPlacement, ImportedSourceKind,
        ModuleImportOptions, ModuleImportTarget,
    };
    use tessel_core::{HistoryStack, PaletteEntry, Transform};

    let work_dir = unique_test_dir("mf3_contextual_tessel");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. Author standalone `.tessel` asset ("sports_coupe.tessel") with a custom neon palette slot
    //    on index 4 (deliberately colliding with default studio Amber at index 4) + MidPoly tier + rig.
    let mut car_scene = SceneState::new();
    let custom_red_idx = PaletteIndex::new(4).unwrap();
    let mut custom_red = PaletteEntry::matte("RacingCrimson", Rgba8::rgb(235, 18, 34));
    custom_red.metallic = 0.7;
    custom_red.roughness = 0.25;
    Command::SetPaletteEntry {
        index: custom_red_idx,
        entry: custom_red.clone(),
    }
    .apply(&mut car_scene)
    .unwrap();
    Command::CreatePrimitiveMesh {
        name: "CoupeBody".into(),
        kind: PrimitiveKind::Cube,
        size: 1.2,
        material: custom_red_idx,
    }
    .apply(&mut car_scene)
    .unwrap();
    let car_mesh_id = car_scene.selected_node.unwrap();
    Command::SetMeshTexture {
        node_id: car_mesh_id,
        texture: Some(MeshTexture::solid(16, 16, Rgba8::rgb(235, 18, 34))),
    }
    .apply(&mut car_scene)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut car_scene).unwrap();

    let car_bundle_path = work_dir.join("sports_coupe.tessel");
    save_asset_bundle(
        &car_bundle_path,
        &car_scene,
        &SaveBundleOptions::default().with_asset_type_file(GroupTypeFile::MidPoly),
    )
    .unwrap();

    // 2. Build a `.tesselstudio` workspace with a LowPoly showroom group.
    let mut studio = SceneState::new();
    let mut history = HistoryStack::new();
    let orig_studio_slot4 = studio.palette.get(custom_red_idx).unwrap().clone();
    let showroom_gp = GroupPath::studio_group("zona_f_showroom").unwrap();
    let showroom_floor_gp = showroom_gp.join("floor_shell").unwrap();
    history
        .execute(
            &mut studio,
            Command::CreateStudioGroup {
                group_path: showroom_gp.clone(),
                name: "ShowroomRoot".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform {
                    translation: Vec3::new(10.0, 0.0, 0.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    let showroom_root = studio.selected_node.unwrap();
    history
        .execute(
            &mut studio,
            Command::CreateStudioGroup {
                group_path: showroom_floor_gp.clone(),
                name: "FloorShell".into(),
                type_file: GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut studio,
            Command::CreateInStudioChildGroup {
                child_group_path: showroom_floor_gp.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "ShowroomFloor".into(),
                    kind: PrimitiveKind::Cube,
                    size: 8.0,
                    material: custom_red_idx,
                }),
            },
        )
        .unwrap();
    let mut floor_ref = studio.render_refs[&showroom_floor_gp].clone();
    floor_ref.occluder_role = OccluderRole::Occluder;
    floor_ref.collision_profile = CollisionProfile::StaticTrimesh;
    history
        .execute(&mut studio, Command::UpsertRenderRef(floor_ref))
        .unwrap();

    // 3. Auto placement WITH NO selected node -> Opsi 1: creates new Main Group
    //    `group-scenes/sports_coupe` AND Child Group `group-scenes/sports_coupe/sports_coupe`
    //    wrapping all imported objects (strict `MainGroup -> ChildGroup -> Object`, `SO1`).
    studio.selected_node = None;
    let main_report = import_module_into_scene(
        &mut studio,
        Some(&mut history),
        &car_bundle_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            placement: ContextualGroupPlacement::Auto,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(main_report.source_kind, ImportedSourceKind::TesselAsset);
    assert_eq!(
        main_report.main_group_path.as_ref().map(GroupPath::as_str),
        Some("group-scenes/sports_coupe")
    );
    assert!(main_report.created_main_group);
    assert_eq!(
        main_report.group_path.as_str(),
        "group-scenes/sports_coupe/sports_coupe"
    );
    assert!(main_report.is_child_group);
    assert_eq!(main_report.type_file, GroupTypeFile::MidPoly);
    assert!(main_report.imported_rig);
    assert!(main_report.animation_count >= 2);
    let created_main_id = main_report.main_group_node_id.unwrap();
    let created_child_id = main_report.root_node_id.unwrap();
    assert_eq!(studio.nodes[&created_main_id].kind, NodeKind::Group);
    assert_eq!(studio.nodes[&created_main_id].parent, None);
    assert_eq!(studio.nodes[&created_child_id].kind, NodeKind::Group);
    assert_eq!(
        studio.nodes[&created_child_id].parent,
        Some(created_main_id)
    );
    // Original studio slot 4 (Amber) must NEVER be clobbered; RacingCrimson remapped to a new free slot!
    assert_eq!(
        studio.palette.get(custom_red_idx).unwrap(),
        &orig_studio_slot4
    );
    let remapped_slot = main_report.palette_remap[&custom_red_idx];
    assert_ne!(remapped_slot, custom_red_idx);
    assert_eq!(studio.palette.get(remapped_slot).unwrap(), &custom_red);
    let imported_mesh_id = main_report
        .allocated_node_ids
        .iter()
        .copied()
        .find(|id| studio.lowpoly_meshes.contains_key(id))
        .unwrap();
    assert_eq!(
        studio.nodes[&imported_mesh_id].parent,
        Some(created_child_id)
    );
    assert_eq!(
        studio.lowpoly_meshes[&imported_mesh_id].faces[0].material,
        remapped_slot
    );

    // Undo cleanly removes imported Main Group, Child Group, nodes, rig, and newly allocated palette slot!
    history.undo(&mut studio).unwrap();
    assert!(!studio.render_refs.contains_key(&main_report.group_path));
    assert!(!studio
        .render_refs
        .contains_key(main_report.main_group_path.as_ref().unwrap()));
    assert!(studio.character_rig.is_none());
    assert!(studio.palette.get(remapped_slot).is_none());

    // 4. Auto placement WITH `showroom_root` selected -> automatically creates `child-group`
    //    `group-scenes/zona_f_showroom/sports_coupe` isolated to `mid-poly` inside `low-poly` parent!
    studio.selected_node = Some(showroom_root);
    let child_report = import_module_into_scene(
        &mut studio,
        Some(&mut history),
        &car_bundle_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            placement: ContextualGroupPlacement::Auto,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        child_report.group_path.as_str(),
        "group-scenes/zona_f_showroom/sports_coupe"
    );
    assert!(child_report.is_child_group);
    assert_eq!(child_report.type_file, GroupTypeFile::MidPoly);
    assert_eq!(
        studio.render_refs[&showroom_gp].type_file,
        GroupTypeFile::LowPoly
    );
    assert_eq!(
        studio.render_refs[&child_report.group_path].type_file,
        GroupTypeFile::MidPoly
    );
    let child_root = child_report.root_node_id.unwrap();
    assert_eq!(studio.nodes[&child_root].parent, Some(showroom_root));

    // Save & reload `.tesselstudio` bundle after contextual import to verify full storage compliance.
    let studio_dir = work_dir.join("mall_showroom.tesselstudio");
    save_studio_bundle(&studio_dir, &studio, &SaveBundleOptions::default()).unwrap();
    let reloaded = load_studio_bundle(&studio_dir).unwrap();
    assert_eq!(reloaded.scene.render_refs.len(), 3);
    assert_eq!(
        reloaded.scene.render_refs[&child_report.group_path].type_file,
        GroupTypeFile::MidPoly
    );

    // 5. Reject nested `.tesselstudio` import explicitly with `UnsupportedNestedStudioImport`!
    assert!(matches!(
        import_module_into_scene(
            &mut studio,
            Some(&mut history),
            &studio_dir,
            &ModuleImportOptions::default(),
        ),
        Err(IoError::UnsupportedNestedStudioImport(_))
    ));

    // 6. Reject import while View Renderer read-only lock is active!
    studio.view_renderer.active = true;
    assert!(matches!(
        import_module_into_scene(
            &mut studio,
            Some(&mut history),
            &car_bundle_path,
            &ModuleImportOptions::default(),
        ),
        Err(IoError::Core(tessel_core::CoreError::ViewRendererReadOnly))
    ));
    studio.view_renderer.active = false;

    // 7. Reject legacy v1/v2 `.tessel` archive during module import with `LegacyFormatRequiresConverter`!
    let legacy_file = work_dir.join("legacy_prop.tessel");
    save_tessel_project_atomic(&legacy_file, &car_scene).unwrap();
    assert!(matches!(
        import_module_into_scene(
            &mut studio,
            Some(&mut history),
            &legacy_file,
            &ModuleImportOptions::default(),
        ),
        Err(IoError::LegacyFormatRequiresConverter { schema_version: 2 })
    ));

    // Redo/Undo check after child import.
    history.undo(&mut studio).unwrap();
    assert!(!studio.render_refs.contains_key(&child_report.group_path));
    history.redo(&mut studio).unwrap();
    assert!(studio.render_refs.contains_key(&child_report.group_path));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn mf3_glb_and_obj_contextual_import_preserves_materials_rig_and_standalone_rules() {
    use crate::bundle::{
        import_module_into_scene, ContextualGroupPlacement, ImportedSourceKind,
        ModuleImportOptions, ModuleImportTarget,
    };
    use crate::gltf::export_glb_bytes;
    use crate::ExportPreset;

    let work_dir = unique_test_dir("mf3_glb_obj_import");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. Export a rich `.glb` (PBR metallic/roughness/glass/IOR + RGBA texture + biped rig).
    let mut src = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "GlassLantern".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut src)
    .unwrap();
    let lantern_id = src.selected_node.unwrap();
    Command::SetMeshTexture {
        node_id: lantern_id,
        texture: Some(MeshTexture::solid(16, 16, Rgba8::rgb(120, 210, 255))),
    }
    .apply(&mut src)
    .unwrap();
    Command::SetMeshMaterial {
        node_id: lantern_id,
        material: tessel_core::MeshMaterial {
            metallic: 0.35,
            roughness: 0.15,
            emissive: [0.2, 0.8, 1.0],
            emissive_intensity: 3.5,
            transmission: 0.75,
            ior: 1.48,
            double_sided: true,
            ..Default::default()
        },
    }
    .apply(&mut src)
    .unwrap();
    Command::ApplyBipedRig.apply(&mut src).unwrap();

    let (glb_bytes, _) = export_glb_bytes(&src, ExportPreset::Godot4).unwrap();
    let glb_path = work_dir.join("lantern_hero.glb");
    fs::write(&glb_path, &glb_bytes).unwrap();

    // 2. Import `.glb` into `.tesselstudio` as a single `mid-high-poly` group; verify PBR + texture + rig survive.
    let mut studio = SceneState::new();
    let glb_rep = import_module_into_scene(
        &mut studio,
        None,
        &glb_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            placement: ContextualGroupPlacement::MainGroup,
            type_file_override: Some(GroupTypeFile::MidHighPoly),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(glb_rep.source_kind, ImportedSourceKind::Glb);
    assert_eq!(
        glb_rep.main_group_path.as_ref().map(GroupPath::as_str),
        Some("group-scenes/lantern_hero")
    );
    assert!(glb_rep.created_main_group);
    assert_eq!(
        glb_rep.group_path.as_str(),
        "group-scenes/lantern_hero/lantern_hero"
    );
    assert!(glb_rep.is_child_group);
    assert_eq!(glb_rep.type_file, GroupTypeFile::MidHighPoly);
    assert!(glb_rep.imported_rig);
    assert!(glb_rep.animation_count >= 2);
    let glb_main_id = glb_rep.main_group_node_id.unwrap();
    let glb_child_id = glb_rep.root_node_id.unwrap();
    assert_eq!(studio.nodes[&glb_main_id].parent, None);
    assert_eq!(studio.nodes[&glb_child_id].parent, Some(glb_main_id));
    let glb_mesh_id = *studio.lowpoly_meshes.keys().next().unwrap();
    assert_eq!(studio.nodes[&glb_mesh_id].parent, Some(glb_child_id));
    let imported_mesh = studio.lowpoly_meshes.values().next().unwrap();
    assert!(imported_mesh.texture.is_some());
    assert!((imported_mesh.material.metallic - 0.35).abs() < 1e-3);
    assert!((imported_mesh.material.transmission - 0.75).abs() < 1e-3);
    assert!((imported_mesh.material.ior - 1.48).abs() < 1e-3);
    assert!((imported_mesh.material.emissive_intensity - 3.5).abs() < 1e-3);
    assert!(imported_mesh.material.double_sided);

    // Reject non-poly `type_file_override` (e.g. Pixel) for `.glb` import.
    assert!(matches!(
        import_module_into_scene(
            &mut studio,
            None,
            &glb_path,
            &ModuleImportOptions {
                target: ModuleImportTarget::Studio,
                type_file_override: Some(GroupTypeFile::Pixel),
                ..Default::default()
            },
        ),
        Err(IoError::GroupTypeViolation { .. })
    ));

    // 3. Multi-object `.obj` imports both parts inside ONE group; standalone `.tessel` puts items
    //    directly into `group-scene` and rejects `ChildOf`.
    let obj_text = "\
o PillarBase
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
f 1 2 3 4
o PillarCap
v 0 1 0
v 1 1 0
v 1 2 0
v 0 2 0
f 5 6 7 8
";
    let obj_path = work_dir.join("column.obj");
    fs::write(&obj_path, obj_text).unwrap();

    let mut standalone = SceneState::new();
    let obj_rep = import_module_into_scene(
        &mut standalone,
        None,
        &obj_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::StandaloneAsset,
            placement: ContextualGroupPlacement::Auto,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(obj_rep.source_kind, ImportedSourceKind::Obj);
    assert_eq!(obj_rep.group_path.as_str(), "group-scene");
    assert_eq!(obj_rep.allocated_node_ids.len(), 2);
    assert_eq!(standalone.render_refs.len(), 1);

    // Standalone `.tessel` rejects `ChildOf` placement.
    assert!(matches!(
        import_module_into_scene(
            &mut standalone,
            None,
            &obj_path,
            &ModuleImportOptions {
                target: ModuleImportTarget::StandaloneAsset,
                placement: ContextualGroupPlacement::ChildOf(GroupPath::single_asset_root()),
                ..Default::default()
            },
        ),
        Err(IoError::InvalidBundleLayout(_))
    ));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn mf3_b7_deduplication_png_cache_khr_quantization_and_modular_godot4_export() {
    use crate::bundle::{
        export_modular_studio, GodotStudioManifest, ModularExportFormat, ModularExportOptions,
        GODOT_MODULAR_MANIFEST_FORMAT,
    };
    use crate::gltf::{export_glb_bytes_with_glb_options, GlbExportOptions, GlbPngCache};
    use crate::mesh_io::import_glb_module_bytes;
    use crate::ExportOptions;
    use tessel_core::Transform;

    let work_dir = unique_test_dir("mf3_modular_godot4");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. Verify B7 vertex deduplication, PNG caching, and `KHR_mesh_quantization` directly.
    let mut test_scene = SceneState::new();
    let shared_tex = MeshTexture::solid(64, 64, Rgba8::rgb(180, 140, 90));
    for (idx, x) in [(0, 0.0_f32), (1, 3.0_f32)] {
        Command::CreatePrimitiveMesh {
            name: format!("Prop_{idx}"),
            kind: PrimitiveKind::Cube,
            size: 1.5,
            material: PaletteIndex::new(3).unwrap(),
        }
        .apply(&mut test_scene)
        .unwrap();
        let nid = test_scene.selected_node.unwrap();
        Command::SetNodeTransform {
            node_id: nid,
            transform: Transform {
                translation: Vec3::new(x, 0.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut test_scene)
        .unwrap();
        Command::SetMeshTexture {
            node_id: nid,
            texture: Some(shared_tex.clone()),
        }
        .apply(&mut test_scene)
        .unwrap();
    }

    let mut png_cache = GlbPngCache::default();
    let unwelded_opts = GlbExportOptions {
        base: ExportOptions::default(),
        deduplicate_vertices: false,
        quantize_mesh: false,
        ..GlbExportOptions::default()
    };
    let dedup_opts = GlbExportOptions {
        base: ExportOptions::default(),
        deduplicate_vertices: true,
        quantize_mesh: false,
        ..GlbExportOptions::default()
    };
    let quant_opts = GlbExportOptions {
        base: ExportOptions::default(),
        deduplicate_vertices: true,
        quantize_mesh: true,
        ..GlbExportOptions::default()
    };

    let (glb_unwelded, tris_unwelded) =
        export_glb_bytes_with_glb_options(&test_scene, unwelded_opts, Some(&mut png_cache))
            .unwrap();
    let (glb_dedup, tris_dedup) =
        export_glb_bytes_with_glb_options(&test_scene, dedup_opts, Some(&mut png_cache)).unwrap();
    let (glb_quant, tris_quant) =
        export_glb_bytes_with_glb_options(&test_scene, quant_opts, Some(&mut png_cache)).unwrap();

    assert_eq!(tris_unwelded, 24);
    assert_eq!(tris_dedup, 24);
    assert_eq!(tris_quant, 24);
    assert!(
        glb_dedup.len() < glb_unwelded.len(),
        "deduplicated GLB ({}) must be smaller than unwelded ({})",
        glb_dedup.len(),
        glb_unwelded.len()
    );
    assert!(
        glb_quant.len() < glb_dedup.len(),
        "quantized GLB ({}) must be smaller than unquantized deduplicated ({})",
        glb_quant.len(),
        glb_dedup.len()
    );
    // Two identical textures in the same export + 3 exports reusing the cache => high cache hit count
    // and only 1 deduplicated embedded PNG image inside the GLB!
    assert!(
        png_cache.hits() >= 4,
        "expected >= 4 PNG cache hits, got {}",
        png_cache.hits()
    );
    let parsed_dedup = gltf::Gltf::from_slice(&glb_dedup).unwrap();
    assert_eq!(
        parsed_dedup.images().count(),
        1,
        "identical MeshTextures across multiple nodes must be deduplicated into 1 embedded image"
    );

    // Inspect quantized GLB JSON for `KHR_mesh_quantization` in BOTH extensionsUsed & extensionsRequired,
    // BYTE normalized normals, UNSIGNED_SHORT normalized UVs/positions, and verify roundtrip decode!
    let q_json_len = u32::from_le_bytes(glb_quant[12..16].try_into().unwrap()) as usize;
    let q_json: serde_json::Value =
        serde_json::from_slice(&glb_quant[20..20 + q_json_len]).unwrap();
    let ext_used: Vec<&str> = q_json["extensionsUsed"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    let ext_req: Vec<&str> = q_json["extensionsRequired"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(ext_used.contains(&"KHR_mesh_quantization"));
    assert!(ext_req.contains(&"KHR_mesh_quantization"));
    let accessors = q_json["accessors"].as_array().unwrap();
    assert!(accessors
        .iter()
        .any(|a| { a["componentType"] == 5120 && a["normalized"] == true && a["type"] == "VEC3" }));
    assert!(accessors
        .iter()
        .any(|a| { a["componentType"] == 5123 && a["normalized"] == true && a["type"] == "VEC3" }));
    // Quantized GLB must also roundtrip back cleanly through `import_glb_module_bytes`!
    let reimported_quant =
        import_glb_module_bytes(&glb_quant, PaletteIndex::new(3).unwrap()).unwrap();
    assert_eq!(reimported_quant.total_triangles, 24);
    let max_x = reimported_quant
        .parts
        .iter()
        .flat_map(|p| {
            let m = glam::Mat4::from_scale_rotation_translation(
                p.transform.scale,
                p.transform.rotation,
                p.transform.translation,
            );
            p.mesh
                .vertices
                .iter()
                .map(move |v| m.transform_point3(*v).x)
        })
        .fold(f32::NEG_INFINITY, f32::max);
    // Prop_1 sits at x=3.0 with size 1.5 -> max_x == 3.75 within 16-bit quantization tolerance.
    assert!(
        (max_x - 3.75).abs() < 1e-3,
        "quantized GLB world position drifted: max_x={max_x}"
    );

    // 2. Build a multi-group `.tesselstudio` assembly (LowPoly Occluder showroom, MidPoly child car,
    //    Instanced Voxel pillar, and Pixel screen) and run `export_modular_studio`!
    let mut studio = SceneState::new();
    studio.studio_render_config = StudioRenderConfig::studio_default();

    // Main Group A: showroom + Child Group `walls` (LowPoly, Occluder, StaticTrimesh)
    let gp_show_main = GroupPath::studio_group("zona_f_showroom").unwrap();
    let gp_show = gp_show_main.join("walls").unwrap();
    Command::CreateStudioGroup {
        group_path: gp_show_main.clone(),
        name: "Showroom".into(),
        type_file: GroupTypeFile::LowPoly,
        transform: Transform {
            translation: Vec3::new(4.0, 0.0, -2.0),
            ..Transform::default()
        },
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateStudioGroup {
        group_path: gp_show.clone(),
        name: "WallsGroup".into(),
        type_file: GroupTypeFile::LowPoly,
        transform: Transform::default(),
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_show.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "Walls".into(),
            kind: PrimitiveKind::Cube,
            size: 6.0,
            material: PaletteIndex::new(2).unwrap(),
        }),
    }
    .apply(&mut studio)
    .unwrap();
    {
        let ref_show = studio.render_refs.get_mut(&gp_show).unwrap();
        ref_show.zone_id = "zone_atrium".into();
        ref_show.occluder_role = OccluderRole::Occluder;
        ref_show.collision_profile = CollisionProfile::StaticTrimesh;
        ref_show.macro_landmark = true;
    }

    // Group B: child-group `sports_coupe` (MidPoly, ConvexOrBox, custom view range)
    let gp_car = gp_show_main.join("sports_coupe").unwrap();
    Command::CreateStudioGroup {
        group_path: gp_car.clone(),
        name: "SportsCoupe".into(),
        type_file: GroupTypeFile::MidPoly,
        transform: Transform {
            translation: Vec3::new(1.5, 0.0, 0.5),
            ..Transform::default()
        },
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_car.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePrimitiveMesh {
            name: "Chassis".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(5).unwrap(),
        }),
    }
    .apply(&mut studio)
    .unwrap();
    {
        let ref_car = studio.render_refs.get_mut(&gp_car).unwrap();
        ref_car.collision_profile = CollisionProfile::ConvexOrBox;
        ref_car.view_range_override = Some([10.0, 25.0, 60.0]);
    }

    // Group C: Voxel pillar (Instanced -> MultiMeshInstance3D hint)
    let gp_vox_main = GroupPath::studio_group("pillar_voxel").unwrap();
    let gp_vox = gp_vox_main.join("pillars").unwrap();
    Command::CreateStudioGroup {
        group_path: gp_vox_main,
        name: "pillar_voxel".into(),
        type_file: GroupTypeFile::Voxel,
        transform: Transform::default(),
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateStudioGroup {
        group_path: gp_vox.clone(),
        name: "pillars".into(),
        type_file: GroupTypeFile::Voxel,
        transform: Transform::default(),
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_vox.clone(),
        parent_node: None,
        command: Box::new(Command::CreateVoxelVolume {
            name: "PillarVoxel".into(),
        }),
    }
    .apply(&mut studio)
    .unwrap();
    let vox_id = studio.selected_node.unwrap();
    Command::FillVoxelBox {
        node_id: vox_id,
        min: VoxelCoord::new(0, 0, 0),
        max: VoxelCoord::new(1, 3, 1),
        color: Some(PaletteIndex::new(4).unwrap()),
        hollow: false,
    }
    .apply(&mut studio)
    .unwrap();
    studio.render_refs.get_mut(&gp_vox).unwrap().batching_mode = BatchingMode::Instanced;

    // Group D: Pixel 2D signage (skipped cleanly from 3D export)
    let gp_pix_main = GroupPath::studio_group("menu_sign").unwrap();
    let gp_pix = gp_pix_main.join("screens").unwrap();
    Command::CreateStudioGroup {
        group_path: gp_pix_main.clone(),
        name: "menu_sign".into(),
        type_file: GroupTypeFile::Pixel,
        transform: Transform::default(),
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateStudioGroup {
        group_path: gp_pix.clone(),
        name: "screens".into(),
        type_file: GroupTypeFile::Pixel,
        transform: Transform::default(),
    }
    .apply(&mut studio)
    .unwrap();
    Command::CreateInStudioChildGroup {
        child_group_path: gp_pix.clone(),
        parent_node: None,
        command: Box::new(Command::CreatePixelCanvas {
            name: "MenuScreen".into(),
            width: 16,
            height: 16,
        }),
    }
    .apply(&mut studio)
    .unwrap();

    // Full modular `.glb` export + Godot 4 manifest!
    let glb_out_dir = work_dir.join("godot_export_glb");
    let report = export_modular_studio(
        &studio,
        &glb_out_dir,
        &ModularExportOptions {
            format: ModularExportFormat::Glb,
            glb_options: GlbExportOptions::default(),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(report.manifest.format, GODOT_MODULAR_MANIFEST_FORMAT);
    assert_eq!(report.manifest.groups.len(), 3);
    assert!(report.manifest.skipped_non_3d_groups.contains(&gp_pix));
    assert!(
        report.png_cache_hits >= 2,
        "palette PNG must be reused across all 3 modular groups"
    );

    let manifest_disk_path = report.manifest_path.as_ref().unwrap();
    assert!(manifest_disk_path.is_file());
    let parsed_manifest: GodotStudioManifest =
        serde_json::from_slice(&fs::read(manifest_disk_path).unwrap()).unwrap();
    assert_eq!(parsed_manifest, report.manifest);

    // Verify each exported `.glb` parses cleanly and manifest fields match Godot 4 contracts.
    for g in &parsed_manifest.groups {
        let asset_path = glb_out_dir.join(&g.asset_file);
        assert!(
            asset_path.is_file(),
            "missing exported asset {}",
            g.asset_file
        );
        let glb_data = fs::read(&asset_path).unwrap();
        let parsed_glb = gltf::Gltf::from_slice(&glb_data).unwrap();
        assert!(parsed_glb.meshes().count() >= 1);
    }

    let show_entry = parsed_manifest
        .groups
        .iter()
        .find(|g| g.group_path == gp_show)
        .unwrap();
    assert_eq!(show_entry.godot_node_hint, "OccluderInstance3D");
    assert_eq!(show_entry.godot_collision_hint, "trimesh_static_body");
    assert_eq!(show_entry.visibility_range.fade_mode, "disabled");
    assert!((show_entry.transform.translation - Vec3::new(4.0, 0.0, -2.0)).length() < 1e-4);

    let car_entry = parsed_manifest
        .groups
        .iter()
        .find(|g| g.group_path == gp_car)
        .unwrap();
    assert_eq!(car_entry.parent_group, Some(gp_show_main.clone()));
    assert_eq!(car_entry.godot_collision_hint, "convex_static_body");
    assert!((car_entry.visibility_range.end - 60.0).abs() < 1e-3);
    // Child group world translation is showroom(4,0,-2) + local(1.5,0,0.5) = (5.5, 0, -1.5).
    assert!((car_entry.transform.translation - Vec3::new(5.5, 0.0, -1.5)).length() < 1e-4);

    let vox_entry = parsed_manifest
        .groups
        .iter()
        .find(|g| g.group_path == gp_vox)
        .unwrap();
    assert_eq!(vox_entry.godot_node_hint, "MultiMeshInstance3D");

    // Incremental single-group `.obj` export!
    let obj_out_dir = work_dir.join("godot_export_obj");
    let obj_report = export_modular_studio(
        &studio,
        &obj_out_dir,
        &ModularExportOptions {
            format: ModularExportFormat::Obj,
            groups: Some(vec![gp_car.clone()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(obj_report.manifest.groups.len(), 1);
    assert_eq!(obj_report.manifest.groups[0].group_path, gp_car);
    let obj_text =
        fs::read_to_string(obj_out_dir.join(&obj_report.manifest.groups[0].asset_file)).unwrap();
    assert!(obj_text.contains("v ") && obj_text.contains("f "));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn so1_strict_studio_import_wraps_grouped_tessel_glb_obj_into_main_child_object_and_roundtrips() {
    use crate::bundle::{
        import_module_into_scene, ContextualGroupPlacement, ModuleImportOptions, ModuleImportTarget,
    };
    use tessel_core::{HistoryStack, Transform};

    let work_dir = unique_test_dir("so1_strict_studio_import");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. Create a `.tessel` asset that ALREADY has a single internal root group (`InnerRigGroup -> InnerMesh`).
    //    SO1 requires wrapping it into `MainGroup -> ChildGroup -> InnerRigGroup -> InnerMesh`
    //    (never leaving `InnerRigGroup` directly as Main Group!).
    let mut grouped_src = SceneState::new();
    Command::CreateGroupNode {
        name: "InnerRigGroup".into(),
        transform: Transform {
            translation: Vec3::new(0.0, 2.0, 0.0),
            ..Transform::default()
        },
        parent: None,
    }
    .apply(&mut grouped_src)
    .unwrap();
    let inner_grp = grouped_src.selected_node.unwrap();
    Command::CreatePrimitiveMesh {
        name: "InnerMesh".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(3).unwrap(),
    }
    .apply(&mut grouped_src)
    .unwrap();
    let inner_mesh = grouped_src.selected_node.unwrap();
    Command::SetNodeParent {
        node_id: inner_mesh,
        parent: Some(inner_grp),
    }
    .apply(&mut grouped_src)
    .unwrap();
    let grouped_tessel_path = work_dir.join("mecha_unit.tessel");
    save_asset_bundle(
        &grouped_tessel_path,
        &grouped_src,
        &SaveBundleOptions::default().with_asset_type_file(GroupTypeFile::MidPoly),
    )
    .unwrap();

    // 2. Also prepare a multi-part `.obj` file.
    let obj_text = "\
o CrateBody
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
f 1 2 3 4
o CrateLid
v 0 1 0
v 1 1 0
v 1 2 0
v 0 2 0
f 5 6 7 8
";
    let obj_path = work_dir.join("supply_crate.obj");
    fs::write(&obj_path, obj_text).unwrap();

    // 3. Opsi 1 (New Main Group) with pre-grouped `.tessel` asset.
    let mut studio = SceneState::new();
    let mut history = HistoryStack::new();
    let rep1 = import_module_into_scene(
        &mut studio,
        Some(&mut history),
        &grouped_tessel_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            placement: ContextualGroupPlacement::MainGroup,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        rep1.main_group_path.as_ref().map(GroupPath::as_str),
        Some("group-scenes/mecha_unit")
    );
    assert!(rep1.created_main_group);
    assert_eq!(
        rep1.group_path.as_str(),
        "group-scenes/mecha_unit/mecha_unit"
    );
    assert!(rep1.is_child_group);
    let main_id = rep1.main_group_node_id.unwrap();
    let child_id = rep1.root_node_id.unwrap();
    assert_eq!(studio.nodes[&main_id].name, "mecha_unit");
    assert_eq!(studio.nodes[&main_id].kind, NodeKind::Group);
    assert_eq!(studio.nodes[&main_id].parent, None);
    assert_eq!(studio.nodes[&child_id].name, "mecha_unit");
    assert_eq!(studio.nodes[&child_id].kind, NodeKind::Group);
    assert_eq!(studio.nodes[&child_id].parent, Some(main_id));
    // Internal group & its transform are preserved INSIDE ChildGroup!
    let inner_grp_imported = studio
        .nodes
        .values()
        .find(|n| n.name == "InnerRigGroup")
        .unwrap();
    assert_eq!(inner_grp_imported.parent, Some(child_id));
    assert_eq!(
        inner_grp_imported.transform.translation,
        Vec3::new(0.0, 2.0, 0.0)
    );
    let inner_mesh_imported = studio
        .nodes
        .values()
        .find(|n| n.name == "InnerMesh")
        .unwrap();
    assert_eq!(inner_mesh_imported.parent, Some(inner_grp_imported.id));
    // Verify NO non-Group object sits directly under MainGroup or at root!
    for node in studio.nodes.values() {
        if node.kind != NodeKind::Group {
            assert_ne!(node.parent, None);
            assert_ne!(node.parent, Some(main_id));
        }
    }

    // 4. Auto placement while an object INSIDE `ChildGroup` is selected must resolve upward
    //    to the enclosing Main Group (`group-scenes/mecha_unit`) and create a sibling Child Group
    //    (`group-scenes/mecha_unit/supply_crate`), never 4-level nesting!
    studio.selected_node = Some(inner_mesh_imported.id);
    let rep2 = import_module_into_scene(
        &mut studio,
        Some(&mut history),
        &obj_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            placement: ContextualGroupPlacement::Auto,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        rep2.main_group_path.as_ref().map(GroupPath::as_str),
        Some("group-scenes/mecha_unit")
    );
    assert!(!rep2.created_main_group);
    assert_eq!(
        rep2.group_path.as_str(),
        "group-scenes/mecha_unit/supply_crate"
    );
    assert!(rep2.is_child_group);
    let obj_child_id = rep2.root_node_id.unwrap();
    assert_eq!(studio.nodes[&obj_child_id].parent, Some(main_id));
    for name in ["CrateBody", "CrateLid"] {
        let n = studio.nodes.values().find(|n| n.name == name).unwrap();
        assert_eq!(n.parent, Some(obj_child_id));
    }

    // 5. Explicitly passing a ChildGroup to `ChildOf` must be rejected (strict 3-level invariant).
    let child_of_child_err = import_module_into_scene(
        &mut studio,
        Some(&mut history),
        &obj_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            placement: ContextualGroupPlacement::ChildOf(rep1.group_path.clone()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(matches!(
        child_of_child_err,
        IoError::InvalidBundleLayout(_)
    ));

    // 6. Save & reload `.tesselstudio` bundle to verify disk storage & roundtrip compliance.
    let studio_dir = work_dir.join("strict_studio.tesselstudio");
    save_studio_bundle(&studio_dir, &studio, &SaveBundleOptions::default()).unwrap();
    let reloaded = load_studio_bundle(&studio_dir).unwrap();
    assert_eq!(reloaded.scene.render_refs.len(), 3);
    assert_eq!(reloaded.scene.nodes, studio.nodes);

    // 7. Standalone `.tessel` target stays free (preserves `InnerRigGroup -> InnerMesh` without Main/Child wrappers).
    let mut standalone = SceneState::new();
    let rep_standalone = import_module_into_scene(
        &mut standalone,
        None,
        &grouped_tessel_path,
        &ModuleImportOptions {
            target: ModuleImportTarget::StandaloneAsset,
            placement: ContextualGroupPlacement::Auto,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(rep_standalone.main_group_path, None);
    assert!(!rep_standalone.created_main_group);
    assert_eq!(rep_standalone.group_path.as_str(), "group-scene");
    assert!(!rep_standalone.is_child_group);
    assert_eq!(standalone.nodes.len(), 2);

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ar2_converter_rejects_zip_traversal_oversized_manifest_and_bad_thumbnail() {
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let work_dir = unique_test_dir("ar2_converter_adversarial");
    fs::create_dir_all(&work_dir).unwrap();

    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "SafeBox".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let scene_json = serde_json::to_vec(&scene).unwrap();
    let valid_manifest = br#"{"format":"tessel-project","schema_version":2,"app_version":"0.5.9"}"#;

    // 1. Legacy ZIP containing a path-traversal entry must be rejected.
    let mut traversal_zip = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut traversal_zip);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file("manifest.json", opts).unwrap();
        zw.write_all(valid_manifest).unwrap();
        zw.start_file("scene.json", opts).unwrap();
        zw.write_all(&scene_json).unwrap();
        zw.start_file("../escape.txt", opts).unwrap();
        zw.write_all(b"pwned").unwrap();
        zw.finish().unwrap();
    }
    let traversal_path = work_dir.join("traversal.tessel");
    fs::write(&traversal_path, traversal_zip.into_inner()).unwrap();
    let err = convert_legacy_tessel(&traversal_path, None, &LegacyConversionOptions::default())
        .unwrap_err();
    assert!(
        matches!(err, IoError::InvalidFormat(ref msg) if msg.contains("unsafe ZIP entry path")),
        "expected InvalidFormat for ZIP path traversal, got {err:?}"
    );
    // Original file must remain untouched on rejection.
    assert!(traversal_path.is_file());

    // 2. Oversized manifest.json (> 64 KiB) must be rejected with PayloadTooLarge in decode_tessel_project.
    let mut big_manifest_zip = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut big_manifest_zip);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file("manifest.json", opts).unwrap();
        let huge = format!(
            "{{\"format\":\"tessel-project\",\"schema_version\":2,\"app_version\":\"{}\"}}",
            "x".repeat(70 * 1024)
        );
        zw.write_all(huge.as_bytes()).unwrap();
        zw.start_file("scene.json", opts).unwrap();
        zw.write_all(&scene_json).unwrap();
        zw.finish().unwrap();
    }
    let big_err = crate::decode_tessel_project(&big_manifest_zip.into_inner()).unwrap_err();
    assert!(
        matches!(big_err, IoError::PayloadTooLarge(_)),
        "expected PayloadTooLarge for >64 KiB manifest.json, got {big_err:?}"
    );

    // 3. Invalid (non-PNG) thumbnail.png inside legacy archive is safely dropped instead of copied.
    let mut bad_thumb_zip = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut bad_thumb_zip);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file("manifest.json", opts).unwrap();
        zw.write_all(valid_manifest).unwrap();
        zw.start_file("scene.json", opts).unwrap();
        zw.write_all(&scene_json).unwrap();
        zw.start_file("thumbnail.png", opts).unwrap();
        zw.write_all(b"NOT_A_VALID_PNG_HEADER_AT_ALL").unwrap();
        zw.finish().unwrap();
    }
    let bad_thumb_path = work_dir.join("bad_thumb.tessel");
    fs::write(&bad_thumb_path, bad_thumb_zip.into_inner()).unwrap();
    let rep =
        convert_legacy_tessel(&bad_thumb_path, None, &LegacyConversionOptions::default()).unwrap();
    assert!(rep.output_path.is_dir());
    assert!(!rep.output_path.join("thumbnail.png").exists());

    let _ = fs::remove_dir_all(&work_dir);
}

#[cfg(unix)]
#[test]
fn ar2_converter_skips_dangling_bak_symlink_and_rejects_dangling_output_symlink() {
    use std::os::unix::fs::symlink;

    let work_dir = unique_test_dir("ar2_converter_dangling_symlink");
    fs::create_dir_all(&work_dir).unwrap();

    let mut scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Box".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let legacy_bytes = crate::encode_tessel_project(&scene).unwrap();
    let src_path = work_dir.join("legacy.tessel");
    fs::write(&src_path, &legacy_bytes).unwrap();

    // Place a dangling symlink at `legacy.tessel.bak` -> must be skipped in favor of `.bak.1`.
    let dangling_bak = work_dir.join("legacy.tessel.bak");
    symlink(work_dir.join("nonexistent_target"), &dangling_bak).unwrap();

    // Also verify dangling symlink at explicit output path is rejected.
    let dangling_out = work_dir.join("dangling_out.tessel");
    symlink(work_dir.join("nonexistent_out"), &dangling_out).unwrap();
    let out_err = convert_legacy_tessel(
        &src_path,
        Some(&dangling_out),
        &LegacyConversionOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(out_err, IoError::InvalidBundleLayout(_)));

    // In-place conversion must succeed, advance backup to `.bak.1`, and preserve `.bak` untouched.
    let rep = convert_legacy_tessel(&src_path, None, &LegacyConversionOptions::default()).unwrap();
    assert_eq!(
        rep.backup_path.as_deref(),
        Some(work_dir.join("legacy.tessel.bak.1").as_path())
    );
    assert!(work_dir.join("legacy.tessel.bak.1").is_file());
    assert!(src_path.is_dir());
    assert_eq!(load_modular_bundle(&src_path).unwrap().scene.nodes.len(), 1);

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ar2_converter_mixed_scene_topological_flattening_and_world_transform_preservation() {
    use tessel_core::{NodeId, SceneNode, Transform, VoxelVolume};

    let make_node =
        |id: NodeId, name: &str, kind: NodeKind, parent: Option<NodeId>, t: Vec3| SceneNode {
            id,
            name: name.into(),
            kind,
            visible: true,
            parent,
            transform: Transform {
                translation: t,
                ..Transform::default()
            },
        };

    let mut cube_donor = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "Donor".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut cube_donor)
    .unwrap();
    let cube = cube_donor.lowpoly_meshes.values().next().unwrap().clone();

    let work_dir = unique_test_dir("ar2_converter_mixed_flattening");
    fs::create_dir_all(&work_dir).unwrap();

    let mut scene = SceneState::new();
    // Intentionally assign inverted NodeIds:
    // - ParentGroup (id=1) -> ChildGroup (id=50) -> VoxelLeaf (id=20)
    // - PolyA (id=2, t=(10,0,0)) -> PolyB (id=60, t=(0,5,0)) -> VoxelCross (id=10, t=(0,0,3))
    let parent_group_id = NodeId(1);
    let child_group_id = NodeId(50);
    let voxel_leaf_id = NodeId(20);
    let poly_a_id = NodeId(2);
    let poly_b_id = NodeId(60);
    let voxel_cross_id = NodeId(10);

    scene.nodes.insert(
        parent_group_id,
        make_node(
            parent_group_id,
            "ParentVoxelGroup",
            NodeKind::Group,
            None,
            Vec3::new(1.0, 2.0, 3.0),
        ),
    );
    scene.nodes.insert(
        child_group_id,
        make_node(
            child_group_id,
            "ChildVoxelGroup",
            NodeKind::Group,
            Some(parent_group_id),
            Vec3::new(0.0, 4.0, 0.0),
        ),
    );
    scene.nodes.insert(
        voxel_leaf_id,
        make_node(
            voxel_leaf_id,
            "VoxelLeaf",
            NodeKind::VoxelVolume,
            Some(child_group_id),
            Vec3::ZERO,
        ),
    );
    scene
        .voxel_volumes
        .insert(voxel_leaf_id, VoxelVolume::new());

    scene.nodes.insert(
        poly_a_id,
        make_node(
            poly_a_id,
            "PolyA",
            NodeKind::PolyMesh,
            None,
            Vec3::new(10.0, 0.0, 0.0),
        ),
    );
    scene.lowpoly_meshes.insert(poly_a_id, cube.clone());

    scene.nodes.insert(
        poly_b_id,
        make_node(
            poly_b_id,
            "PolyB",
            NodeKind::PolyMesh,
            Some(poly_a_id),
            Vec3::new(0.0, 5.0, 0.0),
        ),
    );
    scene.lowpoly_meshes.insert(poly_b_id, cube.clone());

    scene.nodes.insert(
        voxel_cross_id,
        make_node(
            voxel_cross_id,
            "VoxelCross",
            NodeKind::VoxelVolume,
            Some(poly_b_id),
            Vec3::new(0.0, 0.0, 3.0),
        ),
    );
    scene
        .voxel_volumes
        .insert(voxel_cross_id, VoxelVolume::new());

    // Also add 60 extra nodes across Poly/Voxel to test large mixed-scene partitioning.
    for i in 0..30u64 {
        let mid = NodeId(100 + i);
        scene.nodes.insert(
            mid,
            make_node(
                mid,
                &format!("BatchPoly_{i}"),
                NodeKind::PolyMesh,
                None,
                Vec3::ZERO,
            ),
        );
        scene.lowpoly_meshes.insert(mid, cube.clone());

        let vid = NodeId(200 + i);
        scene.nodes.insert(
            vid,
            make_node(
                vid,
                &format!("BatchVoxel_{i}"),
                NodeKind::VoxelVolume,
                None,
                Vec3::ZERO,
            ),
        );
        scene.voxel_volumes.insert(vid, VoxelVolume::new());
    }
    scene.sync_next_node_id(300);

    let legacy_path = work_dir.join("mixed_large.tessel");
    fs::write(&legacy_path, crate::encode_tessel_project(&scene).unwrap()).unwrap();

    let rep =
        convert_legacy_tessel(&legacy_path, None, &LegacyConversionOptions::default()).unwrap();
    assert_eq!(rep.target_kind, BundleKind::Studio);
    assert!(rep.output_path.is_dir());
    // In-place auto-split removes legacy source file only after successful save.
    assert!(!legacy_path.exists());

    let loaded = load_modular_bundle(&rep.output_path).unwrap().scene;
    assert!(tessel_core::validate_studio_hierarchy(&loaded).is_ok());
    let voxel_gp = GroupPath::new("group-scenes/voxel_assets/voxel_items").unwrap();
    let poly_gp = GroupPath::new("group-scenes/poly_assets/poly_items").unwrap();
    let voxel_child_root = loaded.render_refs[&voxel_gp].root_node_id.unwrap();

    // ParentGroup & ChildGroup must both belong to voxel_assets/voxel_items (bottom-up resolution).
    assert!(loaded.render_refs[&voxel_gp]
        .member_node_ids
        .contains(&parent_group_id));
    assert!(loaded.render_refs[&voxel_gp]
        .member_node_ids
        .contains(&child_group_id));
    assert!(!loaded.render_refs[&poly_gp]
        .member_node_ids
        .contains(&parent_group_id));

    // VoxelCross detached from PolyB is now parented under `voxel_items` Child Group anchor
    // and preserves full ancestor world translation (10, 5, 3).
    let detached_voxel = &loaded.nodes[&voxel_cross_id];
    assert_eq!(detached_voxel.parent, Some(voxel_child_root));
    assert!(
        (detached_voxel.transform.translation - Vec3::new(10.0, 5.0, 3.0)).length() < 1e-4,
        "expected world translation (10,5,3), got {:?}",
        detached_voxel.transform.translation
    );

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn f4_save_and_load_studio_bundle_reject_flat_2_level_groups() {
    let work_dir = unique_test_dir("f4_reject_flat_studio");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. save_studio_bundle rejects a manually constructed 2-level MainGroup -> Object scene.
    let mut flat = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "LooseCube".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut flat)
    .unwrap();
    let cube_id = flat.selected_node.unwrap();
    let flat_gp = GroupPath::studio_group("flat_main").unwrap();
    let mut flat_ref = RenderRefEntry::new(flat_gp.clone(), GroupTypeFile::LowPoly);
    flat_ref.member_node_ids.insert(cube_id);
    flat.render_refs.insert(flat_gp.clone(), flat_ref);

    let save_err = save_studio_bundle(
        &work_dir.join("flat.tesselstudio"),
        &flat,
        &SaveBundleOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(save_err, IoError::InvalidBundleLayout(_)));

    // 2. load_studio_bundle rejects a bundle on disk whose studio/ref has a tampered 2-level group.
    let (valid_scene, gp_showroom, gp_coupe, _, _) = build_multi_group_studio_scene();
    let tampered_dir = work_dir.join("tampered.tesselstudio");
    save_studio_bundle(&tampered_dir, &valid_scene, &SaveBundleOptions::default()).unwrap();

    // Tamper `studio/ref` so `gp_showroom` (MainGroup) claims a non-group object directly.
    let ref_path = tampered_dir.join("studio/ref");
    let raw_bytes = fs::read(&ref_path).unwrap();
    let mut ref_file: crate::bundle::schema::StudioRefFile =
        crate::bundle::codec::decode_msgpack_zstd(&raw_bytes, 16 * 1024 * 1024).unwrap();
    let coupe_mesh_id = valid_scene.render_refs[&gp_coupe]
        .member_node_ids
        .iter()
        .copied()
        .find(|id| valid_scene.lowpoly_meshes.contains_key(id))
        .unwrap();
    ref_file
        .groups
        .get_mut(&gp_showroom)
        .unwrap()
        .render_ref
        .member_node_ids
        .insert(coupe_mesh_id);
    let encoded = crate::bundle::codec::encode_msgpack_named(&ref_file).unwrap();
    let compressed = crate::bundle::codec::compress_zstd(&encoded, 3).unwrap();
    fs::write(&ref_path, compressed).unwrap();

    let load_err = load_studio_bundle(&tampered_dir).unwrap_err();
    assert!(matches!(load_err, IoError::InvalidBundleLayout(_)));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn pn2_bundle_canonical_poly_write_and_legacy_msgpack_alias_roundtrip() {
    let work_dir = unique_test_dir("pn2_bundle_poly_compat");
    let bundle_dir = work_dir.join("poly_crate.tessel");

    let mut scene = SceneState::new();
    Command::SetMode(tessel_core::AppMode::Poly)
        .apply(&mut scene)
        .unwrap();
    Command::CreatePrimitiveMesh {
        name: "Crate".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let mesh_id = scene.selected_node.unwrap();

    save_asset_bundle(&bundle_dir, &scene, &SaveBundleOptions::default()).unwrap();

    fn replace_subslice(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Option<Vec<u8>> {
        let pos = haystack.windows(needle.len()).position(|w| w == needle)?;
        let mut out = Vec::with_capacity(haystack.len() - needle.len() + replacement.len());
        out.extend_from_slice(&haystack[..pos]);
        out.extend_from_slice(replacement);
        out.extend_from_slice(&haystack[pos + needle.len()..]);
        Some(out)
    }

    // 1. New MessagePack bundle writes canonical fixstr "Poly" (0xa4) and "PolyMesh" (0xa8).
    let meta_bytes = fs::read(bundle_dir.join("meta")).unwrap();
    let meta_raw = decompress_zstd_bounded(&meta_bytes, 1024 * 1024).unwrap();
    let canonical_poly = b"\xa4Poly";
    let legacy_poly = b"\xa7LowPoly";
    assert!(
        meta_raw
            .windows(canonical_poly.len())
            .any(|w| w == canonical_poly),
        "new bundle meta must serialize canonical AppMode::Poly"
    );
    assert!(
        !meta_raw
            .windows(legacy_poly.len())
            .any(|w| w == legacy_poly),
        "new bundle meta must not serialize legacy AppMode::LowPoly"
    );

    let meta: crate::bundle::schema::AssetMetaFile =
        crate::bundle::codec::decode_msgpack_zstd(&meta_bytes, 1024 * 1024).unwrap();
    let item_file = &meta.items[&mesh_id].file_name;
    let item_path = bundle_dir.join("group-scene").join(item_file);
    let item_bytes = fs::read(&item_path).unwrap();
    let item_raw = decompress_zstd_bounded(&item_bytes, 1024 * 1024).unwrap();
    let canonical_poly_mesh = b"\xa8PolyMesh";
    let legacy_poly_mesh = b"\xabLowPolyMesh";
    assert!(
        item_raw
            .windows(canonical_poly_mesh.len())
            .any(|w| w == canonical_poly_mesh),
        "new bundle item must serialize canonical NodeKind::PolyMesh"
    );
    assert!(
        !item_raw
            .windows(legacy_poly_mesh.len())
            .any(|w| w == legacy_poly_mesh),
        "new bundle item must not serialize legacy NodeKind::LowPolyMesh"
    );

    // 2. Rewrite meta & item MessagePack payloads with legacy "LowPoly" / "LowPolyMesh" variants.
    let legacy_meta_raw = replace_subslice(&meta_raw, canonical_poly, legacy_poly).unwrap();
    fs::write(
        bundle_dir.join("meta"),
        compress_zstd(&legacy_meta_raw, 3).unwrap(),
    )
    .unwrap();

    let legacy_item_raw =
        replace_subslice(&item_raw, canonical_poly_mesh, legacy_poly_mesh).unwrap();
    fs::write(&item_path, compress_zstd(&legacy_item_raw, 3).unwrap()).unwrap();

    let loaded = load_asset_bundle(&bundle_dir).unwrap();
    assert_eq!(loaded.scene.active_mode, tessel_core::AppMode::Poly);
    assert_eq!(loaded.scene.nodes[&mesh_id].kind, NodeKind::PolyMesh);
    assert!(loaded.scene.lowpoly_meshes.contains_key(&mesh_id));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ts2_canonical_manifest_determinism_dirty_group_save_locks_and_on_disk_doctor() {
    use tessel_core::{Command, GroupPath, GroupTypeFile, HistoryStack, PrimitiveKind, Transform};

    let work_dir = unique_test_dir("ts2_doctor_manifest");
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetStudioWorkspace(true))
        .unwrap();

    let main_a = GroupPath::studio_group("zone_a").unwrap();
    let child_a = main_a.join("props").unwrap();
    let main_b = GroupPath::studio_group("zone_b").unwrap();
    let child_b = main_b.join("props").unwrap();
    for (gp, name) in [
        (&main_a, "ZoneA"),
        (&child_a, "PropsA"),
        (&main_b, "ZoneB"),
        (&child_b, "PropsB"),
    ] {
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: name.into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
    }

    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_a.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "CrateA".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                }),
            },
        )
        .unwrap();
    let crate_a_id = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_b.clone(),
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "CrateB".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                }),
            },
        )
        .unwrap();
    let crate_b_id = scene.selected_node.unwrap();

    // Lock crate_a and main_a to verify lock persistence across save/load and canonical manifest.
    history
        .execute(
            &mut scene,
            Command::SetNodeLocked {
                node_id: crate_a_id,
                locked: true,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetGroupLocked {
                group_path: main_a.clone(),
                locked: true,
            },
        )
        .unwrap();

    // 1. Byte-for-byte deterministic `studio/manifest.json` across two independent saves.
    let bundle_1 = work_dir.join("det_1.tesselstudio");
    let bundle_2 = work_dir.join("det_2.tesselstudio");
    let rep1 = save_studio_bundle(&bundle_1, &scene, &SaveBundleOptions::default()).unwrap();
    let rep2 = save_studio_bundle(&bundle_2, &scene, &SaveBundleOptions::default()).unwrap();
    assert!(rep1.manifest_written && rep2.manifest_written);
    let m1 = fs::read(bundle_1.join("studio").join(STUDIO_MANIFEST_FILENAME)).unwrap();
    let m2 = fs::read(bundle_2.join("studio").join(STUDIO_MANIFEST_FILENAME)).unwrap();
    assert_eq!(
        m1, m2,
        "studio/manifest.json must be byte-for-byte deterministic"
    );
    assert!(m1.ends_with(b"\n"));
    let parsed = decode_studio_manifest_json(&m1).unwrap();
    assert_eq!(parsed.group_count, 4);
    assert!(parsed.locked_nodes.contains(&crate_a_id.0));
    assert!(parsed.groups["group-scenes/zone_a"].locked);

    // Reload preserves `locked_nodes` and `RenderRefEntry::locked`.
    let loaded = load_studio_bundle(&bundle_1).unwrap();
    assert!(loaded.scene.is_node_locked(crate_a_id));
    assert!(loaded.scene.render_refs[&main_a].locked);

    // 2. Atomic incremental dirty-group save skips clean groups in O(1) and writes only dirty group.
    let bundle_inc = work_dir.join("incremental.tesselstudio");
    let first = save_studio_bundle_and_mark_clean(
        &bundle_inc,
        &mut scene,
        &SaveBundleOptions::incremental_dirty_only(),
    )
    .unwrap();
    assert_eq!(first.written_groups, 4);

    // Modify ONLY `crate_b` inside `zone_b/props`.
    history
        .execute(
            &mut scene,
            Command::SetNodeTransform {
                node_id: crate_b_id,
                transform: Transform {
                    translation: Vec3::new(3.0, 0.0, 0.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    let second = save_studio_bundle_and_mark_clean(
        &bundle_inc,
        &mut scene,
        &SaveBundleOptions::incremental_dirty_only(),
    )
    .unwrap();
    assert_eq!(second.written_groups, 1);
    assert_eq!(second.skipped_groups, 3);
    assert_eq!(second.written_items, 1);
    assert_eq!(second.commit_seq, 2);

    // 3. On-disk bundle doctor detects missing manifest, corrupt type_file, and repairs atomically.
    let manifest_p = bundle_inc.join("studio").join(STUDIO_MANIFEST_FILENAME);
    fs::remove_file(&manifest_p).unwrap();
    let tf_p = bundle_inc
        .join("group-scenes")
        .join("zone_b")
        .join("props")
        .join("type_file");
    fs::write(&tf_p, "pixel\n").unwrap();

    let diag = diagnose_studio_bundle_on_disk(&bundle_inc, Some(&work_dir)).unwrap();
    assert!(!diag.healthy);
    assert!(diag
        .issues
        .iter()
        .any(|i| i.kind == tessel_core::StudioDoctorIssueKind::ManifestDrift));
    assert!(diag
        .issues
        .iter()
        .any(|i| i.kind == tessel_core::StudioDoctorIssueKind::GroupTypeMismatch));

    let (repaired, saved_opt) = repair_studio_bundle_on_disk(&bundle_inc, Some(&work_dir)).unwrap();
    assert!(repaired.healthy, "issues: {:?}", repaired.issues);
    assert!(repaired.repaired_count >= 2);
    assert!(saved_opt.is_some());
    assert!(manifest_p.is_file());
    assert!(load_studio_bundle(&bundle_inc).is_ok());

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ts3_linked_module_non_destructive_overrides_reload_localize_and_doctor() {
    use crate::bundle::{
        link_module_into_scene, localize_linked_module_in_scene, reload_linked_modules_in_scene,
        LinkModuleOptions, ModuleImportOptions, ModuleImportTarget,
    };
    use tessel_core::{
        Command, GroupPath, GroupTypeFile, HistoryStack, LinkedModuleOverride,
        NodeMaterialOverride, PrimitiveKind, Transform,
    };

    let work_dir = unique_test_dir("ts3_linked_modules");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. Author standalone external `.tessel` (v3) bundle `chair.tessel`.
    let chair_dir = work_dir.join("chair.tessel");
    let mut chair_scene = SceneState::new();
    Command::CreatePrimitiveMesh {
        name: "ChairSeat".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut chair_scene)
    .unwrap();
    save_asset_bundle(
        &chair_dir,
        &chair_scene,
        &SaveBundleOptions::default().with_asset_type_file(GroupTypeFile::LowPoly),
    )
    .unwrap();
    let original_chair_meta = fs::read(chair_dir.join("meta")).unwrap();

    // 2. Link `chair.tessel` into a fresh `.tesselstudio` scene with non-destructive overrides.
    let mut studio = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut studio, Command::SetStudioWorkspace(true))
        .unwrap();

    let override_tr = Transform {
        translation: Vec3::new(5.0, 0.0, 2.0),
        ..Transform::default()
    };
    let override_mat = NodeMaterialOverride {
        color_tint: [1.5, 0.4, 0.2],
        roughness_offset: 0.2,
        ..NodeMaterialOverride::default()
    };
    let link_rep = link_module_into_scene(
        &mut studio,
        Some(&mut history),
        &chair_dir,
        &LinkModuleOptions {
            import: ModuleImportOptions {
                target: ModuleImportTarget::Studio,
                group_name_override: Some("lobby".into()),
                child_group_name_override: Some("chair_a".into()),
                ..Default::default()
            },
            relative_source_path: "chair.tessel".into(),
            overrides: LinkedModuleOverride {
                transform: Some(override_tr),
                visible: Some(false),
                material_override: Some(override_mat),
                variant: Some("oak".into()),
            },
        },
    )
    .unwrap();
    assert_eq!(link_rep.group_path, "group-scenes/lobby/chair_a");
    assert_eq!(link_rep.variant.as_deref(), Some("oak"));
    // Source `.tessel` must never be mutated by linking.
    assert_eq!(
        fs::read(chair_dir.join("meta")).unwrap(),
        original_chair_meta
    );

    let child_gp = GroupPath::new(&link_rep.group_path).unwrap();
    let root_id = studio.render_refs[&child_gp].root_node_id.unwrap();
    assert_eq!(
        studio.nodes[&root_id].transform.translation,
        Vec3::new(5.0, 0.0, 2.0)
    );
    assert!(!studio.nodes[&root_id].visible);
    assert_eq!(
        studio.node_extras[&root_id]
            .get("linked_variant")
            .map(String::as_str),
        Some("oak")
    );
    let mesh_id = studio.render_refs[&child_gp]
        .member_node_ids
        .iter()
        .copied()
        .find(|id| studio.lowpoly_meshes.contains_key(id))
        .unwrap();
    assert_eq!(studio.node_material_overrides[&mesh_id], override_mat);

    // 3. Save & reload `.tesselstudio` -> `linked_module` persists in `studio/ref` and `studio/manifest.json`!
    let studio_dir = work_dir.join("assembly.tesselstudio");
    save_studio_bundle(&studio_dir, &studio, &SaveBundleOptions::default()).unwrap();
    let manifest_bytes =
        fs::read(studio_dir.join("studio").join(STUDIO_MANIFEST_FILENAME)).unwrap();
    let manifest = decode_studio_manifest_json(&manifest_bytes).unwrap();
    assert_eq!(
        manifest.groups["group-scenes/lobby/chair_a"]
            .linked_module
            .as_ref()
            .map(|m| m.source_path.as_str()),
        Some("chair.tessel")
    );
    let mut reloaded_studio = load_studio_bundle(&studio_dir).unwrap().scene;
    assert!(reloaded_studio.render_refs[&child_gp]
        .linked_module
        .is_some());

    // 4. Reload when source is unchanged -> O(1) skip (`unchanged_count == 1`).
    let noop = reload_linked_modules_in_scene(
        &mut reloaded_studio,
        Some(&mut history),
        &work_dir,
        false,
        None,
        false,
    )
    .unwrap();
    assert_eq!(noop.unchanged_count, 1);
    assert_eq!(noop.reloaded_count, 0);

    // 5. Modify external `chair.tessel` (add a backrest mesh) and reload -> fresh geometry + overrides preserved!
    Command::CreatePrimitiveMesh {
        name: "ChairBackrest".into(),
        kind: PrimitiveKind::Cube,
        size: 0.8,
        material: PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut chair_scene)
    .unwrap();
    save_asset_bundle(
        &chair_dir,
        &chair_scene,
        &SaveBundleOptions::default().with_asset_type_file(GroupTypeFile::LowPoly),
    )
    .unwrap();

    let mut studio_hist = HistoryStack::new();
    let rel_rep = reload_linked_modules_in_scene(
        &mut reloaded_studio,
        Some(&mut studio_hist),
        &work_dir,
        false,
        None,
        false,
    )
    .unwrap();
    assert_eq!(rel_rep.reloaded_count, 1);
    assert_eq!(rel_rep.unchanged_count, 0);
    let new_root = reloaded_studio.render_refs[&child_gp].root_node_id.unwrap();
    assert_eq!(
        reloaded_studio.nodes[&new_root].transform.translation,
        Vec3::new(5.0, 0.0, 2.0)
    );
    assert!(!reloaded_studio.nodes[&new_root].visible);
    let reloaded_meshes: Vec<_> = reloaded_studio.render_refs[&child_gp]
        .member_node_ids
        .iter()
        .copied()
        .filter(|id| reloaded_studio.lowpoly_meshes.contains_key(id))
        .collect();
    assert_eq!(reloaded_meshes.len(), 2);
    for mid in &reloaded_meshes {
        assert_eq!(reloaded_studio.node_material_overrides[mid], override_mat);
    }

    // Undo restores exact 1-mesh state; Redo restores 2-mesh state!
    studio_hist.undo(&mut reloaded_studio).unwrap();
    let undone_meshes = reloaded_studio.render_refs[&child_gp]
        .member_node_ids
        .iter()
        .filter(|id| reloaded_studio.lowpoly_meshes.contains_key(id))
        .count();
    assert_eq!(undone_meshes, 1);
    studio_hist.redo(&mut reloaded_studio).unwrap();
    let redone_meshes = reloaded_studio.render_refs[&child_gp]
        .member_node_ids
        .iter()
        .filter(|id| reloaded_studio.lowpoly_meshes.contains_key(id))
        .count();
    assert_eq!(redone_meshes, 2);

    // 6. Localize detaches the link while preserving all 2 meshes & overrides!
    let loc_rep =
        localize_linked_module_in_scene(&mut reloaded_studio, Some(&mut studio_hist), &child_gp)
            .unwrap();
    assert_eq!(loc_rep.previous_source_path, "chair.tessel");
    assert!(reloaded_studio.render_refs[&child_gp]
        .linked_module
        .is_none());
    assert_eq!(
        reloaded_studio.render_refs[&child_gp]
            .member_node_ids
            .iter()
            .filter(|id| reloaded_studio.lowpoly_meshes.contains_key(id))
            .count(),
        2
    );
    // Undo localize re-attaches the link!
    studio_hist.undo(&mut reloaded_studio).unwrap();
    assert!(reloaded_studio.render_refs[&child_gp]
        .linked_module
        .is_some());

    // 7. Missing external `.tessel` link is flagged by `studio_doctor` (`MissingExternalLink`).
    fs::remove_dir_all(&chair_dir).unwrap();
    let mut doc_report = tessel_core::diagnose_studio_scene(&reloaded_studio);
    crate::bundle::check_external_links_in_scene(&reloaded_studio, &[&work_dir], &mut doc_report);
    assert!(doc_report
        .issues
        .iter()
        .any(|i| i.kind == tessel_core::StudioDoctorIssueKind::MissingExternalLink));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ts4_group_palette_namespacing_overflow_import_and_scenarios_bundle_roundtrip() {
    use crate::bundle::{import_module_into_scene, ModuleImportOptions, ModuleImportTarget};
    use tessel_core::{
        Command, GroupPath, GroupTypeFile, HistoryStack, PaletteEntry, PrimitiveKind,
        StudioScenario,
    };

    let work_dir = unique_test_dir("ts4_pal_scenario");
    fs::create_dir_all(&work_dir).unwrap();

    // 1. Author external `.tessel` with a unique neon cyan color not present in the saturated studio palette.
    let prop_dir = work_dir.join("neon_prop.tessel");
    let mut prop_scene = SceneState::new();
    let neon_color = Rgba8::rgb(12, 244, 233);
    prop_scene.palette.set(
        PaletteIndex::new(1).unwrap(),
        PaletteEntry::matte("NeonCyan", neon_color),
    );
    Command::CreatePrimitiveMesh {
        name: "NeonSign".into(),
        kind: PrimitiveKind::Cube,
        size: 1.0,
        material: PaletteIndex::new(1).unwrap(),
    }
    .apply(&mut prop_scene)
    .unwrap();
    save_asset_bundle(
        &prop_dir,
        &prop_scene,
        &SaveBundleOptions::default().with_asset_type_file(GroupTypeFile::LowPoly),
    )
    .unwrap();

    // 2. Saturate global studio palette to ALL 255 slots with warm shades!
    let mut studio = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut studio, Command::SetStudioWorkspace(true))
        .unwrap();
    for raw in 1u8..=255 {
        studio.palette.set(
            PaletteIndex::new(raw).unwrap(),
            PaletteEntry::matte(format!("Warm_{raw}"), Rgba8::rgb(200, raw, 10)),
        );
    }
    assert_eq!(studio.palette.len(), 255);

    // 3. Import `neon_prop.tessel` into `.tesselstudio` -> auto-namespaces into MainGroup palette with ZERO color loss!
    let rep = import_module_into_scene(
        &mut studio,
        Some(&mut history),
        &prop_dir,
        &ModuleImportOptions {
            target: ModuleImportTarget::Studio,
            group_name_override: Some("cyber_zone".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let main_gp = GroupPath::studio_group("cyber_zone").unwrap();
    assert!(studio.group_palettes.contains_key(&main_gp));
    let imported_mesh_id = rep
        .allocated_node_ids
        .iter()
        .copied()
        .find(|id| studio.lowpoly_meshes.contains_key(id))
        .unwrap();
    let used_idx = studio.lowpoly_meshes[&imported_mesh_id].faces[0].material;
    assert_eq!(
        studio
            .palette_entry_for_node(imported_mesh_id, used_idx)
            .unwrap()
            .color,
        neon_color
    );

    // 4. Add Studio Scenario (`Sunset`), save `.tesselstudio`, reload, and verify manifest + roundtrip!
    let mut sunset = StudioScenario::preset("sunset").unwrap();
    sunset.group_visibility.insert(main_gp.clone(), false);
    history
        .execute(&mut studio, Command::UpsertStudioScenario(Box::new(sunset)))
        .unwrap();
    history
        .execute(
            &mut studio,
            Command::SetActiveStudioScenario(Some("Sunset".into())),
        )
        .unwrap();

    let studio_dir = work_dir.join("cyber_city.tesselstudio");
    save_studio_bundle(&studio_dir, &studio, &SaveBundleOptions::default()).unwrap();
    let manifest_bytes =
        fs::read(studio_dir.join("studio").join(STUDIO_MANIFEST_FILENAME)).unwrap();
    let manifest = decode_studio_manifest_json(&manifest_bytes).unwrap();
    assert!(manifest
        .group_palette_namespaces
        .contains("group-scenes/cyber_zone"));
    assert_eq!(manifest.active_scenario.as_deref(), Some("Sunset"));
    assert!(manifest.scenarios.contains("Sunset"));

    let reloaded = load_studio_bundle(&studio_dir).unwrap().scene;
    assert_eq!(
        reloaded
            .palette_entry_for_node(imported_mesh_id, used_idx)
            .unwrap()
            .color,
        neon_color
    );
    assert_eq!(
        reloaded.studio_scenarios.active_scenario.as_deref(),
        Some("Sunset")
    );
    assert_eq!(
        reloaded.effective_scenario_visibility_for_node(imported_mesh_id),
        Some(false)
    );

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ts5_multi_rig_studio_bundle_roundtrip_and_multi_skin_glb_parseback() {
    use crate::bundle::{decode_studio_manifest_json, STUDIO_MANIFEST_FILENAME};
    use crate::gltf::export_glb_bytes;
    use crate::ExportPreset;
    use tessel_core::{
        CharacterRig, Command, GroupPath, GroupTypeFile, HistoryStack, MasterSequencerTarget,
        MasterSequencerTrack, PaletteIndex, PrimitiveKind, SceneState, Transform,
    };

    let work_dir = unique_test_dir("ts5_multi_rig_bundle_glb");
    fs::create_dir_all(&work_dir).unwrap();

    let mut studio = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut studio, Command::SetStudioWorkspace(true))
        .unwrap();

    let main_a = GroupPath::studio_group("hero_a").unwrap();
    let child_a = main_a.join("body").unwrap();
    let main_b = GroupPath::studio_group("hero_b").unwrap();
    let child_b = main_b.join("body").unwrap();
    let main_stage = GroupPath::studio_group("stage").unwrap();
    let child_stage = main_stage.join("floor").unwrap();

    for (gp, label, x) in [
        (&main_a, "HeroA", -2.0),
        (&child_a, "BodyA", 0.0),
        (&main_b, "HeroB", 2.0),
        (&child_b, "BodyB", 0.0),
        (&main_stage, "Stage", 0.0),
        (&child_stage, "Floor", 0.0),
    ] {
        history
            .execute(
                &mut studio,
                Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: label.into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform {
                        translation: glam::Vec3::new(x, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();
    }

    for (child, name) in [
        (&child_a, "HeroAMesh"),
        (&child_b, "HeroBMesh"),
        (&child_stage, "StageFloor"),
    ] {
        history
            .execute(
                &mut studio,
                Command::CreateInStudioChildGroup {
                    child_group_path: child.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: name.into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.2,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
    }

    // Attach 2 independent scoped rigs + Master Sequencer tracks.
    let mut rig_a = CharacterRig::biped_template();
    for bone in &mut rig_a.bones {
        if bone.parent.is_none() {
            bone.rest_local.translation.x = -2.0;
        }
    }
    let mut rig_b = CharacterRig::biped_template();
    for bone in &mut rig_b.bones {
        if bone.parent.is_none() {
            bone.rest_local.translation.x = 2.0;
        }
    }
    history
        .execute(
            &mut studio,
            Command::UpsertScopedRig {
                rig_id: "hero_a_rig".into(),
                group_path: main_a.clone(),
                rig: Box::new(rig_a),
            },
        )
        .unwrap();
    history
        .execute(
            &mut studio,
            Command::UpsertScopedRig {
                rig_id: "hero_b_rig".into(),
                group_path: main_b.clone(),
                rig: Box::new(rig_b),
            },
        )
        .unwrap();
    history
        .execute(
            &mut studio,
            Command::UpsertMasterSequencerTrack(MasterSequencerTrack::new(
                "lane_a",
                MasterSequencerTarget::ScopedRig {
                    rig_id: "hero_a_rig".into(),
                    clip_index: 1,
                },
            )),
        )
        .unwrap();
    history
        .execute(
            &mut studio,
            Command::UpsertMasterSequencerTrack(MasterSequencerTrack::new(
                "lane_b",
                MasterSequencerTarget::ScopedRig {
                    rig_id: "hero_b_rig".into(),
                    clip_index: 0,
                },
            )),
        )
        .unwrap();

    // 1. `.tesselstudio` multi-rig bundle save, manifest inspection, and full load roundtrip.
    let bundle_dir = work_dir.join("multi_rig_scene.tesselstudio");
    save_studio_bundle(&bundle_dir, &studio, &SaveBundleOptions::default()).unwrap();
    let manifest_bytes =
        fs::read(bundle_dir.join("studio").join(STUDIO_MANIFEST_FILENAME)).unwrap();
    let manifest = decode_studio_manifest_json(&manifest_bytes).unwrap();
    assert_eq!(manifest.scoped_rig_count, 2);
    assert_eq!(manifest.master_sequencer_tracks, 2);
    assert_eq!(
        manifest.groups["group-scenes/hero_a"].rig_id.as_deref(),
        Some("hero_a_rig")
    );
    assert_eq!(
        manifest.groups["group-scenes/hero_b"].rig_id.as_deref(),
        Some("hero_b_rig")
    );

    let reloaded = load_studio_bundle(&bundle_dir).unwrap().scene;
    assert_eq!(reloaded.scoped_rigs.len(), 2);
    assert_eq!(reloaded.master_sequencer.tracks.len(), 2);
    assert!(reloaded.scoped_rigs.contains_key("hero_a_rig"));
    assert!(reloaded.scoped_rigs.contains_key("hero_b_rig"));

    // 2. `.glb` export parse-back verifies 2 isolated glTF skins with disjoint joint indices!
    let (glb_bytes, tri_count) = export_glb_bytes(&reloaded, ExportPreset::default()).unwrap();
    assert!(
        tri_count >= 36,
        "expected 3 cubes (36 tris), got {tri_count}"
    );
    let gltf_doc = gltf::Gltf::from_slice(&glb_bytes).expect("multi-rig GLB must parse cleanly");
    assert_eq!(
        gltf_doc.skins().count(),
        2,
        "expected exactly 2 isolated glTF skins for 2 scoped rigs"
    );
    let skin_joints: Vec<std::collections::BTreeSet<usize>> = gltf_doc
        .skins()
        .map(|s| s.joints().map(|j| j.index()).collect())
        .collect();
    assert!(
        skin_joints[0].is_disjoint(&skin_joints[1]),
        "scoped rig skins must have strictly disjoint joint node indices"
    );
    assert!(
        gltf_doc.animations().count() >= 4,
        "expected namespaced animation clips from both scoped rigs"
    );

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn ts6_group_streaming_load_eviction_incremental_save_and_reload_roundtrip() {
    use crate::bundle::{
        decode_studio_manifest_json, load_studio_bundle_streaming, stream_reload_studio_group,
        STUDIO_MANIFEST_FILENAME,
    };
    use tessel_core::{GroupLoadState, HistoryStack};

    let work_dir = unique_test_dir("ts6_group_streaming");
    fs::create_dir_all(&work_dir).unwrap();

    let mut studio = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut studio, Command::SetStudioWorkspace(true))
        .unwrap();

    let mut created_meshes = Vec::new();
    for (main_name, child_name, mesh_name, x_off, state) in [
        (
            "loaded_zone",
            "hall",
            "HallCube",
            -4.0,
            GroupLoadState::Loaded,
        ),
        (
            "proxy_zone",
            "tower",
            "TowerCube",
            0.0,
            GroupLoadState::ProxyBbox,
        ),
        (
            "unloaded_zone",
            "depot",
            "DepotCube",
            4.0,
            GroupLoadState::Unloaded,
        ),
    ] {
        let main_gp = GroupPath::studio_group(main_name).unwrap();
        let child_gp = main_gp.join(child_name).unwrap();
        history
            .execute(
                &mut studio,
                Command::CreateStudioGroup {
                    group_path: main_gp.clone(),
                    name: main_name.into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut studio,
                Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: child_name.into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut studio,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: mesh_name.into(),
                        kind: PrimitiveKind::Cube,
                        size: 2.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let mesh_id = studio.selected_node.unwrap();
        history
            .execute(
                &mut studio,
                Command::SetNodeTransform {
                    node_id: mesh_id,
                    transform: Transform {
                        translation: Vec3::new(x_off, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();
        let _ = studio.recompute_render_ref_bounds(&child_gp);
        let _ = studio.recompute_render_ref_bounds(&main_gp);
        history
            .execute(
                &mut studio,
                Command::SetGroupLoadState {
                    group_path: main_gp.clone(),
                    load_state: state,
                },
            )
            .unwrap();
        created_meshes.push((main_gp, child_gp, mesh_id));
    }

    let bundle_dir = work_dir.join("city_stream.tesselstudio");
    save_studio_bundle(&bundle_dir, &studio, &SaveBundleOptions::default()).unwrap();

    // 1. Canonical manifest records load_state accurately.
    let manifest_bytes =
        fs::read(bundle_dir.join("studio").join(STUDIO_MANIFEST_FILENAME)).unwrap();
    let manifest = decode_studio_manifest_json(&manifest_bytes).unwrap();
    assert_eq!(
        manifest.groups["group-scenes/loaded_zone"].load_state,
        GroupLoadState::Loaded
    );
    assert_eq!(
        manifest.groups["group-scenes/proxy_zone"].load_state,
        GroupLoadState::ProxyBbox
    );
    assert_eq!(
        manifest.groups["group-scenes/unloaded_zone"].load_state,
        GroupLoadState::Unloaded
    );

    // 2. Streaming load hydrates ONLY `loaded_zone` heavy mesh into RAM, keeping stubs & world_aabb for proxy/unloaded!
    let mut streamed = load_studio_bundle_streaming(&bundle_dir).unwrap().scene;
    let (loaded_main, _, loaded_mesh) = &created_meshes[0];
    let (proxy_main, proxy_child, proxy_mesh) = &created_meshes[1];
    let (unloaded_main, unloaded_child, unloaded_mesh) = &created_meshes[2];

    assert_eq!(streamed.lowpoly_meshes.len(), 1);
    assert!(streamed.lowpoly_meshes.contains_key(loaded_mesh));
    assert!(!streamed.lowpoly_meshes.contains_key(proxy_mesh));
    assert!(!streamed.lowpoly_meshes.contains_key(unloaded_mesh));
    assert!(streamed.nodes.contains_key(proxy_mesh));
    assert!(streamed.nodes.contains_key(unloaded_mesh));
    assert!(streamed.group_has_evicted_payloads(proxy_child));
    assert!(streamed.group_has_evicted_payloads(unloaded_child));
    // World AABB proxy bounds survive streaming load cleanly.
    let (pmin, pmax) = streamed.render_refs[proxy_child].world_aabb_vecs();
    assert!((pmax - pmin).length() > 1.0);
    assert!(tessel_core::validate_studio_hierarchy(&streamed).is_ok());

    // 3. Incremental save while proxy/unloaded groups are evicted preserves their on-disk item files!
    let mut sh = HistoryStack::new();
    sh.execute(
        &mut streamed,
        Command::SetNodeTransform {
            node_id: *loaded_mesh,
            transform: Transform {
                translation: Vec3::new(-5.0, 0.0, 0.0),
                ..Transform::default()
            },
        },
    )
    .unwrap();
    let _ = streamed.recompute_render_ref_bounds(loaded_main);
    save_studio_bundle(&bundle_dir, &streamed, &SaveBundleOptions::default()).unwrap();

    // 4. Transition proxy & unloaded groups back to Loaded and stream them back from disk!
    for mgp in [proxy_main, unloaded_main] {
        sh.execute(
            &mut streamed,
            Command::SetGroupLoadState {
                group_path: mgp.clone(),
                load_state: GroupLoadState::Loaded,
            },
        )
        .unwrap();
        let restored = stream_reload_studio_group(&bundle_dir, &mut streamed, mgp).unwrap();
        assert_eq!(restored, 1);
    }
    assert_eq!(streamed.lowpoly_meshes.len(), 3);
    assert_eq!(
        streamed.lowpoly_meshes[proxy_mesh].triangle_count(),
        studio.lowpoly_meshes[proxy_mesh].triangle_count()
    );
    assert_eq!(
        streamed.lowpoly_meshes[unloaded_mesh].triangle_count(),
        studio.lowpoly_meshes[unloaded_mesh].triangle_count()
    );

    let _ = fs::remove_dir_all(&work_dir);
}
