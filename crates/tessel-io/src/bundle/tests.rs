use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec3;
use tessel_core::{
    BatchingMode, BoneId, CollisionProfile, Command, FrameIndex, GroupPath, GroupTypeFile,
    MeshTexture, OccluderRole, PaletteIndex, PixelCoord, PixelEdit, PrimitiveKind, RenderRefEntry,
    Rgba8, SceneState, SkinBinding, StudioRenderConfig, VoxelCoord,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::bundle::codec::{compress_zstd, decompress_zstd_bounded, encode_msgpack_named};
use crate::bundle::{
    convert_legacy_tessel, inspect_bundle_kind, load_asset_bundle, load_modular_bundle,
    load_studio_bundle, save_asset_bundle, save_modular_bundle, save_studio_bundle,
    save_studio_bundle_and_mark_clean, BundleKind, LegacyConversionOptions, SaveBundleOptions,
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
    let thumb = vec![0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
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

    let gp_showroom = GroupPath::studio_group("zona_f_showroom").unwrap();
    let gp_coupe = gp_showroom.join("sports_coupe").unwrap();
    let gp_sign = GroupPath::studio_group("papan_menu_digital").unwrap();
    let gp_voxel = GroupPath::studio_group("voxel_props").unwrap();

    // Group 1: low-poly showroom (also test filename collision with child-group name "sports_coupe").
    Command::CreatePrimitiveMesh {
        name: "Lantai dan Dinding".into(),
        kind: PrimitiveKind::Cube,
        size: 8.0,
        material: PaletteIndex::new(2).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let floor_id = scene.selected_node.unwrap();

    Command::CreatePrimitiveMesh {
        name: "sports_coupe".into(), // Intentionally matches child-group folder name!
        kind: PrimitiveKind::Cube,
        size: 0.5,
        material: PaletteIndex::new(4).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    let plinth_id = scene.selected_node.unwrap();

    let mut ref_showroom = RenderRefEntry::new(gp_showroom.clone(), GroupTypeFile::LowPoly);
    ref_showroom.zone_id = "floor_1_showroom".into();
    ref_showroom.connected_zones.insert("atrium".into());
    ref_showroom.occluder_role = OccluderRole::Occluder;
    ref_showroom.collision_profile = CollisionProfile::StaticTrimesh;
    ref_showroom.batching_mode = BatchingMode::StaticBatch;
    ref_showroom.macro_landmark = true;
    ref_showroom.set_world_aabb(Vec3::new(-4.0, 0.0, -4.0), Vec3::new(4.0, 4.0, 4.0));
    ref_showroom.member_node_ids = BTreeSet::from([floor_id, plinth_id]);
    scene.render_refs.insert(gp_showroom.clone(), ref_showroom);

    // Child-group 1a: mid-poly sports_coupe with rig + animations.
    Command::CreatePrimitiveMesh {
        name: "Body dan Roda".into(),
        kind: PrimitiveKind::Sphere,
        size: 2.0,
        material: PaletteIndex::new(5).unwrap(),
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

    let mut ref_coupe = RenderRefEntry::new(gp_coupe.clone(), GroupTypeFile::MidPoly);
    ref_coupe.zone_id = "floor_1_showroom".into();
    ref_coupe.occluder_role = OccluderRole::Occludee;
    ref_coupe.collision_profile = CollisionProfile::ConvexOrBox;
    ref_coupe.batching_mode = BatchingMode::Instanced;
    ref_coupe.view_range_override = Some([12.0, 35.0, 80.0]);
    ref_coupe.member_node_ids.insert(coupe_id);
    if let Some(rr) = rig_root_id {
        ref_coupe.member_node_ids.insert(rr);
    }
    scene.render_refs.insert(gp_coupe.clone(), ref_coupe);

    // Group 2: pixel papan_menu_digital.
    Command::CreatePixelCanvas {
        name: "Layar Promo".into(),
        width: 16,
        height: 16,
    }
    .apply(&mut scene)
    .unwrap();
    let sign_id = scene.active_pixel_node().unwrap();
    let mut ref_sign = RenderRefEntry::new(gp_sign.clone(), GroupTypeFile::Pixel);
    ref_sign.zone_id = "floor_1_showroom".into();
    ref_sign.member_node_ids.insert(sign_id);
    scene.render_refs.insert(gp_sign.clone(), ref_sign);

    // Group 3: voxel props.
    Command::CreateVoxelVolume {
        name: "Kiosk Bench".into(),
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
    let mut ref_voxel = RenderRefEntry::new(gp_voxel.clone(), GroupTypeFile::Voxel);
    ref_voxel.zone_id = "atrium".into();
    ref_voxel.member_node_ids.insert(voxel_id);
    scene.render_refs.insert(gp_voxel.clone(), ref_voxel);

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
    assert_eq!(rep1.written_groups, 4);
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
    assert_eq!(rep2.skipped_groups, 4);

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
    assert_eq!(rep3.skipped_groups, 3);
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

    // 5. Remove `voxel_props` group & node -> post-commit GC removes stale files & directory.
    scene.render_refs.remove(&gp_voxel);
    scene.nodes.remove(&vx_id);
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
    // 1. Parallel decode across 8 groups x 6 items = 48 items.
    let mut scene = SceneState::new();
    scene.studio_render_config = StudioRenderConfig::studio_default();
    for g in 0..8 {
        let gp = GroupPath::studio_group(&format!("zone_{g}")).unwrap();
        let mut entry = RenderRefEntry::new(gp.clone(), GroupTypeFile::LowPoly);
        entry.zone_id = format!("z{g}");
        for i in 0..6 {
            Command::CreatePrimitiveMesh {
                name: format!("Prop_{g}_{i}"),
                kind: PrimitiveKind::Cube,
                size: 0.5 + (i as f32) * 0.1,
                material: PaletteIndex::new(((g + i) % 12 + 1) as u8).unwrap(),
            }
            .apply(&mut scene)
            .unwrap();
            let nid = scene.selected_node.unwrap();
            entry.member_node_ids.insert(nid);
        }
        scene.render_refs.insert(gp, entry);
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
    assert_eq!(first.scene.nodes.len(), 48);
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

    let thumb = vec![0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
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
    assert_eq!(loaded.scene.nodes.len(), 3);
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::new("group-scenes/pixel_assets").unwrap()].type_file,
        GroupTypeFile::Pixel
    );
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::new("group-scenes/voxel_assets").unwrap()].type_file,
        GroupTypeFile::Voxel
    );
    assert_eq!(
        loaded.scene.render_refs[&GroupPath::new("group-scenes/poly_assets").unwrap()].type_file,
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
