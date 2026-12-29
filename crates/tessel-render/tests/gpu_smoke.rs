use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());

use glam::Vec3;
use tessel_core::{
    AppMode, Face, MeshTexture, NodeKind, PaletteIndex, PixelCanvas, PixelCoord, PolyMesh,
    SceneNode, SceneState, Transform, ViewportShadingMode, VoxelCoord, VoxelVolume,
};
use tessel_render::{OrbitCamera, PixelCamera2D, ViewportRenderer};

fn request_test_device_with_recommended_features(
    use_recommended: bool,
) -> Option<(
    wgpu::Device,
    wgpu::Queue,
    wgpu::AdapterInfo,
    MutexGuard<'static, ()>,
)> {
    let guard = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .or_else(|| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
    })?;

    let info = adapter.get_info();
    let required_features = if use_recommended {
        tessel_render::recommended_device_features(adapter.features())
    } else {
        wgpu::Features::empty()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("tessel-render-gpu-smoke"),
            required_features,
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .ok()?;
    Some((device, queue, info, guard))
}

fn request_test_device() -> Option<(
    wgpu::Device,
    wgpu::Queue,
    wgpu::AdapterInfo,
    MutexGuard<'static, ()>,
)> {
    request_test_device_with_recommended_features(false)
}

#[test]
fn smoke_nonfiltering_sampler_3d_pipelines_and_readback() {
    let Some((device, queue, info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    eprintln!(
        "GPU smoke adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Voxel;

    // Populate a voxel so the default palette texture + NonFiltering sampler path is drawn.
    let vox_id = scene.allocate_node_id();
    scene.nodes.insert(
        vox_id,
        SceneNode {
            id: vox_id,
            name: "SmokeVoxel".into(),
            kind: NodeKind::VoxelVolume,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut vol = VoxelVolume::new();
    vol.set(
        VoxelCoord::new(0, 0, 0),
        Some(PaletteIndex::new(1).unwrap()),
    );
    scene.voxel_volumes.insert(vox_id, vol);

    // Add a custom-textured + normal-mapped lowpoly mesh to exercise custom bind groups
    // with NonFiltering sampler + textureSample on both palette_tex and normal_tex.
    let mesh_id = scene.allocate_node_id();
    scene.nodes.insert(
        mesh_id,
        SceneNode {
            id: mesh_id,
            name: "SmokeMesh".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut mesh = PolyMesh::new();
    mesh.vertices = vec![
        Vec3::new(-0.5, 0.0, 0.5),
        Vec3::new(0.5, 0.0, 0.5),
        Vec3::new(0.5, 1.0, 0.5),
        Vec3::new(-0.5, 1.0, 0.5),
    ];
    mesh.faces = vec![Face::with_uvs(
        vec![0, 1, 2, 3],
        PaletteIndex::new(2).unwrap(),
        vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    )];
    mesh.texture = Some(MeshTexture {
        width: 2,
        height: 2,
        rgba: vec![
            255, 64, 64, 255, 64, 255, 64, 255, 64, 64, 255, 255, 255, 255, 64, 255,
        ],
    });
    mesh.normal_map = Some(MeshTexture {
        width: 2,
        height: 2,
        rgba: vec![
            128, 128, 255, 255, 128, 128, 255, 255, 128, 128, 255, 255, 128, 128, 255, 255,
        ],
    });
    scene
        .lowpoly_meshes
        .insert(mesh_id, std::sync::Arc::new(mesh));
    scene.mark_modified();

    viewport.sync_scene(&device, &queue, &scene, None, None);

    let mut cam = OrbitCamera::new();
    cam.distance = 4.0;
    let cam_2d = PixelCamera2D::new();

    for mode in [ViewportShadingMode::Pbr, ViewportShadingMode::NprSumie] {
        scene.shading_mode = mode;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-3d-encoder"),
        });
        viewport.render(&queue, &mut encoder, &scene, &cam, &cam_2d, 1.0, false);
        queue.submit(Some(encoder.finish()));

        let (w, h, rgba) = viewport
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("3D viewport RGBA readback must succeed");
        assert_eq!((w, h), (64, 64));
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert!(
            rgba.iter().any(|&b| b != 0),
            "rendered frame should not be all zeros"
        );
    }

    let png = viewport
        .capture_png_bytes(&device, &queue)
        .expect("PNG readback must succeed");
    assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on 3D NonFiltering sampler pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_nonfiltering_sampler_pixel_2d_pipeline_and_readback() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!(
            "skipping Pixel 2D GPU smoke test: no compatible GPU or software adapter available"
        );
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Pixel;

    let pix_id = scene.allocate_node_id();
    scene.nodes.insert(
        pix_id,
        SceneNode {
            id: pix_id,
            name: "SmokePixel".into(),
            kind: NodeKind::PixelCanvas,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut canvas = PixelCanvas::new(16, 16).unwrap();
    if let Some(frame) = canvas.current_frame_mut() {
        if let Some(layer) = frame.layers.first_mut() {
            layer.set(PixelCoord::new(0, 0), Some(PaletteIndex::new(1).unwrap()));
        }
    }
    scene.pixel_canvases.insert(pix_id, canvas);
    scene.selected_node = Some(pix_id);
    scene.mark_modified();

    viewport.sync_scene(&device, &queue, &scene, None, None);

    let cam_3d = OrbitCamera::new();
    let cam_2d = PixelCamera2D::new();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-pixel-2d-encoder"),
    });
    viewport.render(&queue, &mut encoder, &scene, &cam_3d, &cam_2d, 1.0, false);
    queue.submit(Some(encoder.finish()));

    let (w, h, rgba) = viewport
        .capture_rgba_bytes(&device, &queue)
        .expect("Pixel 2D viewport RGBA readback must succeed");
    assert_eq!((w, h), (64, 64));
    assert_eq!(rgba.len(), 64 * 64 * 4);
    assert!(
        rgba.iter().any(|&b| b != 0),
        "pixel 2D frame should not be all zeros"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on Pixel 2D NonFiltering sampler pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_4x_msaa_and_npr_slots_pipeline_and_readback() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!(
            "skipping 4x MSAA + NPR slots GPU smoke test: no compatible GPU or software adapter available"
        );
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    assert_eq!(viewport.sample_count(), 1);

    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.shading_mode = ViewportShadingMode::NprSumie;
    scene.npr_look.msaa_samples = 4;

    let mesh_id = scene.allocate_node_id();
    scene.nodes.insert(
        mesh_id,
        SceneNode {
            id: mesh_id,
            name: "NprHead".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut mesh = tessel_core::mesh::ops::create_primitive(
        tessel_core::PrimitiveKind::Cube,
        1.0,
        PaletteIndex::new(2).unwrap(),
    );
    mesh.texture = Some(MeshTexture::solid(
        4,
        4,
        tessel_core::Rgba8::rgba(240, 220, 200, 255),
    ));
    mesh.matcap_map = Some(MeshTexture::solid(
        4,
        4,
        tessel_core::Rgba8::rgba(210, 210, 230, 255),
    ));
    mesh.face_sdf_map = Some(MeshTexture::solid(
        4,
        4,
        tessel_core::Rgba8::rgba(180, 180, 180, 255),
    ));
    mesh.hatching_ramp_map = Some(MeshTexture::solid(
        4,
        4,
        tessel_core::Rgba8::rgba(200, 140, 80, 255),
    ));
    mesh.material.matcap_strength = 0.5;
    mesh.material.hatching_scale = 4.0;
    mesh.material.face_sdf_light_override = Some([0.6, 0.3, 0.7]);
    scene
        .lowpoly_meshes
        .insert(mesh_id, std::sync::Arc::new(mesh));
    scene.mark_modified();

    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(viewport.sample_count(), 4);

    let mut cam = OrbitCamera::new();
    cam.distance = 3.5;
    let cam_2d = PixelCamera2D::new();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-4x-msaa-encoder"),
    });
    viewport.render(&queue, &mut encoder, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(encoder.finish()));

    let (w, h, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("4x MSAA resolved RGBA readback must succeed");
    assert_eq!((w, h), (64, 64));
    assert_eq!(rgba.len(), 64 * 64 * 4);
    assert!(
        rgba.iter().any(|&b| b != 0),
        "4x MSAA resolved frame should not be all zeros"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on 4x MSAA + NPR slots pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_h1_hdr_aces_fog_palette_lut_and_minimized_resize() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Voxel;
    scene.npr_look.msaa_samples = 4;
    scene.post_process = tessel_core::PostProcessSettings {
        bloom_enabled: false,
        exposure: 1.25,
        aces_enabled: true,
        fog_enabled: true,
        fog_color: [0.12, 0.16, 0.24],
        fog_density: 0.04,
        fog_start: 2.0,
        fog_height_falloff: 0.2,
        ..Default::default()
    };

    // Neon emissive voxel via Palette Material LUT.
    let neon_idx = PaletteIndex::new(9).unwrap();
    let mut neon_entry =
        tessel_core::PaletteEntry::matte("Neon", tessel_core::Rgba8::rgb(255, 180, 40));
    neon_entry.emissive = 8.0;
    scene.palette.set(neon_idx, neon_entry);

    let vox_id = scene.allocate_node_id();
    scene.nodes.insert(
        vox_id,
        SceneNode {
            id: vox_id,
            name: "NeonVoxel".into(),
            kind: NodeKind::VoxelVolume,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut vol = VoxelVolume::new();
    vol.set(VoxelCoord::new(0, 0, 0), Some(neon_idx));
    scene.voxel_volumes.insert(vox_id, vol);
    scene.mark_modified();

    // Minimized window safety (0x0 clamped to 1x1) followed by restore to 64x64.
    assert!(viewport.resize(&device, 0, 0));
    assert_eq!(viewport.size(), (1, 1));
    assert!(viewport.resize(&device, 64, 64));
    assert_eq!(viewport.size(), (64, 64));

    viewport.sync_scene(&device, &queue, &scene, None, None);

    let mut cam = OrbitCamera::new();
    cam.distance = 2.0;
    let cam_2d = PixelCamera2D::new();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-h1-hdr-encoder"),
    });
    viewport.render(&queue, &mut encoder, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(encoder.finish()));

    let (w, h, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("H1 HDR+ACES+Fog readback must succeed");
    assert_eq!((w, h), (64, 64));
    assert!(rgba.iter().any(|&b| b != 0));

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on H1 HDR pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_h2_dual_kawase_bloom_glow_and_npr_bypass() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Voxel;

    let neon_idx = PaletteIndex::new(12).unwrap();
    let mut neon =
        tessel_core::PaletteEntry::matte("BrightCore", tessel_core::Rgba8::rgb(255, 220, 120));
    neon.emissive = 12.0;
    scene.palette.set(neon_idx, neon);

    let vox_id = scene.allocate_node_id();
    scene.nodes.insert(
        vox_id,
        SceneNode {
            id: vox_id,
            name: "BloomBeacon".into(),
            kind: NodeKind::VoxelVolume,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut vol = VoxelVolume::new();
    vol.set(VoxelCoord::new(0, 0, 0), Some(neon_idx));
    scene.voxel_volumes.insert(vox_id, vol);
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.distance = 2.0;
    let cam_2d = PixelCamera2D::new();

    let render_frame = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-h2-bloom"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        let (_, _, rgba) = vp
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("H2 readback must succeed");
        rgba
    };

    // 1. PBR mode: bloom OFF vs bloom ON must increase surrounding brightness via mip halo.
    scene.shading_mode = ViewportShadingMode::Pbr;
    scene.post_process.bloom_enabled = false;
    let rgba_off = render_frame(&mut viewport, &scene);
    let sum_off: u64 = rgba_off
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum();

    scene.post_process.bloom_enabled = true;
    scene.post_process.bloom_threshold = 0.8;
    scene.post_process.bloom_intensity = 1.25;
    let rgba_on = render_frame(&mut viewport, &scene);
    let sum_on: u64 = rgba_on
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum();
    assert!(
        sum_on > sum_off,
        "Dual-Kawase bloom must spread visible HDR glow into surrounding pixels (sum_on={sum_on}, sum_off={sum_off})"
    );

    // 2. NPR Sumi-e mode: bloom must be bypassed completely (bit-identical output).
    scene.shading_mode = ViewportShadingMode::NprSumie;
    scene.post_process.bloom_enabled = false;
    let npr_off = render_frame(&mut viewport, &scene);
    scene.post_process.bloom_enabled = true;
    let npr_on = render_frame(&mut viewport, &scene);
    assert_eq!(
        npr_off, npr_on,
        "NPR Sumi-e mode must bypass Dual-Kawase bloom completely"
    );

    // 3. Minimized resize (0x0 -> 1x1 -> 64x64) with bloom ON must stay valid.
    scene.shading_mode = ViewportShadingMode::Pbr;
    assert!(viewport.resize(&device, 0, 0));
    let _ = render_frame(&mut viewport, &scene);
    assert!(viewport.resize(&device, 64, 64));
    let _ = render_frame(&mut viewport, &scene);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on H2 Dual-Kawase bloom pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_h3_glass_refraction_split_voxel_and_4x_msaa() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Voxel;
    scene.npr_look.msaa_samples = 4;
    scene.post_process.bloom_enabled = true;
    scene.post_process.fog_enabled = true;

    let wall_idx = PaletteIndex::new(1).unwrap();
    let glass_idx = PaletteIndex::new(15).unwrap();
    let mut glass_entry =
        tessel_core::PaletteEntry::matte("CrystalGlass", tessel_core::Rgba8::rgb(170, 230, 255));
    glass_entry.transmission = 0.9;
    glass_entry.ior = 1.5;
    glass_entry.roughness = 0.12;
    scene.palette.set(glass_idx, glass_entry);

    // Mixed opaque + glass voxel volume with active rig skinning.
    let vox_id = scene.allocate_node_id();
    scene.nodes.insert(
        vox_id,
        SceneNode {
            id: vox_id,
            name: "GlassLantern".into(),
            kind: NodeKind::VoxelVolume,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut vol = VoxelVolume::new();
    vol.set(VoxelCoord::new(0, 0, 0), Some(wall_idx));
    vol.set(VoxelCoord::new(0, 0, 1), Some(glass_idx));
    vol.set(VoxelCoord::new(1, 0, 1), Some(glass_idx));
    scene.voxel_volumes.insert(vox_id, vol);

    // Refractive Low-Poly glass quad + AlphaMode::Blend quad at different depths.
    for (name, z, is_glass) in [("GlassPane", 0.6_f32, true), ("MistPlane", 0.3_f32, false)] {
        let mid = scene.allocate_node_id();
        scene.nodes.insert(
            mid,
            SceneNode {
                id: mid,
                name: name.into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        let mut mesh = PolyMesh::new();
        mesh.vertices = vec![
            Vec3::new(-0.4, 0.0, z),
            Vec3::new(0.4, 0.0, z),
            Vec3::new(0.4, 0.8, z),
            Vec3::new(-0.4, 0.8, z),
        ];
        mesh.faces = vec![Face::with_uvs(
            vec![0, 1, 2, 3],
            wall_idx,
            vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        )];
        if is_glass {
            mesh.material.transmission = 0.85;
            mesh.material.ior = 1.48;
            mesh.material.roughness = 0.1;
        } else {
            mesh.material.alpha_mode = tessel_core::AlphaMode::Blend;
        }
        scene.lowpoly_meshes.insert(mid, std::sync::Arc::new(mesh));
    }
    scene.character_rig = Some(tessel_core::CharacterRig::biped_template());
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.distance = 2.5;
    let cam_2d = PixelCamera2D::new();

    // Render with 4x MSAA + Pass 2.5 glass refraction + Bloom + Fog, plus minimized resize.
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-h3-glass-4x"),
    });
    viewport.render(&queue, &mut enc, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(enc.finish()));
    let (w, h, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("H3 4x MSAA glass readback must succeed");
    assert_eq!((w, h), (64, 64));
    assert!(rgba.iter().any(|&b| b != 0));

    // Also test 1x sample count + minimized resize safety.
    scene.npr_look.msaa_samples = 1;
    scene.mark_modified();
    assert!(viewport.resize(&device, 0, 0));
    assert!(viewport.resize(&device, 64, 64));
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-h3-glass-1x"),
    });
    viewport.render(&queue, &mut enc2, &scene, &cam, &cam_2d, 1.0, true);
    queue.submit(Some(enc2.finish()));
    let _ = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("H3 1x glass readback must succeed");

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on H3 glass/translucent pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_q1_large_scene_distance_grid_and_shadow() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    tessel_core::Command::CreatePrimitiveMesh {
        name: "GiantMonolith".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 120.0,
        material: PaletteIndex::new(3).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();

    viewport.sync_scene(&device, &queue, &scene, None, None);

    let mut cam = OrbitCamera::new();
    cam.target = glam::Vec3::new(0.0, 60.0, 0.0);
    cam.set_distance(320.0);
    assert!((cam.distance - 320.0).abs() < 1e-4);
    let cam_2d = PixelCamera2D::new();

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-q1-large-scene"),
    });
    viewport.render(&queue, &mut enc, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(enc.finish()));

    let (w, h, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("Q1 large-scene readback must succeed");
    assert_eq!((w, h), (64, 64));
    // Center pixel must hit the 120m cube (far brighter than the dark #0B0E14 clear color).
    let center_idx = ((h / 2) * w + (w / 2)) as usize * 4;
    let center_luma = u32::from(rgba[center_idx])
        + u32::from(rgba[center_idx + 1])
        + u32::from(rgba[center_idx + 2]);
    assert!(
        center_luma > 80,
        "120m object at distance=320m should not be clipped by far plane (center luma={center_luma})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on Q1 large-scene render: {validation_err:?}"
    );
}

#[test]
fn smoke_s3_dynamic_environment_lighting_grid_and_sumie() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    tessel_core::Command::CreatePrimitiveMesh {
        name: "S3Cube".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.5,
        material: PaletteIndex::new(3).unwrap(),
    }
    .apply(&mut scene)
    .unwrap();
    // Attach normal_map + ao_map on untextured palette mesh to exercise dual-UV surface_uv + ao_tex live.
    let cube_id = scene.selected_node.unwrap();
    tessel_core::Command::SetMeshNormalMap {
        node_id: cube_id,
        normal_map: Some(tessel_core::MeshTexture::solid(
            16,
            16,
            tessel_core::Rgba8::rgba(128, 128, 255, 255),
        )),
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::SetMeshAoMap {
        node_id: cube_id,
        ao_map: Some(tessel_core::MeshTexture::solid(
            16,
            16,
            tessel_core::Rgba8::rgba(200, 200, 200, 255),
        )),
    }
    .apply(&mut scene)
    .unwrap();

    // Washi paper background + custom grid/ground shadow + dynamic 3-point lighting
    scene.environment = tessel_core::EnvironmentSettings::washi_paper();
    scene.environment.grid_spacing = 2.0;
    scene.environment.grid_opacity = 0.6;
    scene.lighting = tessel_core::LightingSettings {
        shadow_strength: 0.75,
        key_light_color: [1.0, 0.98, 0.9],
        key_intensity: 1.2,
        ambient_intensity: 0.9,
        fill_intensity: 0.35,
        rim_intensity: 0.25,
    };
    scene.sumie = tessel_core::SumieSettings {
        band_thresholds: [0.2, 0.6],
        paper_grain_scale: 30.0,
        ink_rim_power: 3.2,
        outline_distance_scale: 0.1,
        ..Default::default()
    };
    scene.post_process.bloom_enabled = true;
    scene.post_process.bloom_radius = 1.5;
    scene.post_process.allow_post_process_in_npr = true;
    scene.mark_modified();

    viewport.sync_scene(&device, &queue, &scene, None, None);

    let cam = OrbitCamera::new();
    let cam_2d = PixelCamera2D::new();

    // Render PBR with Washi background — top-left background corner must be bright (Washi paper)
    let mut enc1 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-s3-pbr-washi"),
    });
    viewport.render(&queue, &mut enc1, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(enc1.finish()));
    let (w, h, rgba_pbr) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("S3 PBR Washi readback must succeed");
    assert_eq!((w, h), (64, 64));
    let corner_luma = u32::from(rgba_pbr[0]) + u32::from(rgba_pbr[1]) + u32::from(rgba_pbr[2]);
    assert!(
        corner_luma > 350,
        "Washi paper background corner should be bright (luma={corner_luma})"
    );

    // Switch to Sumi-e with opt-in bloom + extended Sumi-e shader params
    scene.shading_mode = tessel_core::ViewportShadingMode::NprSumie;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-s3-npr-sumie"),
    });
    viewport.render(&queue, &mut enc2, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(enc2.finish()));
    let _ = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("S3 NPR Sumi-e readback must succeed");

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on S3 dynamic environment/lighting/sumie render: {validation_err:?}"
    );
}

#[test]
fn smoke_b3_draft_mode_grid_and_encoded_formats() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.post_process.bloom_enabled = true;
    tessel_core::Command::CreatePrimitiveMesh {
        name: "B3Box".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 1.5,
        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
    }
    .apply(&mut scene)
    .unwrap();

    let cam = OrbitCamera::new();
    let cam_2d = PixelCamera2D::new();

    // 1. Standard 4x MSAA render
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    let mut enc1 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-b3-standard"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc1,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: false,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc1.finish()));
    let (w1, h1, rgba_std) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("B3 standard readback must succeed");
    assert_eq!((w1, h1), (64, 64));

    // 2. Draft mode (1x MSAA, skipped shadow & bloom)
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, true);
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-b3-draft"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc2,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: true,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc2.finish()));
    let (w2, h2, rgba_draft) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("B3 draft readback must succeed");
    assert_eq!((w2, h2), (64, 64));

    // 3. Return to 4x MSAA to verify clean state transition back
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    let mut enc3 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-b3-restore"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc3,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: false,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc3.finish()));
    let _ = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("B3 restore readback must succeed");

    // 4. Encode real GPU readback to PNG/JPEG/WebP and 2x2 contact sheet
    let png = tessel_render::encode_rgba_image(
        w2,
        h2,
        &rgba_draft,
        tessel_render::ImageOutputFormat::Png,
        85,
    )
    .unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let jpg = tessel_render::encode_rgba_image(
        w2,
        h2,
        &rgba_draft,
        tessel_render::ImageOutputFormat::Jpeg,
        75,
    )
    .unwrap();
    assert!(jpg.starts_with(&[0xFF, 0xD8, 0xFF]));
    let webp = tessel_render::encode_rgba_image(
        w2,
        h2,
        &rgba_draft,
        tessel_render::ImageOutputFormat::Webp,
        85,
    )
    .unwrap();
    assert!(webp.starts_with(b"RIFF") && &webp[8..12] == b"WEBP");

    let (gw, gh, grid_rgba) = tessel_render::compose_rgba_grid_2x2(
        &[
            (w1, h1, rgba_std.clone()),
            (w2, h2, rgba_draft.clone()),
            (w1, h1, rgba_std),
            (w2, h2, rgba_draft),
        ],
        64,
        64,
    )
    .unwrap();
    assert_eq!((gw, gh), (128, 128));
    assert_eq!(grid_rgba.len(), 128 * 128 * 4);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on B3 draft/grid pipeline: {validation_err:?}"
    );
}

#[test]
fn smoke_a2_pixel_dirty_rect_partial_upload_matches_full_render() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Pixel))
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePixelCanvas {
                name: "DirtyRectCanvas".into(),
                width: 512,
                height: 512,
            },
        )
        .unwrap();
    let nid = scene.active_pixel_node().unwrap();
    let lid = scene.pixel_canvases[&nid].frames[0].layers[0].id;
    let red = PaletteIndex::new(2).unwrap();

    let cam_3d = OrbitCamera::new();
    let mut cam_2d = PixelCamera2D::new();
    cam_2d.fit_canvas([128.0, 128.0], (512, 512));

    // Initial sync: must perform 1 full upload.
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(viewport.pixel_full_upload_count(), 1);
    assert_eq!(viewport.pixel_partial_upload_count(), 0);

    // Draw a localized 16x16 block strictly inside tile (0,0) -> must trigger partial upload ONLY!
    let mut edits = Vec::new();
    for y in 20..36 {
        for x in 20..36 {
            edits.push(tessel_core::PixelEdit {
                coord: tessel_core::PixelCoord::new(x, y),
                color: Some(red),
            });
        }
    }
    history
        .execute(
            &mut scene,
            tessel_core::Command::DrawPixels {
                node_id: nid,
                frame: tessel_core::FrameIndex(0),
                layer_id: lid,
                edits,
            },
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.pixel_full_upload_count(),
        1,
        "localized edit must NOT trigger a full-canvas re-upload"
    );
    assert_eq!(
        viewport.pixel_partial_upload_count(),
        1,
        "localized edit must perform a partial dirty-rect/tile upload"
    );

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-a2-partial"),
    });
    viewport.render(&queue, &mut enc, &scene, &cam_3d, &cam_2d, 1.0, false);
    queue.submit(Some(enc.finish()));
    let (_, _, rgba_partial) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("A2 partial readback must succeed");

    // Compare against a fresh ViewportRenderer doing a full upload: must be bit-identical!
    let mut fresh = ViewportRenderer::new(&device, 128, 128);
    fresh.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(fresh.pixel_full_upload_count(), 1);
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-a2-full"),
    });
    fresh.render(&queue, &mut enc2, &scene, &cam_3d, &cam_2d, 1.0, false);
    queue.submit(Some(enc2.finish()));
    let (_, _, rgba_full) = fresh
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("A2 full readback must succeed");
    assert_eq!(
        rgba_partial, rgba_full,
        "partial dirty-rect tile upload must render bit-identically to full upload"
    );

    // F8: 2nd render in Pixel mode with identical state must hit ViewportFrameCacheKey!
    assert_eq!(viewport.viewport_render_count(), 1);
    let mut enc_cached = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-a2-cached"),
    });
    viewport.render(
        &queue,
        &mut enc_cached,
        &scene,
        &cam_3d,
        &cam_2d,
        1.0,
        false,
    );
    queue.submit(Some(enc_cached.finish()));
    assert_eq!(
        viewport.viewport_render_count(),
        1,
        "identical Pixel-mode frame must reuse cached viewport texture (F8)"
    );

    // F1: Restoring a cloned scene via ReplaceSceneState must trigger full re-upload via tracker_uid mismatch!
    let mut alt_scene = scene.clone();
    alt_scene.pixel_canvases.get_mut(&nid).unwrap().frames[0].layers[0]
        .set(tessel_core::PixelCoord::new(0, 0), Some(red));
    history
        .execute(
            &mut scene,
            tessel_core::Command::ReplaceSceneState(std::sync::Arc::new(alt_scene)),
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.pixel_full_upload_count(),
        2,
        "ReplaceSceneState with a different PixelDirtyTracker UID must force a full GPU upload (F1)"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on A2 partial pixel upload: {validation_err:?}"
    );
}

#[test]
fn smoke_a3_draft_mode_chunk_rebuild_shadow_and_viewport_caching() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Voxel))
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateVoxelVolume {
                name: "TwoChunkVol".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    let c1 = PaletteIndex::new(3).unwrap();
    // Populate 2 non-adjacent chunks: (0,0,0) and (2,0,0)
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_id,
                edits: vec![
                    tessel_core::VoxelEdit {
                        coord: VoxelCoord::new(2, 2, 2),
                        color: Some(c1),
                    },
                    tessel_core::VoxelEdit {
                        coord: VoxelCoord::new(34, 2, 2),
                        color: Some(c1),
                    },
                ],
            },
        )
        .unwrap();

    // Add 2 textured custom low-poly cubes so we can verify per-node GPU cache reuse!
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "CubeA".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: c1,
            },
        )
        .unwrap();
    let cube_a = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::FillMeshTexture {
                node_id: cube_a,
                color: tessel_core::Rgba8::rgb(200, 120, 60),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "CubeB".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: c1,
            },
        )
        .unwrap();
    let cube_b = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::FillMeshTexture {
                node_id: cube_b,
                color: tessel_core::Rgba8::rgb(60, 140, 220),
            },
        )
        .unwrap();

    // 1. Initial sync builds 2 chunks + 2 low-poly custom meshes
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    assert_eq!(viewport.voxel_chunk_rebuild_count(), 2);
    assert_eq!(viewport.lowpoly_node_rebuild_count(), 2);
    assert_eq!(viewport.custom_mesh_upload_count(), 2);

    // 2. Edit 1 voxel inside chunk (0,0,0) ONLY -> must rebuild 1 chunk, 0 low-poly nodes, 0 custom uploads!
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_id,
                edits: vec![tessel_core::VoxelEdit {
                    coord: VoxelCoord::new(3, 2, 2),
                    color: Some(c1),
                }],
            },
        )
        .unwrap();
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    assert_eq!(
        viewport.voxel_chunk_rebuild_count(),
        3,
        "only the 1 dirty chunk should be re-meshed"
    );
    assert_eq!(
        viewport.lowpoly_node_rebuild_count(),
        2,
        "untouched low-poly nodes must not be re-triangulated"
    );
    assert_eq!(
        viewport.custom_mesh_upload_count(),
        2,
        "untouched textured meshes must reuse existing GPU textures/buffers"
    );

    // 3. Render Frame 1 -> renders viewport (1) & shadow map (1).
    let mut cam = OrbitCamera::new();
    let cam_2d = PixelCamera2D::new();
    let run_render = |vp: &ViewportRenderer, sc: &SceneState, c: &OrbitCamera, draft: bool| {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-a3"),
        });
        vp.render_with_options(
            &queue,
            &mut enc,
            sc,
            c,
            &cam_2d,
            1.0,
            tessel_render::ViewportRenderOptions {
                render_preview: false,
                draft_mode: draft,
            },
            sc.light_azimuth,
            sc.light_elevation,
        );
        queue.submit(Some(enc.finish()));
    };

    run_render(&viewport, &scene, &cam, false);
    assert_eq!(viewport.viewport_render_count(), 1);
    assert_eq!(viewport.shadow_map_render_count(), 1);

    // 4. Re-render with IDENTICAL state (inactive viewport UI repaint) -> skips ALL GPU passes!
    run_render(&viewport, &scene, &cam, false);
    assert_eq!(
        viewport.viewport_render_count(),
        1,
        "identical viewport frame must reuse cached color texture"
    );
    assert_eq!(viewport.shadow_map_render_count(), 1);

    // 5. Orbit camera ONLY -> re-renders viewport (2), but CACHES shadow map (still 1)!
    cam.yaw += 0.45;
    run_render(&viewport, &scene, &cam, false);
    assert_eq!(viewport.viewport_render_count(), 2);
    assert_eq!(
        viewport.shadow_map_render_count(),
        1,
        "shadow map must stay cached when only camera moves"
    );

    // 6. Move sun light direction -> invalidates shadow map cache (now 2)!
    let next_az = scene.light_azimuth + 0.5;
    let cur_el = scene.light_elevation;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetLightDirection {
                azimuth: next_az,
                elevation: cur_el,
            },
        )
        .unwrap();
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    run_render(&viewport, &scene, &cam, false);
    assert_eq!(viewport.viewport_render_count(), 3);
    assert_eq!(
        viewport.shadow_map_render_count(),
        2,
        "moving light direction must re-render shadow map"
    );

    // 6b. Non-geometry edit (SelectNode) must NOT invalidate the shadow map cache (F9)!
    history
        .execute(&mut scene, tessel_core::Command::SelectNode(Some(cube_a)))
        .unwrap();
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    run_render(&viewport, &scene, &cam, false);
    assert_eq!(
        viewport.shadow_map_render_count(),
        2,
        "selection-only change must NOT re-render the shadow map (F9)"
    );

    // 6c. Changing rigid bone binding on a mesh must invalidate the 3D per-node mesh cache (F3)!
    history
        .execute(&mut scene, tessel_core::Command::ApplyBipedRig)
        .unwrap();
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    let rebuilds_before_bind = viewport.lowpoly_node_rebuild_count();
    history
        .execute(
            &mut scene,
            tessel_core::Command::BindNodeToBone {
                node_id: cube_a,
                bone_id: Some(tessel_core::BoneId(1)),
            },
        )
        .unwrap();
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    assert!(
        viewport.lowpoly_node_rebuild_count() > rebuilds_before_bind,
        "BindNodeToBone must invalidate low-poly skinning cache (F3)"
    );

    // 7. Toggle Draft Mode via Command Bus -> bypasses 4x MSAA & shadow map pass (count stays 2)!
    history
        .execute(&mut scene, tessel_core::Command::SetDraftMode(true))
        .unwrap();
    scene.npr_look.msaa_samples = 4;
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, scene.draft_mode);
    assert_eq!(viewport.sample_count(), 1);
    let shadow_before_draft = viewport.shadow_map_render_count();
    run_render(&viewport, &scene, &cam, scene.draft_mode);
    assert_eq!(
        viewport.shadow_map_render_count(),
        shadow_before_draft,
        "draft mode must skip 2048x2048 shadow map pass"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on A3 draft/cache pipeline: {validation_err:?}"
    );
}

#[test]
fn b1_c2a_c3b_background_soft_shadows_and_node_overrides_gpu_smoke() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "Pillar".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(3).unwrap(),
            },
        )
        .unwrap();
    let mesh_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::PaintMeshGradient {
                node_id: mesh_id,
                params: tessel_core::PaintGradientParams::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeMaterialOverride {
                node_id: mesh_id,
                override_data: Some(tessel_core::NodeMaterialOverride {
                    color_tint: [1.15, 0.9, 0.85],
                    roughness_offset: -0.2,
                    ..Default::default()
                }),
            },
        )
        .unwrap();

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let cam = OrbitCamera::new();
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-b1-c2a-c3b"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("readback must succeed")
            .2
    };

    // 1. Solid background + soft shadows (C2a)
    let mut env = tessel_core::EnvironmentSettings::dark_studio();
    env.shadow_softness = 2.5;
    env.shadow_bias = 0.001;
    env.shadow_normal_bias = 1.25;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetEnvironmentSettings(env),
        )
        .unwrap();
    let solid_rgba = render_capture(&mut viewport, &scene);

    // 2. Gradient background (B1)
    env.background_mode = tessel_core::ViewportBackgroundMode::Gradient;
    env.background_secondary_color = [0.2, 0.45, 0.85];
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetEnvironmentSettings(env),
        )
        .unwrap();
    let grad_rgba = render_capture(&mut viewport, &scene);
    assert_ne!(
        solid_rgba, grad_rgba,
        "Gradient background must differ from Solid"
    );

    // 3. Checkerboard background (B1)
    env.background_mode = tessel_core::ViewportBackgroundMode::Checkerboard;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetEnvironmentSettings(env),
        )
        .unwrap();
    let checker_rgba = render_capture(&mut viewport, &scene);
    assert_ne!(
        grad_rgba, checker_rgba,
        "Checkerboard background must differ from Gradient"
    );

    // 4. Procedural Sky background (Sunset preset, B1)
    let sky_env = tessel_core::EnvironmentSettings::from_sky_preset(tessel_core::SkyPreset::Sunset);
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetEnvironmentSettings(sky_env),
        )
        .unwrap();
    let sky_rgba = render_capture(&mut viewport, &scene);
    assert_ne!(
        solid_rgba, sky_rgba,
        "Procedural Sky must differ from Solid"
    );

    // 5. Pixel mode fallback for Sky -> Solid without validation error
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMode(tessel_core::AppMode::Pixel),
        )
        .unwrap();
    let _pixel_sky_fallback = render_capture(&mut viewport, &scene);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on B1/C2a/C3b GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn x3_glass_shadow_softness_parity_and_composed_shaders_gpu_smoke() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    // Large refractive glass slab receiving a cast shadow from an opaque caster above.
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "GlassReceiver".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(3).unwrap(),
            },
        )
        .unwrap();
    let glass_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: glass_id,
                transform: Transform {
                    translation: Vec3::new(0.0, 0.0, 0.0),
                    scale: Vec3::new(4.0, 0.2, 4.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: glass_id,
                material: tessel_core::MeshMaterial {
                    metallic: 0.0,
                    roughness: 0.25,
                    emissive: [0.0, 0.0, 0.0],
                    emissive_intensity: 0.0,
                    transmission: 0.65,
                    ior: 1.5,
                    cast_shadow: false,
                    receive_shadow: true,
                    unlit: false,
                    alpha_mode: tessel_core::AlphaMode::Opaque,
                    ..tessel_core::MeshMaterial::default()
                },
            },
        )
        .unwrap();

    // Opaque shadow caster suspended above the glass receiver.
    // Explicitly disable `receive_shadow` on the caster so `GlassReceiver` (`glass_3d.wgsl`) is
    // the sole shadow receiver in the frame, isolating `glass_3d.wgsl` softness parity.
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "ShadowCaster".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(2).unwrap(),
            },
        )
        .unwrap();
    let caster_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: caster_id,
                material: tessel_core::MeshMaterial {
                    cast_shadow: true,
                    receive_shadow: false,
                    ..tessel_core::MeshMaterial::default()
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: caster_id,
                transform: Transform {
                    translation: Vec3::new(0.25, 1.35, 0.25),
                    scale: Vec3::new(0.9, 0.9, 0.9),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    history
        .execute(&mut scene, tessel_core::Command::SelectNode(None))
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetLightDirection {
                azimuth: 0.65,
                elevation: 0.85,
            },
        )
        .unwrap();

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let mut cam = OrbitCamera::new();
    cam.target = glam::Vec3::new(0.0, 0.25, 0.0);
    cam.distance = 4.2;
    cam.yaw = 0.7;
    cam.pitch = 0.6;
    let cam_2d = PixelCamera2D::new();

    let render_with_softness = |vp: &mut ViewportRenderer,
                                sc: &mut SceneState,
                                hist: &mut tessel_core::HistoryStack,
                                softness: f32|
     -> Vec<u8> {
        let mut env = tessel_core::EnvironmentSettings::dark_studio();
        env.shadow_softness = softness;
        env.shadow_bias = 0.0005;
        env.shadow_normal_bias = 1.0;
        hist.execute(sc, tessel_core::Command::SetEnvironmentSettings(env))
            .unwrap();
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-x3-glass-shadow"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, false);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("X3 glass shadow readback must succeed")
            .2
    };

    // Negative control: with `GlassReceiver.receive_shadow = false`, changing `shadow_softness`
    // must produce bit-identical frames, proving `ShadowCaster` & `opaque_copy_tex` do not confound.
    let mut glass_mat = scene.lowpoly_meshes[&glass_id].material;
    glass_mat.receive_shadow = false;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: glass_id,
                material: glass_mat,
            },
        )
        .unwrap();
    let unshadowed_hard = render_with_softness(&mut viewport, &mut scene, &mut history, 0.0);
    let unshadowed_soft = render_with_softness(&mut viewport, &mut scene, &mut history, 3.5);
    assert_eq!(
        unshadowed_hard, unshadowed_soft,
        "opaque caster & unshadowed glass must be bit-identical across shadow_softness changes"
    );

    // Positive isolation: enable `receive_shadow` on `GlassReceiver` only.
    glass_mat.receive_shadow = true;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: glass_id,
                material: glass_mat,
            },
        )
        .unwrap();
    let hard_rgba = render_with_softness(&mut viewport, &mut scene, &mut history, 0.0);
    let soft_rgba = render_with_softness(&mut viewport, &mut scene, &mut history, 3.5);
    assert_ne!(
        hard_rgba, unshadowed_hard,
        "glass_3d.wgsl must visibly receive cast shadows at softness=0.0"
    );
    assert_ne!(
        soft_rgba, unshadowed_soft,
        "glass_3d.wgsl must visibly receive cast shadows at softness=3.5"
    );
    assert_ne!(
        hard_rgba, soft_rgba,
        "glass_3d.wgsl must respond to shadow_softness parity with mesh_3d.wgsl (16-tap Poisson vs hard 1-tap)"
    );

    // Also smoke-test NPR Sumi-e outline_hull shader composition.
    scene.shading_mode = ViewportShadingMode::NprSumie;
    scene.mark_modified();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let mut enc_npr = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-x3-npr-outline"),
    });
    viewport.render(&queue, &mut enc_npr, &scene, &cam, &cam_2d, 1.0, false);
    queue.submit(Some(enc_npr.finish()));
    let (_, _, npr_rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("X3 NPR outline readback must succeed");
    assert_ne!(
        soft_rgba, npr_rgba,
        "NPR Sumi-e outline_hull render must differ visibly from PBR glass render"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on X3 composed shaders / glass shadow softness test: {validation_err:?}"
    );
}

#[test]
fn smoke_b4_viewport_background_modes_3d_and_pixel_fallback() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping B4 background GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.post_process.bloom_enabled = false;
    scene.post_process.fog_enabled = false;

    let mut cam = OrbitCamera::new();
    cam.distance = 4.0;
    cam.pitch = 0.05;
    let cam_2d = PixelCamera2D::new();

    let render_bg = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-b4-bg"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, false);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("B4 background RGBA readback must succeed")
            .2
    };

    let pixel_rgb = |rgba: &[u8], x: usize, y: usize| -> [u8; 3] {
        let idx = (y * 64 + x) * 4;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2]]
    };

    // 1. 3D Solid mode: bright red vs default dark studio.
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.85, 0.15, 0.15];
    let solid_red = render_bg(&mut viewport, &scene);
    let top_solid = pixel_rgb(&solid_red, 32, 4);
    let bot_solid = pixel_rgb(&solid_red, 32, 60);
    assert_eq!(
        top_solid, bot_solid,
        "Solid 3D background must be uniform vertically"
    );
    assert!(
        top_solid[0] > top_solid[2].saturating_add(80),
        "Solid red background should be red-dominant, got {top_solid:?}"
    );

    // 2. 3D Gradient mode: red bottom -> blue top.
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Gradient;
    scene.environment.background_color = [0.9, 0.1, 0.1];
    scene.environment.background_secondary_color = [0.1, 0.1, 0.9];
    let grad_3d = render_bg(&mut viewport, &scene);
    let top_grad = pixel_rgb(&grad_3d, 32, 2);
    let bot_grad = pixel_rgb(&grad_3d, 32, 61);
    assert!(
        top_grad[2] > top_grad[0] && bot_grad[0] > bot_grad[2],
        "Gradient 3D background must transition from red bottom ({bot_grad:?}) to blue top ({top_grad:?})"
    );

    // 3. 3D Checkerboard mode: adjacent 16px screen-space cells must alternate cleanly.
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Checkerboard;
    scene.environment.background_color = [0.05, 0.05, 0.05];
    scene.environment.background_secondary_color = [0.92, 0.92, 0.92];
    let checker_3d = render_bg(&mut viewport, &scene);
    let cell_a = pixel_rgb(&checker_3d, 4, 4);
    let cell_b = pixel_rgb(&checker_3d, 20, 4);
    let luma_a = u32::from(cell_a[0]) + u32::from(cell_a[1]) + u32::from(cell_a[2]);
    let luma_b = u32::from(cell_b[0]) + u32::from(cell_b[1]) + u32::from(cell_b[2]);
    assert!(
        luma_a.abs_diff(luma_b) > 200,
        "Checkerboard 3D adjacent 16px cells must contrast strongly (cell_a={cell_a:?}, cell_b={cell_b:?})"
    );

    // 4. 3D Sky mode: Sunset vs Night vs Custom (plus 4x MSAA validation).
    scene.environment =
        tessel_core::EnvironmentSettings::from_sky_preset(tessel_core::SkyPreset::Sunset);
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    let sky_sunset = render_bg(&mut viewport, &scene);

    scene.environment =
        tessel_core::EnvironmentSettings::from_sky_preset(tessel_core::SkyPreset::Night);
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    let sky_night = render_bg(&mut viewport, &scene);

    let sum_luma = |rgba: &[u8]| -> u64 {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
            .sum()
    };
    assert!(
        sum_luma(&sky_sunset) > sum_luma(&sky_night),
        "Sunset procedural sky must be visibly brighter than Night sky"
    );

    // Exercise Sky mode under 4x MSAA to verify BackgroundPass MSAA pipeline rebuild.
    scene.npr_look.msaa_samples = 4;
    scene.environment =
        tessel_core::EnvironmentSettings::from_sky_preset(tessel_core::SkyPreset::Custom);
    scene.environment.sky_horizon_color = [0.9, 0.7, 0.3];
    scene.environment.sky_zenith_color = [0.1, 0.3, 0.8];
    scene.environment.sky_sun_glow = 1.2;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    let sky_custom_msaa = render_bg(&mut viewport, &scene);
    assert_ne!(sky_custom_msaa, sky_night);

    // 5. 2D Pixel mode: Solid, Gradient, Checkerboard, and Sky -> Solid fallback parity.
    scene.active_mode = AppMode::Pixel;
    scene.npr_look.msaa_samples = 1;
    scene.environment = tessel_core::EnvironmentSettings::dark_studio();
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.2, 0.7, 0.3];
    let pixel_solid = render_bg(&mut viewport, &scene);

    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Gradient;
    scene.environment.background_color = [0.9, 0.1, 0.1];
    scene.environment.background_secondary_color = [0.1, 0.1, 0.9];
    let pixel_grad = render_bg(&mut viewport, &scene);
    let p_top = pixel_rgb(&pixel_grad, 32, 2);
    let p_bot = pixel_rgb(&pixel_grad, 32, 61);
    assert!(
        p_top[2] > p_top[0] && p_bot[0] > p_bot[2],
        "Gradient 2D Pixel background must transition red bottom ({p_bot:?}) to blue top ({p_top:?})"
    );

    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Checkerboard;
    scene.environment.background_color = [0.05, 0.05, 0.05];
    scene.environment.background_secondary_color = [0.92, 0.92, 0.92];
    let pixel_checker = render_bg(&mut viewport, &scene);
    let pc_a = pixel_rgb(&pixel_checker, 4, 4);
    let pc_b = pixel_rgb(&pixel_checker, 20, 4);
    let pl_a = u32::from(pc_a[0]) + u32::from(pc_a[1]) + u32::from(pc_a[2]);
    let pl_b = u32::from(pc_b[0]) + u32::from(pc_b[1]) + u32::from(pc_b[2]);
    assert!(
        pl_a.abs_diff(pl_b) > 200,
        "Checkerboard 2D Pixel adjacent 16px cells must contrast strongly (a={pc_a:?}, b={pc_b:?})"
    );

    // Sky mode in Pixel 2D must fall back cleanly to Solid using `background_color`.
    scene.environment =
        tessel_core::EnvironmentSettings::from_sky_preset(tessel_core::SkyPreset::Sunset);
    scene.environment.background_color = [0.2, 0.7, 0.3];
    let pixel_sky_fallback = render_bg(&mut viewport, &scene);
    assert_eq!(
        pixel_sky_fallback, pixel_solid,
        "Sky mode in AppMode::Pixel must fall back bit-identically to Solid background_color"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on B4 viewport background smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c1a_ibl_and_hemisphere_lighting_3d() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    let white_idx = PaletteIndex::new(1).unwrap();
    tessel_core::Command::SetPaletteEntry {
        index: white_idx,
        entry: tessel_core::PaletteEntry {
            name: "NeutralWhite".into(),
            color: tessel_core::Rgba8::rgba(235, 235, 235, 255),
            roughness: 0.85,
            metallic: 0.0,
            emissive: 0.0,
            transmission: 0.0,
            ior: 1.5,
            ..tessel_core::PaletteEntry::matte(
                "NeutralWhite",
                tessel_core::Rgba8::rgb(255, 255, 255),
            )
        },
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::CreatePrimitiveMesh {
        name: "C1aSphere".into(),
        kind: tessel_core::PrimitiveKind::Sphere,
        size: 2.0,
        material: white_idx,
    }
    .apply(&mut scene)
    .unwrap();
    let sphere_id = scene.selected_node.unwrap();

    // Isolate indirect lighting (key/fill/rim = 0) so Hemisphere & IBL contributions are unambiguous.
    scene.lighting = tessel_core::LightingSettings {
        shadow_strength: 0.0,
        key_light_color: [1.0, 1.0, 1.0],
        key_intensity: 0.0,
        ambient_intensity: 1.0,
        fill_intensity: 0.0,
        rim_intensity: 0.0,
    };
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.0, 0.0, 0.0];
    scene.post_process.aces_enabled = false;
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = glam::Vec3::new(0.0, 1.0, 0.0);
    cam.distance = 2.8;
    cam.yaw = 0.0;
    cam.pitch = 0.2;
    let cam_2d = PixelCamera2D::new();

    let render_frame = |vp: &mut ViewportRenderer, sc: &SceneState, c: &OrbitCamera| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c1a"),
        });
        vp.render(&queue, &mut enc, sc, c, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        let (w, h, rgba) = vp
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C1a GPU readback must succeed");
        assert_eq!((w, h), (64, 64));
        rgba
    };
    let sample_avg_rgb = |rgba: &[u8], y_range: std::ops::Range<usize>| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in y_range {
            for x in 24..40 {
                let idx = (y * 64 + x) * 4;
                sum[0] += f32::from(rgba[idx]);
                sum[1] += f32::from(rgba[idx + 1]);
                sum[2] += f32::from(rgba[idx + 2]);
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };

    // 1. Hemisphere Light: red sky + green ground bounce (IBL disabled).
    scene.environment.ibl_enabled = false;
    scene.environment.hemisphere_sky_color = [1.0, 0.05, 0.05];
    scene.environment.hemisphere_ground_color = [0.05, 1.0, 0.05];
    scene.environment.hemisphere_intensity = 1.6;
    let hemi_red_sky = render_frame(&mut viewport, &scene, &cam);
    let top_red = sample_avg_rgb(&hemi_red_sky, 16..28);
    let bot_green = sample_avg_rgb(&hemi_red_sky, 38..50);
    assert!(
        top_red[0] > top_red[1] + 20.0 && top_red[0] > top_red[2] + 20.0,
        "upward hemisphere must be red-dominant (got {top_red:?})"
    );
    assert!(
        bot_green[1] > bot_green[2] + 15.0,
        "downward hemisphere must pick up green ground bounce (got {bot_green:?})"
    );

    // Switching hemisphere sky to blue must invalidate frame cache & flip top dominance to blue.
    let renders_before = viewport.viewport_render_count();
    scene.environment.hemisphere_sky_color = [0.05, 0.05, 1.0];
    let hemi_blue_sky = render_frame(&mut viewport, &scene, &cam);
    assert!(
        viewport.viewport_render_count() > renders_before,
        "changing hemisphere_sky_color must invalidate ViewportFrameCacheKey"
    );
    let top_blue = sample_avg_rgb(&hemi_blue_sky, 16..28);
    assert!(
        top_blue[2] > top_blue[0] + 20.0,
        "switching hemisphere_sky_color to blue must flip top hemisphere to blue (got {top_blue:?})"
    );

    // 2. Sky/HDRI IBL on smooth metallic sphere (hemisphere_intensity = 0).
    tessel_core::Command::SetMeshMaterial {
        node_id: sphere_id,
        material: tessel_core::MeshMaterial {
            metallic: 1.0,
            roughness: 0.12,
            ..Default::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    scene.environment.hemisphere_intensity = 0.0;
    scene.environment.sky_horizon_color = [0.95, 0.55, 0.25];
    scene.environment.sky_zenith_color = [0.20, 0.55, 0.98];
    scene.environment.sky_sun_glow = 1.4;
    scene.environment.ibl_enabled = false;
    scene.environment.ibl_intensity = 1.6;
    scene.environment.ibl_rotation_deg = 0.0;
    let ibl_off = render_frame(&mut viewport, &scene, &cam);
    let avg_off = sample_avg_rgb(&ibl_off, 20..44);
    let luma_off = avg_off[0] + avg_off[1] + avg_off[2];
    assert!(
        luma_off < 15.0,
        "metallic sphere with key/fill/rim/hemi/IBL off should be dark (got {avg_off:?})"
    );

    scene.environment.ibl_enabled = true;
    let ibl_on_0 = render_frame(&mut viewport, &scene, &cam);
    let avg_on = sample_avg_rgb(&ibl_on_0, 20..44);
    let luma_on = avg_on[0] + avg_on[1] + avg_on[2];
    assert!(
        luma_on > luma_off + 120.0,
        "enabling Sky/HDRI IBL must illuminate metallic sphere reflections (off={avg_off:?}, on={avg_on:?})"
    );

    // Rotating IBL azimuth by 180 deg must invalidate cache and visibly shift reflection pixels.
    let renders_before_rot = viewport.viewport_render_count();
    scene.environment.ibl_rotation_deg = 180.0;
    let ibl_on_180 = render_frame(&mut viewport, &scene, &cam);
    assert!(
        viewport.viewport_render_count() > renders_before_rot,
        "changing ibl_rotation_deg must invalidate ViewportFrameCacheKey"
    );
    assert_ne!(
        ibl_on_0, ibl_on_180,
        "rotating IBL azimuth by 180 degrees must visibly change metallic reflections"
    );

    // 3. F-02 regression: refractive glass (`glass_3d.wgsl`) reflects IBL scaled by `amb_scale`
    //    independent of `key_light_color`, and turns off sky reflection when `ibl_enabled = false`.
    tessel_core::Command::SetMeshMaterial {
        node_id: sphere_id,
        material: tessel_core::MeshMaterial {
            metallic: 0.0,
            roughness: 0.08,
            transmission: 0.9,
            ior: 1.5,
            ..Default::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    scene.lighting.key_light_color = [0.0, 0.0, 0.0];
    scene.lighting.ambient_intensity = 1.0;
    scene.environment.ibl_enabled = false;
    let glass_ibl_off = render_frame(&mut viewport, &scene, &cam);
    scene.environment.ibl_enabled = true;
    let glass_ibl_on = render_frame(&mut viewport, &scene, &cam);
    let glass_off_avg = sample_avg_rgb(&glass_ibl_off, 20..44);
    let glass_on_avg = sample_avg_rgb(&glass_ibl_on, 20..44);
    assert!(
        (glass_on_avg[0] + glass_on_avg[1] + glass_on_avg[2])
            > (glass_off_avg[0] + glass_off_avg[1] + glass_off_avg[2]) + 15.0,
        "glass IBL reflection must remain active even with dark key_light_color (off={glass_off_avg:?}, on={glass_on_avg:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C1a IBL/Hemisphere smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c1b_multi_light_point_spot_rim_3d() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.0, 0.0, 0.0];
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.ibl_enabled = false;
    scene.environment.hemisphere_intensity = 0.0;
    scene.lighting.key_intensity = 0.0;
    scene.lighting.fill_intensity = 0.0;
    scene.lighting.rim_intensity = 0.0;
    scene.lighting.ambient_intensity = 0.0;
    scene.post_process.aces_enabled = false;
    scene.post_process.exposure = 1.0;

    let white_idx = PaletteIndex::new(1).unwrap();
    scene.palette.set(
        white_idx,
        tessel_core::PaletteEntry {
            name: "White".into(),
            color: tessel_core::Rgba8::rgba(240, 240, 240, 255),
            roughness: 0.75,
            metallic: 0.0,
            emissive: 0.0,
            transmission: 0.0,
            ior: 1.5,
            ..tessel_core::PaletteEntry::matte("White", tessel_core::Rgba8::rgb(255, 255, 255))
        },
    );
    tessel_core::Command::CreatePrimitiveMesh {
        name: "MultiLightSphere".into(),
        kind: tessel_core::PrimitiveKind::Sphere,
        size: 1.8,
        material: white_idx,
    }
    .apply(&mut scene)
    .unwrap();
    let sphere_id = scene.selected_node.unwrap();
    tessel_core::Command::SetMeshSmoothShading {
        node_id: sphere_id,
        smooth: true,
        auto_smooth_angle_deg: None,
    }
    .apply(&mut scene)
    .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = glam::Vec3::new(0.0, 0.9, 0.0);
    cam.distance = 2.6;
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    let cam_2d = PixelCamera2D::new();

    let render_frame = |vp: &mut ViewportRenderer, sc: &SceneState, c: &OrbitCamera| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c1b"),
        });
        vp.render(&queue, &mut enc, sc, c, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        let (_, _, rgba) = vp
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C1b readback must succeed");
        rgba
    };

    let sample_avg_rgb = |rgba: &[u8],
                          x_range: std::ops::Range<usize>,
                          y_range: std::ops::Range<usize>|
     -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in y_range {
            for x in x_range.clone() {
                let off = (y * 64 + x) * 4;
                sum[0] += f32::from(rgba[off]);
                sum[1] += f32::from(rgba[off + 1]);
                sum[2] += f32::from(rgba[off + 2]);
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };

    // 0. Baseline with zero lights must be dark.
    let dark_rgba = render_frame(&mut viewport, &scene, &cam);
    let dark_avg = sample_avg_rgb(&dark_rgba, 22..42, 22..42);
    assert!(
        dark_avg[0] + dark_avg[1] + dark_avg[2] < 5.0,
        "dark baseline should be black (got {dark_avg:?})"
    );

    // 1. Red Point light in front of sphere illuminates it red; moving beyond range drops back to dark.
    tessel_core::Command::AddLightNode {
        name: "RedPoint".into(),
        light: tessel_core::SceneLight {
            kind: tessel_core::SceneLightKind::Point,
            color: [1.0, 0.1, 0.1],
            intensity: 6.0,
            range: 5.0,
            ..tessel_core::SceneLight::default()
        },
        transform: tessel_core::Transform {
            translation: glam::Vec3::new(0.0, 0.9, 2.2),
            ..tessel_core::Transform::default()
        },
        parent: None,
    }
    .apply(&mut scene)
    .unwrap();
    let light_id = scene.selected_node.unwrap();
    let point_near = render_frame(&mut viewport, &scene, &cam);
    let point_near_avg = sample_avg_rgb(&point_near, 22..42, 22..42);
    assert!(
        point_near_avg[0] > 90.0 && point_near_avg[0] > point_near_avg[1] + 50.0,
        "red point light must brightly illuminate sphere in red (got {point_near_avg:?})"
    );

    let renders_before_move = viewport.viewport_render_count();
    scene.preview_node_transform(
        light_id,
        tessel_core::Transform {
            translation: glam::Vec3::new(0.0, 0.9, 12.0),
            ..tessel_core::Transform::default()
        },
    );
    let point_far = render_frame(&mut viewport, &scene, &cam);
    assert!(
        viewport.viewport_render_count() > renders_before_move,
        "ephemeral light transform preview must invalidate ViewportFrameCacheKey"
    );
    let point_far_avg = sample_avg_rgb(&point_far, 22..42, 22..42);
    assert!(
        point_far_avg[0] < 5.0,
        "point light beyond range must attenuate to zero (got {point_far_avg:?})"
    );

    // 2. Green Spot light aimed at sphere lights it strongly; aimed away drops back to dark.
    let aim_at_sphere = tessel_core::quat_from_light_direction(glam::Vec3::NEG_Z).unwrap();
    tessel_core::Command::SetNodeTransform {
        node_id: light_id,
        transform: tessel_core::Transform {
            translation: glam::Vec3::new(0.0, 0.9, 2.5),
            rotation: aim_at_sphere,
            scale: glam::Vec3::ONE,
        },
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::UpdateLightNode {
        node_id: light_id,
        light: tessel_core::SceneLight {
            kind: tessel_core::SceneLightKind::Spot,
            color: [0.1, 1.0, 0.1],
            intensity: 8.0,
            range: 8.0,
            inner_cone_deg: 15.0,
            outer_cone_deg: 30.0,
            enabled: true,
        },
    }
    .apply(&mut scene)
    .unwrap();
    let spot_aimed = render_frame(&mut viewport, &scene, &cam);
    let spot_aimed_avg = sample_avg_rgb(&spot_aimed, 22..42, 22..42);
    assert!(
        spot_aimed_avg[1] > 90.0 && spot_aimed_avg[1] > spot_aimed_avg[0] + 50.0,
        "green spot light aimed at sphere must illuminate it in green (got {spot_aimed_avg:?})"
    );

    let aim_away = tessel_core::quat_from_light_direction(glam::Vec3::Z).unwrap();
    tessel_core::Command::SetNodeTransform {
        node_id: light_id,
        transform: tessel_core::Transform {
            translation: glam::Vec3::new(0.0, 0.9, 2.5),
            rotation: aim_away,
            scale: glam::Vec3::ONE,
        },
    }
    .apply(&mut scene)
    .unwrap();
    let spot_away = render_frame(&mut viewport, &scene, &cam);
    let spot_away_avg = sample_avg_rgb(&spot_away, 22..42, 22..42);
    assert!(
        spot_away_avg[1] < 5.0,
        "spot light aimed away must drop to zero outside cone (got {spot_away_avg:?})"
    );

    // 3. Blue Rim light illuminates grazing silhouette edges stronger than the front center.
    let rim_rot = tessel_core::quat_from_light_direction(glam::Vec3::new(-1.0, 0.0, 0.0)).unwrap();
    tessel_core::Command::SetNodeTransform {
        node_id: light_id,
        transform: tessel_core::Transform {
            translation: glam::Vec3::new(3.0, 0.9, 0.0),
            rotation: rim_rot,
            scale: glam::Vec3::ONE,
        },
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::UpdateLightNode {
        node_id: light_id,
        light: tessel_core::SceneLight {
            kind: tessel_core::SceneLightKind::Rim,
            color: [0.1, 0.35, 1.0],
            intensity: 4.0,
            enabled: true,
            ..tessel_core::SceneLight::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    let rim_on = render_frame(&mut viewport, &scene, &cam);
    let center_blue = sample_avg_rgb(&rim_on, 28..36, 28..36)[2];
    let right_edge_blue = sample_avg_rgb(&rim_on, 46..52, 26..38)[2];
    assert!(
        right_edge_blue > center_blue + 25.0,
        "rim light from +X must highlight right grazing edge brighter than center (edge={right_edge_blue:.1}, center={center_blue:.1})"
    );

    // 4. Glass material (`glass_3d.wgsl`) with Point light renders cleanly and reflects local light.
    tessel_core::Command::SetMeshMaterial {
        node_id: sphere_id,
        material: tessel_core::MeshMaterial {
            metallic: 0.0,
            roughness: 0.12,
            transmission: 0.85,
            ior: 1.5,
            ..Default::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::SetNodeTransform {
        node_id: light_id,
        transform: tessel_core::Transform {
            translation: glam::Vec3::new(0.0, 0.9, 2.2),
            ..tessel_core::Transform::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::UpdateLightNode {
        node_id: light_id,
        light: tessel_core::SceneLight {
            kind: tessel_core::SceneLightKind::Point,
            color: [1.0, 0.85, 0.4],
            intensity: 8.0,
            range: 6.0,
            enabled: true,
            ..tessel_core::SceneLight::default()
        },
    }
    .apply(&mut scene)
    .unwrap();
    let glass_lit = render_frame(&mut viewport, &scene, &cam);
    let glass_avg = sample_avg_rgb(&glass_lit, 24..40, 24..40);
    assert!(
        glass_avg[0] > 20.0,
        "glass sphere must catch local point light highlight (got {glass_avg:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C1b multi-light smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_mf4b_structural_clay_bypasses_textures_shadow_glass_bloom() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    // 1. Bright-red textured low-poly cube centered in front of the camera.
    let c1 = PaletteIndex::new(2).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "RedTexturedCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.6,
                material: c1,
            },
        )
        .unwrap();
    let red_cube = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::FillMeshTexture {
                node_id: red_cube,
                color: tessel_core::Rgba8::rgb(255, 16, 16),
            },
        )
        .unwrap();

    // 2. Refractive glass cube beside it + Bloom enabled to prove clay mode bypasses both.
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "GlassCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: c1,
            },
        )
        .unwrap();
    let glass_cube = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: glass_cube,
                transform: Transform {
                    translation: Vec3::new(1.5, 0.0, 0.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: glass_cube,
                material: tessel_core::MeshMaterial {
                    roughness: 0.08,
                    transmission: 0.9,
                    ior: 1.5,
                    ..Default::default()
                },
            },
        )
        .unwrap();

    // 3. Voxel volume in same scene so clay mode renders both Poly and Voxel via 24B StructuralVertex.
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateVoxelVolume {
                name: "ClayVoxel".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_id,
                edits: vec![tessel_core::VoxelEdit {
                    coord: VoxelCoord::new(-8, 1, 0),
                    color: Some(c1),
                }],
            },
        )
        .unwrap();

    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                bloom_enabled: true,
                bloom_intensity: 2.0,
                aces_enabled: false,
                ..tessel_core::PostProcessSettings::default()
            }),
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetStudioRenderConfig(
                tessel_core::StudioRenderConfig::studio_default(),
            ),
        )
        .unwrap();
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.02, 0.02, 0.02];
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.8, 0.0);
    cam.distance = 3.2;
    cam.yaw = 0.0;
    cam.pitch = 0.15;
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-mf4b-clay"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("MF4b clay readback must succeed")
            .2
    };

    // Structural Clay Mode ON: draws through `structural_clay.wgsl`, bypasses shadow map & bright-red texture.
    let clay_rgba = render_capture(&mut viewport, &scene);
    assert!(
        viewport.structural_clay_draw_count() >= 3,
        "structural clay pass must draw voxel, textured poly, and glass divider structurally (got {})",
        viewport.structural_clay_draw_count()
    );
    assert_eq!(
        viewport.shadow_map_render_count(),
        0,
        "structural clay mode must bypass the 2048x2048 directional shadow depth pass"
    );
    let center_off = (32 * 64 + 32) * 4;
    let clay_center = [
        clay_rgba[center_off],
        clay_rgba[center_off + 1],
        clay_rgba[center_off + 2],
    ];
    assert!(
        clay_center[0] > 20 && clay_center[1] > 20 && clay_center[2] > 20,
        "structural clay center pixel must be lit neutral clay, not dark (got {clay_center:?})"
    );
    assert!(
        clay_center[0].abs_diff(clay_center[2]) < 45,
        "structural clay mode must bypass the saturated bright-red texture (got {clay_center:?})"
    );

    // Issue #15: Enabling View Renderer while structural_clay_only=true must automatically render
    // full PBR/Voxel materials (not stay locked in white clay).
    let renders_before_vr = viewport.viewport_render_count();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetViewRenderer {
                active: true,
                helper: None,
            },
        )
        .unwrap();
    let vr_rgba = render_capture(&mut viewport, &scene);
    assert!(
        viewport.viewport_render_count() > renders_before_vr,
        "entering View Renderer while structural_clay_only=true must invalidate ViewportFrameCacheKey"
    );
    let vr_center = [
        vr_rgba[center_off],
        vr_rgba[center_off + 1],
        vr_rgba[center_off + 2],
    ];
    assert!(
        vr_center[0] > vr_center[1].saturating_add(60)
            && vr_center[0] > vr_center[2].saturating_add(60),
        "View Renderer must restore full PBR red albedo even when studio_render_config.structural_clay_only=true (got {vr_center:?})"
    );
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetViewRenderer {
                active: false,
                helper: None,
            },
        )
        .unwrap();
    let _ = render_capture(&mut viewport, &scene);

    // Toggle Structural Clay Mode OFF via Command Bus -> PBR texture, glass refraction, shadow map active.
    let renders_before = viewport.viewport_render_count();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetStudioRenderConfig(tessel_core::StudioRenderConfig::default()),
        )
        .unwrap();
    let pbr_rgba = render_capture(&mut viewport, &scene);
    assert!(
        viewport.viewport_render_count() > renders_before,
        "toggling structural_clay_only must invalidate ViewportFrameCacheKey"
    );
    assert_eq!(
        viewport.shadow_map_render_count(),
        1,
        "exiting structural clay mode must restore directional shadow map rendering"
    );
    let pbr_center = [
        pbr_rgba[center_off],
        pbr_rgba[center_off + 1],
        pbr_rgba[center_off + 2],
    ];
    assert!(
        pbr_center[0] > pbr_center[1].saturating_add(60)
            && pbr_center[0] > pbr_center[2].saturating_add(60),
        "PBR mode must restore the bright-red albedo texture (got {pbr_center:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on MF4b structural clay smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_mf4b_per_group_arena_and_gpu_model_matrix_zero_reupload_on_transform() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    // Register two distinct modular groups in `scene.render_refs` (`O1`).
    let gp_a = tessel_core::GroupPath::studio_group("zone_a").unwrap();
    let gp_b = tessel_core::GroupPath::studio_group("zone_b").unwrap();

    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateVoxelVolume {
                name: "VoxA".into(),
            },
        )
        .unwrap();
    let vox_a = scene.selected_node.unwrap();
    let c1 = PaletteIndex::new(3).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_a,
                edits: vec![tessel_core::VoxelEdit {
                    coord: VoxelCoord::new(0, 0, 0),
                    color: Some(c1),
                }],
            },
        )
        .unwrap();

    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "TexturedA".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: c1,
            },
        )
        .unwrap();
    let textured_a = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::FillMeshTexture {
                node_id: textured_a,
                color: tessel_core::Rgba8::rgb(80, 210, 120),
            },
        )
        .unwrap();

    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "PaletteB".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: c1,
            },
        )
        .unwrap();
    let palette_b = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: palette_b,
                transform: Transform {
                    translation: Vec3::new(3.0, 0.0, 0.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();

    let mut ref_a =
        tessel_core::RenderRefEntry::new(gp_a.clone(), tessel_core::GroupTypeFile::Voxel);
    ref_a.member_node_ids.insert(vox_a);
    ref_a.member_node_ids.insert(textured_a);
    let mut ref_b =
        tessel_core::RenderRefEntry::new(gp_b.clone(), tessel_core::GroupTypeFile::LowPoly);
    ref_b.member_node_ids.insert(palette_b);
    scene.render_refs.insert(gp_a, ref_a);
    scene.render_refs.insert(gp_b, ref_b);
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.mark_modified();

    // 1. Initial sync creates 2 isolated per-group arenas (`zone_a` & `zone_b`) + 1 custom mesh.
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(viewport.arena_count(), 2);
    assert_eq!(viewport.arena_upload_count(), 2);
    assert_eq!(viewport.custom_mesh_upload_count(), 1);
    assert_eq!(viewport.transform_upload_count(), 1);
    let vox_rebuilds_0 = viewport.voxel_chunk_rebuild_count();
    let lp_rebuilds_0 = viewport.lowpoly_node_rebuild_count();

    // 2. O1: Edit 1 voxel in `zone_a` ONLY -> must upload ONLY 1 arena (`zone_a`), NOT `zone_b`!
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_a,
                edits: vec![tessel_core::VoxelEdit {
                    coord: VoxelCoord::new(1, 0, 0),
                    color: Some(c1),
                }],
            },
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.arena_upload_count(),
        3,
        "editing zone_a geometry must re-upload only zone_a's arena (+1), leaving zone_b untouched"
    );
    assert_eq!(viewport.voxel_chunk_rebuild_count(), vox_rebuilds_0 + 1);
    assert_eq!(viewport.lowpoly_node_rebuild_count(), lp_rebuilds_0);
    assert_eq!(viewport.custom_mesh_upload_count(), 1);

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.5, 0.0);
    cam.distance = 4.5;
    let cam_2d = PixelCamera2D::new();
    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-mf4b-o1-o2"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("MF4b O1/O2 readback must succeed")
            .2
    };
    let before_move = render_capture(&mut viewport, &scene);
    let shadows_before_move = viewport.shadow_map_render_count();

    // 3. O2: Translate & rotate voxel, palette mesh, AND textured mesh ->
    //    ZERO chunk rebuilds, ZERO low-poly rebuilds, ZERO arena uploads, ZERO custom uploads!
    let vox_before = viewport.voxel_chunk_rebuild_count();
    let lp_before = viewport.lowpoly_node_rebuild_count();
    let arenas_before = viewport.arena_upload_count();
    let custom_before = viewport.custom_mesh_upload_count();
    let transforms_before = viewport.transform_upload_count();

    for (nid, pos, rot_y) in [
        (vox_a, Vec3::new(-1.2, 0.4, 0.0), 0.5_f32),
        (textured_a, Vec3::new(1.4, 0.3, -0.5), 0.7_f32),
        (palette_b, Vec3::new(0.2, 0.0, 1.0), -0.4_f32),
    ] {
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetNodeTransform {
                    node_id: nid,
                    transform: Transform {
                        translation: pos,
                        rotation: glam::Quat::from_rotation_y(rot_y),
                        scale: Vec3::ONE,
                    },
                },
            )
            .unwrap();
    }
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.voxel_chunk_rebuild_count(),
        vox_before,
        "O2 transform must trigger 0 voxel chunk rebuilds"
    );
    assert_eq!(
        viewport.lowpoly_node_rebuild_count(),
        lp_before,
        "O2 transform must trigger 0 low-poly triangulations"
    );
    assert_eq!(
        viewport.arena_upload_count(),
        arenas_before,
        "O2 transform must trigger 0 per-group arena vertex/index uploads"
    );
    assert_eq!(
        viewport.custom_mesh_upload_count(),
        custom_before,
        "O2 transform must trigger 0 custom mesh texture/buffer re-uploads"
    );
    assert_eq!(
        viewport.transform_upload_count(),
        transforms_before + 1,
        "O2 transform must upload only the compact GPU ModelMatrix/Instance buffer"
    );

    let after_move = render_capture(&mut viewport, &scene);
    assert_ne!(
        before_move, after_move,
        "GPU ModelMatrix transform must visibly move rendered meshes on screen"
    );
    assert!(
        viewport.shadow_map_render_count() > shadows_before_move,
        "moving shadow-casting nodes via GPU ModelMatrix must invalidate and refresh shadow map"
    );

    // 4. Negative scale (mirrored reflection) must render cleanly without backface culling out or validation error.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: palette_b,
                transform: Transform {
                    translation: Vec3::new(0.0, 0.0, 0.0),
                    rotation: glam::Quat::IDENTITY,
                    scale: Vec3::new(-1.2, 1.0, 1.0),
                },
            },
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let _mirrored = render_capture(&mut viewport, &scene);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on MF4b O1/O2 arena+ModelMatrix smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_mf4b_hardware_gpu_instancing_mesh_instances_and_shared_arc() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.0, 0.0, 0.0];

    let c1 = PaletteIndex::new(4).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "InstancedPillar".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 0.6,
                material: c1,
            },
        )
        .unwrap();
    let pillar_id = scene.selected_node.unwrap();

    // Part A: 1 base node + 63 `mesh_instances` = 64 total instances in 1 single GPU draw call!
    let mut transforms = Vec::with_capacity(63);
    for i in 1..64usize {
        let col = (i % 8) as f32;
        let row = (i / 8) as f32;
        transforms.push(Transform {
            translation: Vec3::new(col * 1.2, 0.0, row * 1.2),
            ..Transform::default()
        });
    }
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshInstances {
                node_id: pillar_id,
                transforms,
            },
        )
        .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(2.0, 0.3, 1.0);
    cam.distance = 8.0;
    cam.yaw = 0.3;
    cam.pitch = 0.45;
    let cam_2d = PixelCamera2D::new();

    viewport.sync_scene(&device, &queue, &scene, None, None);
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-mf4b-instancing-a"),
    });
    viewport.render(&queue, &mut enc, &scene, &cam, &cam_2d, 1.0, true);
    queue.submit(Some(enc.finish()));
    let (_, _, rgba_a) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("MF4b instancing readback must succeed");
    assert!(rgba_a.iter().any(|&b| b != 0));
    assert_eq!(
        viewport.last_draw_call_count(),
        1,
        "64 instances via SetMeshInstances must collapse into 1 single hardware draw_indexed call"
    );
    assert_eq!(viewport.last_instanced_count(), 64);

    // Part B: 10 distinct SceneNodes sharing the exact same `Arc<PolyMesh>` also coalesce
    // into 1 single hardware instanced draw call and triangulate the shared mesh only once!
    let mut shared_scene = SceneState::new();
    shared_scene.active_mode = AppMode::Poly;
    shared_scene.environment.show_grid = false;
    shared_scene.environment.show_ground_shadow = false;
    shared_scene.studio_render_config = tessel_core::StudioRenderConfig::studio_default();

    tessel_core::Command::CreatePrimitiveMesh {
        name: "SharedPillar_0".into(),
        kind: tessel_core::PrimitiveKind::Cube,
        size: 0.5,
        material: c1,
    }
    .apply(&mut shared_scene)
    .unwrap();
    let base_shared_id = shared_scene.selected_node.unwrap();
    let shared_mesh = std::sync::Arc::clone(&shared_scene.lowpoly_meshes[&base_shared_id]);
    for i in 1..10usize {
        let nid = shared_scene.allocate_node_id();
        shared_scene.nodes.insert(
            nid,
            SceneNode {
                id: nid,
                name: format!("SharedPillar_{i}"),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: Transform {
                    translation: Vec3::new((i as f32) * 1.1, 0.0, 0.0),
                    ..Transform::default()
                },
            },
        );
        shared_scene
            .lowpoly_meshes
            .insert(nid, std::sync::Arc::clone(&shared_mesh));
    }
    shared_scene.mark_modified();

    let rebuilds_before = viewport.lowpoly_node_rebuild_count();
    viewport.sync_scene(&device, &queue, &shared_scene, None, None);
    assert_eq!(
        viewport.lowpoly_node_rebuild_count(),
        rebuilds_before + 1,
        "10 nodes sharing Arc<LowPolyMesh> must triangulate the shared mesh exactly once"
    );
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-mf4b-instancing-b"),
    });
    viewport.render(&queue, &mut enc2, &shared_scene, &cam, &cam_2d, 1.0, true);
    queue.submit(Some(enc2.finish()));
    let (_, _, rgba_b) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("MF4b shared-Arc instancing clay readback must succeed");
    assert!(rgba_b.iter().any(|&b| b != 0));
    assert_eq!(
        viewport.last_draw_call_count(),
        1,
        "10 nodes sharing Arc<LowPolyMesh> in Structural Clay mode must render in 1 single draw call"
    );
    assert_eq!(viewport.last_instanced_count(), 10);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on MF4b hardware instancing smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_mf4c_unified_culling_zone_portal_view_range_and_wall_occluder_vs_transparent_divider() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.02, 0.02, 0.02];

    let c_wall = PaletteIndex::new(2).unwrap();
    let c_prop = PaletteIndex::new(4).unwrap();

    let main_gp = tessel_core::GroupPath::studio_group("level_block").unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateStudioGroup {
                group_path: main_gp.clone(),
                name: "level_block".into(),
                type_file: tessel_core::GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();

    let add_box_group = |sc: &mut SceneState,
                         hist: &mut tessel_core::HistoryStack,
                         name: &str,
                         pos: Vec3,
                         scale: Vec3,
                         color: PaletteIndex,
                         role: tessel_core::OccluderRole,
                         zone: &str,
                         macro_landmark: bool|
     -> tessel_core::GroupPath {
        let gp = main_gp.join(name).unwrap();
        hist.execute(
            sc,
            tessel_core::Command::CreateStudioGroup {
                group_path: gp.clone(),
                name: name.into(),
                type_file: tessel_core::GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
        hist.execute(
            sc,
            tessel_core::Command::CreateInStudioChildGroup {
                child_group_path: gp.clone(),
                parent_node: None,
                command: Box::new(tessel_core::Command::CreatePrimitiveMesh {
                    name: name.into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: color,
                }),
            },
        )
        .unwrap();
        let nid = sc.selected_node.unwrap();
        hist.execute(
            sc,
            tessel_core::Command::SetNodeTransform {
                node_id: nid,
                transform: Transform {
                    translation: pos,
                    rotation: glam::Quat::IDENTITY,
                    scale,
                },
            },
        )
        .unwrap();
        let mut entry = sc.render_refs[&gp].clone();
        entry.occluder_role = role;
        entry.zone_id = zone.to_string();
        entry.macro_landmark = macro_landmark;
        hist.execute(sc, tessel_core::Command::UpsertRenderRef(entry))
            .unwrap();
        gp
    };

    // 1. Room A shell enclosing camera at (0, 1.5, 4.0)
    let _gp_room_a = add_box_group(
        &mut scene,
        &mut history,
        "room_a_shell",
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::new(12.0, 6.0, 12.0),
        c_wall,
        tessel_core::OccluderRole::IgnoreOcclusion,
        "zone_a",
        false,
    );
    // 2. Solid Occluder wall at z = -4.0 directly in front of camera
    let gp_wall = add_box_group(
        &mut scene,
        &mut history,
        "divider_wall",
        Vec3::new(0.0, 0.0, -4.0),
        Vec3::new(8.0, 6.0, 0.6),
        c_wall,
        tessel_core::OccluderRole::Occluder,
        "zone_a",
        false,
    );
    // 3. Occludee prop directly behind the wall at z = -8.0 (in same zone_a)
    let _gp_hidden = add_box_group(
        &mut scene,
        &mut history,
        "hidden_prop",
        Vec3::new(0.0, 1.0, -8.0),
        Vec3::new(1.5, 1.5, 1.5),
        c_prop,
        tessel_core::OccluderRole::Occludee,
        "zone_a",
        false,
    );
    // 4. Isolated Room B prop at x = 8.0, z = -12.0 (in zone_b, no portal initially)
    let gp_zone_b = add_box_group(
        &mut scene,
        &mut history,
        "zone_b_prop",
        Vec3::new(8.0, 0.5, -12.0),
        Vec3::new(2.5, 2.5, 2.5),
        c_prop,
        tessel_core::OccluderRole::Occludee,
        "zone_b",
        false,
    );
    // 5. Distant non-landmark group beyond cull_beyond_m (100m) -> culled by view range
    let _gp_far_culled = add_box_group(
        &mut scene,
        &mut history,
        "far_wing_culled",
        Vec3::new(-12.0, 0.0, -140.0),
        Vec3::new(6.0, 6.0, 6.0),
        c_prop,
        tessel_core::OccluderRole::Occludee,
        "",
        false,
    );
    // 6. Distant macro_landmark beyond cull_beyond_m (100m) -> preserved visible!
    let _gp_landmark = add_box_group(
        &mut scene,
        &mut history,
        "distant_landmark",
        Vec3::new(14.0, 0.0, -145.0),
        Vec3::new(8.0, 20.0, 8.0),
        c_prop,
        tessel_core::OccluderRole::Occludee,
        "",
        true,
    );

    // Enable Structural Clay + V-Fog studio preset.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetStudioRenderConfig(
                tessel_core::StudioRenderConfig::studio_default(),
            ),
        )
        .unwrap();

    // Camera inside `zone_a` at (0, 1.5, 4.0) looking toward -Z.
    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 1.5, -10.0);
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    cam.distance = 14.0; // position = (0, 1.5, 4.0)
    let cam_2d = PixelCamera2D::new();

    let render_once = |vp: &mut ViewportRenderer, sc: &SceneState| {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-mf4c-culling"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
    };

    // Pass A: Closed portal + Solid Occluder wall
    render_once(&mut viewport, &scene);
    let stats_a = viewport.last_culling_stats();
    assert_eq!(stats_a.active_camera_zone.as_deref(), Some("zone_a"));
    assert_eq!(
        stats_a.culled_by_zone, 1,
        "zone_b must be culled with no open portal"
    );
    assert_eq!(
        stats_a.culled_by_view_range, 1,
        "far non-landmark > 100m must be view-range culled"
    );
    assert_eq!(
        stats_a.culled_by_occlusion, 1,
        "solid Occluder wall must cull hidden_prop behind it"
    );
    assert_eq!(
        stats_a.visible_groups, 4,
        "level_block anchor + room_a_shell + divider_wall + distant_landmark visible"
    );
    let draws_closed = viewport.last_draw_call_count();
    assert_eq!(draws_closed, 3);

    // Pass B: Switch wall to `TransparentDivider` AND open portal `zone_b <-> zone_a` ->
    // both `hidden_prop` and `zone_b_prop` become visible!
    let mut wall_entry = scene.render_refs[&gp_wall].clone();
    wall_entry.occluder_role = tessel_core::OccluderRole::TransparentDivider;
    history
        .execute(
            &mut scene,
            tessel_core::Command::UpsertRenderRef(wall_entry),
        )
        .unwrap();
    let mut zb_entry = scene.render_refs[&gp_zone_b].clone();
    zb_entry.connected_zones.insert("zone_a".into());
    history
        .execute(&mut scene, tessel_core::Command::UpsertRenderRef(zb_entry))
        .unwrap();

    render_once(&mut viewport, &scene);
    let stats_b = viewport.last_culling_stats();
    assert_eq!(stats_b.culled_by_zone, 0, "open portal must allow zone_b");
    assert_eq!(
        stats_b.culled_by_occlusion, 0,
        "TransparentDivider must NOT occlude hidden_prop behind it"
    );
    assert_eq!(
        stats_b.culled_by_view_range, 1,
        "far non-landmark still view-range culled"
    );
    assert_eq!(stats_b.visible_groups, 6);
    assert_eq!(viewport.last_draw_call_count(), 5);

    // Pass C: Switch to PBR mode (`structural_clay_only = false`, `fog_enabled = true`) to verify
    // synchronized V-Fog + culled PBR/shadow execution with zero wgpu validation errors.
    let mut pbr_studio = tessel_core::StudioRenderConfig::studio_default();
    pbr_studio.structural_clay_only = false;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetStudioRenderConfig(pbr_studio),
        )
        .unwrap();
    render_once(&mut viewport, &scene);
    let (_, _, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("MF4c PBR culling readback must succeed");
    assert!(rgba.iter().any(|&b| b != 0));

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on MF4c unified culling smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_mf4c_near_mid_shadow_frustum_32_ref_rebuild_budget_and_config_isolation() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    let c1 = PaletteIndex::new(3).unwrap();

    // Create 44 distinct modular low-poly ChildGroups spanning 220m (x = 0..215m) plus 4 multi-chunk
    // modular voxel ChildGroups under MainGroups (total = 48 distinct geometry refs > 32 ref/frame budget).
    let poly_main = tessel_core::GroupPath::studio_group("city_poly").unwrap();
    let vox_main = tessel_core::GroupPath::studio_group("city_vox").unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateStudioGroup {
                group_path: poly_main.clone(),
                name: "city_poly".into(),
                type_file: tessel_core::GroupTypeFile::LowPoly,
                transform: Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateStudioGroup {
                group_path: vox_main.clone(),
                name: "city_vox".into(),
                type_file: tessel_core::GroupTypeFile::Voxel,
                transform: Transform::default(),
            },
        )
        .unwrap();
    for i in 0..44usize {
        let name = format!("mod_poly_{i:02}");
        let gp = poly_main.join(&name).unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: name.clone(),
                    type_file: tessel_core::GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreateInStudioChildGroup {
                    child_group_path: gp,
                    parent_node: None,
                    command: Box::new(tessel_core::Command::CreatePrimitiveMesh {
                        name: name.clone(),
                        kind: tessel_core::PrimitiveKind::Cube,
                        size: 1.0,
                        material: c1,
                    }),
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetNodeTransform {
                    node_id: nid,
                    transform: Transform {
                        translation: Vec3::new((i as f32) * 5.0, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();
    }
    for i in 0..4usize {
        let name = format!("mod_vox_{i:02}");
        let gp = vox_main.join(&name).unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: name.clone(),
                    type_file: tessel_core::GroupTypeFile::Voxel,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreateInStudioChildGroup {
                    child_group_path: gp,
                    parent_node: None,
                    command: Box::new(tessel_core::Command::CreateVoxelVolume {
                        name: name.clone(),
                    }),
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetVoxels {
                    node_id: nid,
                    edits: vec![
                        tessel_core::VoxelEdit {
                            coord: VoxelCoord::new(0, 0, 0),
                            color: Some(c1),
                        },
                        tessel_core::VoxelEdit {
                            coord: VoxelCoord::new(20, 0, 0),
                            color: Some(c1),
                        },
                    ],
                },
            )
            .unwrap();
    }

    // Frame 1 sync with default 32 ref/frame budget (`O7`):
    // Parallel Rayon meshing builds all dirty meshes/chunks, while VRAM uploads cap at 32 refs!
    let rep1 = viewport.sync_scene_with_budget(
        &device,
        &queue,
        &scene,
        None,
        None,
        false,
        Some(tessel_core::MAX_GPU_REBUILD_REFS_PER_FRAME),
    );
    assert_eq!(
        rep1.uploaded_refs, 32,
        "Frame 1 must cap GPU uploads at <= 32 refs"
    );
    assert_eq!(
        rep1.pending_refs, 16,
        "16 remaining dirty refs must defer to Frame 2"
    );
    assert!(
        rep1.parallel_triangulated_meshes >= 44,
        "44 dirty low-poly meshes must triangulate in parallel via Rayon"
    );
    assert!(
        rep1.parallel_meshed_chunks >= 8,
        "8 dirty voxel chunks must mesh in parallel via Rayon"
    );
    assert!(viewport.has_pending_gpu_rebuilds());
    assert_eq!(viewport.arena_count(), 32);

    // Render Frame 1 mid-streaming while 16 refs are deferred -> must render with zero errors!
    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(5.0, 0.5, 0.0);
    cam.distance = 10.0;
    let cam_2d = PixelCamera2D::new();
    {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-mf4c-frame1"),
        });
        viewport.render(&queue, &mut enc, &scene, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
    }

    // Frame 2 sync drains the remaining 16 deferred refs with ZERO redundant CPU re-triangulation!
    let lp_before_f2 = viewport.lowpoly_node_rebuild_count();
    let vox_before_f2 = viewport.voxel_chunk_rebuild_count();
    let rep2 = viewport.sync_scene_with_budget(
        &device,
        &queue,
        &scene,
        None,
        None,
        false,
        Some(tessel_core::MAX_GPU_REBUILD_REFS_PER_FRAME),
    );
    assert_eq!(rep2.uploaded_refs, 16);
    assert_eq!(rep2.pending_refs, 0);
    assert!(!viewport.has_pending_gpu_rebuilds());
    assert_eq!(viewport.arena_count(), 48);
    assert_eq!(viewport.lowpoly_node_rebuild_count(), lp_before_f2);
    assert_eq!(viewport.voxel_chunk_rebuild_count(), vox_before_f2);

    // Render Frame 2 in full PBR mode -> verify O6 Near+Mid shadow frustum (`0..45m`) clamps the
    // 220m scene tightly around the camera instead of wrapping the entire 220m span!
    {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-mf4c-frame2"),
        });
        viewport.render(&queue, &mut enc, &scene, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
    }
    let shadow_r = viewport.last_shadow_frustum_radius_m();
    assert!(
        shadow_r > 1.0 && shadow_r <= 80.0,
        "O6 Near+Mid shadow frustum on 220m scene must clamp to 0–45m half-extent around camera (got radius={shadow_r})"
    );

    // §5.2 B.2 studio/config isolation: mutating V-Fog / view-range in `studio_render_config`
    // must trigger ZERO 3D geometry syncs and ZERO GPU arena uploads!
    let geo_syncs_before = viewport.geometry_sync_count();
    let arena_uploads_before = viewport.arena_upload_count();
    let mut cfg = scene.studio_render_config;
    cfg.fog_enabled = true;
    cfg.fog_start_m = 28.0;
    cfg.near_max_m = 12.0;
    history
        .execute(&mut scene, tessel_core::Command::SetStudioRenderConfig(cfg))
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.geometry_sync_count(),
        geo_syncs_before,
        "editing studio/config fog/view-range must bypass 3D geometry sync completely"
    );
    assert_eq!(
        viewport.arena_upload_count(),
        arena_uploads_before,
        "editing studio/config must trigger 0 GPU arena re-uploads"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on MF4c O6/O7 budget smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_mf5c_view_renderer_renders_poly_voxel_pixel_and_capsule_overlay() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    let c1 = PaletteIndex::new(2).unwrap();
    let c2 = PaletteIndex::new(4).unwrap();

    // Author all 3 modalities: Low-Poly + Voxel + Pixel Canvas.
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "FloorPoly".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.4,
                material: c1,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateVoxelVolume {
                name: "WallVox".into(),
            },
        )
        .unwrap();
    let vox_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_id,
                edits: vec![tessel_core::VoxelEdit {
                    coord: VoxelCoord::new(1, 0, 0),
                    color: Some(c2),
                }],
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePixelCanvas {
                name: "SignPixel".into(),
                width: 16,
                height: 16,
            },
        )
        .unwrap();
    let pix_id = scene.active_pixel_node().unwrap();
    let lid = scene.pixel_canvases[&pix_id].frames[0].layers[0].id;
    history
        .execute(
            &mut scene,
            tessel_core::Command::DrawPixels {
                node_id: pix_id,
                frame: tessel_core::FrameIndex(0),
                layer_id: lid,
                edits: vec![
                    tessel_core::PixelEdit {
                        coord: tessel_core::PixelCoord::new(4, 4),
                        color: Some(c1),
                    },
                    tessel_core::PixelEdit {
                        coord: tessel_core::PixelCoord::new(5, 5),
                        color: Some(c2),
                    },
                ],
            },
        )
        .unwrap();

    // Even when active_mode is Pixel, activating View Renderer switches into 3D unified view
    // rendering Poly + Voxel + Pixel together plus the Spawn Character Helper capsule overlay.
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Pixel))
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetViewRenderer {
                active: true,
                helper: Some(tessel_core::ViewRendererHelper::SpawnCharacterHelper),
            },
        )
        .unwrap();

    viewport.set_walkthrough_capsule(Some(tessel_render::WalkthroughCapsuleOverlay {
        feet_position: [0.0, 0.0, 1.5],
        height: 1.75,
        radius: 0.30,
        yaw: 0.4,
        grounded: true,
        blocked_by_wall: false,
        visual: tessel_render::WalkthroughHelperVisual::HumanClay,
        walk_phase: std::f32::consts::FRAC_PI_2,
        walk_blend: 1.0,
    }));

    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.6, 0.0);
    cam.distance = 4.5;
    let cam_2d = PixelCamera2D::new();

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-mf5c-view-renderer"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: false,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc.finish()));
    let (w, h, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("View Renderer unified 3D readback must succeed");
    assert_eq!((w, h), (128, 128));
    assert_eq!(rgba.len(), 128 * 128 * 4);
    // Ensure non-flat rendered image (Poly + Voxel + Pixel + capsule visible in 3D).
    let first_px = &rgba[0..4];
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .any(|px| px.as_slice() != first_px),
        "View Renderer unified 3D render must contain visible scene content"
    );
    assert!(
        viewport.structural_clay_draw_count() > 0,
        "HumanClay Spawn Character Helper must issue a structural_clay.wgsl draw in View Renderer"
    );

    // Also smoke-test WireframeCapsule debug toggle with wall-blocked status.
    viewport.set_walkthrough_capsule(Some(tessel_render::WalkthroughCapsuleOverlay {
        feet_position: [0.0, 0.0, 1.5],
        height: 1.75,
        radius: 0.30,
        yaw: 0.4,
        grounded: false,
        blocked_by_wall: true,
        visual: tessel_render::WalkthroughHelperVisual::WireframeCapsule,
        walk_phase: 0.0,
        walk_blend: 0.0,
    }));
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-hc4-wireframe-capsule"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc2,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: false,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc2.finish()));

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on MF5c View Renderer smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c1c_realtime_ssao_contact_shadows_draft_bypass_and_msaa_parity() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 96, 96);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    // Neutral light-gray matte material so contact darkening is unambiguous.
    let wall_idx = PaletteIndex::new(10).unwrap();
    scene.palette.set(
        wall_idx,
        tessel_core::PaletteEntry::matte("CornerStone", tessel_core::Rgba8::rgb(210, 210, 210)),
    );

    // Build a concave 3-way corner: floor + back wall + left wall meeting near origin.
    let add_slab = |sc: &mut SceneState,
                    hist: &mut tessel_core::HistoryStack,
                    name: &str,
                    pos: Vec3,
                    scale: Vec3| {
        hist.execute(
            sc,
            tessel_core::Command::CreatePrimitiveMesh {
                name: name.into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: wall_idx,
            },
        )
        .unwrap();
        let id = sc.selected_node.unwrap();
        hist.execute(
            sc,
            tessel_core::Command::SetNodeTransform {
                node_id: id,
                transform: tessel_core::Transform {
                    translation: pos,
                    rotation: glam::Quat::IDENTITY,
                    scale,
                },
            },
        )
        .unwrap();
    };
    add_slab(
        &mut scene,
        &mut history,
        "Floor",
        Vec3::new(0.0, -0.2, 0.0),
        Vec3::new(3.0, 0.2, 3.0),
    );
    add_slab(
        &mut scene,
        &mut history,
        "BackWall",
        Vec3::new(0.0, 0.0, -0.6),
        Vec3::new(3.0, 2.2, 0.2),
    );
    add_slab(
        &mut scene,
        &mut history,
        "SideWall",
        Vec3::new(-0.6, 0.0, 0.0),
        Vec3::new(0.2, 2.2, 3.0),
    );

    // Disable directional shadows and ground shadow so only SSAO can darken the concave corner.
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.15, 0.25, 0.4];
    scene.lighting.shadow_strength = 0.0;
    scene.lighting.ambient_intensity = 0.55;
    scene.lighting.key_intensity = 0.9;
    scene.light_azimuth = 0.65;
    scene.light_elevation = 0.75;
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(-0.35, 0.22, -0.35);
    cam.distance = 2.2;
    cam.yaw = 0.78;
    cam.pitch = 0.42;
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer,
                          sc: &SceneState,
                          cam_ref: &OrbitCamera,
                          draft_mode: bool|
     -> Vec<u8> {
        vp.sync_scene_with_draft(&device, &queue, sc, None, None, draft_mode);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c1c-ssao"),
        });
        vp.render_with_options(
            &queue,
            &mut enc,
            sc,
            cam_ref,
            &cam_2d,
            1.0,
            tessel_render::ViewportRenderOptions {
                render_preview: true,
                draft_mode,
            },
            sc.light_azimuth,
            sc.light_elevation,
        );
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C1c SSAO readback must succeed")
            .2
    };

    // 1. Baseline: SSAO OFF (default).
    let off_rgba = render_capture(&mut viewport, &scene, &cam, false);
    assert_eq!(
        viewport.ssao_render_count(),
        0,
        "SSAO pass must not execute when ssao_enabled is false"
    );

    // 2. Enable SSAO via Command Bus: concave corner must be measurably darker.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                ssao_enabled: true,
                ssao_radius: 0.9,
                ssao_intensity: 2.0,
                ssao_bias: 0.02,
                ..tessel_core::PostProcessSettings::default()
            }),
        )
        .unwrap();
    let on_rgba = render_capture(&mut viewport, &scene, &cam, false);
    assert_eq!(
        viewport.ssao_render_count(),
        1,
        "SSAO pass must execute once when ssao_enabled is true and draft_mode is false"
    );

    let mean_luma = |rgba: &[u8]| -> f64 {
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for y in 24..72 {
            for x in 24..72 {
                let off = (y * 96 + x) * 4;
                sum += 0.299 * f64::from(rgba[off])
                    + 0.587 * f64::from(rgba[off + 1])
                    + 0.114 * f64::from(rgba[off + 2]);
                count += 1;
            }
        }
        sum / (count as f64)
    };
    let luma_off = mean_luma(&off_rgba);
    let luma_on = mean_luma(&on_rgba);
    assert!(
        luma_on + 3.0 < luma_off,
        "SSAO must darken concave floor/wall contact region (off={luma_off:.2}, on={luma_on:.2})"
    );

    // 3. Draft mode bypass: even with ssao_enabled=true, SSAO must NOT run when draft_mode=true.
    let count_before_draft = viewport.ssao_render_count();
    let draft_rgba = render_capture(&mut viewport, &scene, &cam, true);
    assert_eq!(
        viewport.ssao_render_count(),
        count_before_draft,
        "draft_mode=true must bypass SSAO execution completely"
    );
    let luma_draft = mean_luma(&draft_rgba);
    assert!(
        (luma_draft - luma_off).abs() < 2.0,
        "draft_mode=true must match SSAO-off luminance (off={luma_off:.2}, draft={luma_draft:.2})"
    );

    // 4. Resize + 4x MSAA + Orthographic camera parity (zero validation errors).
    assert!(viewport.resize(&device, 128, 96));
    scene.npr_look.msaa_samples = 4;
    scene.mark_modified();
    let mut ortho_cam = cam;
    ortho_cam.orthographic = true;
    let ortho_rgba = render_capture(&mut viewport, &scene, &ortho_cam, false);
    assert_eq!(ortho_rgba.len(), 128 * 96 * 4);
    assert_eq!(
        viewport.ssao_render_count(),
        count_before_draft + 1,
        "SSAO must execute cleanly under 4x MSAA + resize + orthographic projection"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C1c SSAO smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c2b_wrap_sss_warm_shift_and_fresnel_noise_dissolve() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 96, 96);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    let orb_idx = PaletteIndex::new(12).unwrap();
    scene.palette.set(
        orb_idx,
        tessel_core::PaletteEntry::matte("NeutralOrb", tessel_core::Rgba8::rgb(210, 210, 210)),
    );
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "SssSphere".into(),
                kind: tessel_core::PrimitiveKind::Sphere,
                size: 1.8,
                material: orb_idx,
            },
        )
        .unwrap();
    let orb_id = scene.selected_node.unwrap();

    // Side/back-angled key light so the camera sees the terminator and back-scatter zone clearly.
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.05, 0.15, 0.65];
    scene.environment.ibl_enabled = false;
    scene.environment.hemisphere_intensity = 0.15;
    scene.lighting.shadow_strength = 0.0;
    scene.lighting.ambient_intensity = 0.2;
    scene.lighting.fill_intensity = 0.0;
    scene.lighting.rim_intensity = 0.0;
    scene.lighting.key_intensity = 1.4;
    scene.light_azimuth = std::f32::consts::PI * 0.72;
    scene.light_elevation = 0.25;
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.9, 0.0);
    cam.distance = 2.6;
    cam.yaw = 0.0;
    cam.pitch = 0.05;
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene_with_draft(&device, &queue, sc, None, None, false);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c2b"),
        });
        vp.render_with_options(
            &queue,
            &mut enc,
            sc,
            &cam,
            &cam_2d,
            1.0,
            tessel_render::ViewportRenderOptions {
                render_preview: true,
                draft_mode: false,
            },
            sc.light_azimuth,
            sc.light_elevation,
        );
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C2b readback must succeed")
            .2
    };

    let center_rgb = |rgba: &[u8]| -> [f64; 3] {
        let mut sum = [0.0; 3];
        let mut n = 0.0;
        for y in 36..60 {
            for x in 36..60 {
                let off = (y * 96 + x) * 4;
                sum[0] += f64::from(rgba[off]);
                sum[1] += f64::from(rgba[off + 1]);
                sum[2] += f64::from(rgba[off + 2]);
                n += 1.0;
            }
        }
        [sum[0] / n, sum[1] / n, sum[2] / n]
    };

    // 1. Baseline clay sphere (no wrap/SSS).
    let base_rgba = render_capture(&mut viewport, &scene);
    let base_c = center_rgb(&base_rgba);

    // 2. Enable warm Wrap/SSS via NodeMaterialOverride: red warmth (R - B) must rise cleanly.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeMaterialOverride {
                node_id: orb_id,
                override_data: Some(tessel_core::NodeMaterialOverride {
                    wrap_sss_strength: 0.9,
                    sss_tint: [1.0, 0.25, 0.08],
                    ..Default::default()
                }),
            },
        )
        .unwrap();
    let sss_rgba = render_capture(&mut viewport, &scene);
    let sss_c = center_rgb(&sss_rgba);
    let base_warmth = base_c[0] - base_c[2];
    let sss_warmth = sss_c[0] - sss_c[2];
    assert!(
        sss_warmth > base_warmth + 10.0,
        "Wrap/SSS must warm the terminator/back-lit zone (base={base_c:?}, sss={sss_c:?})"
    );

    // 3. Fresnel soft-edge fade: silhouette ring blends smoothly into the blue background while
    //    center stays brighter/warmer than the grazing rim.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeMaterialOverride {
                node_id: orb_id,
                override_data: Some(tessel_core::NodeMaterialOverride {
                    fresnel_fade_power: 3.5,
                    ..Default::default()
                }),
            },
        )
        .unwrap();
    let fresnel_rgba = render_capture(&mut viewport, &scene);
    // Compare rim pixel near sphere edge vs solid baseline at the same pixel.
    let rim_off = (48 * 96 + 24) * 4;
    let base_rim_blue_diff = f64::from(base_rgba[rim_off + 2]) - f64::from(base_rgba[rim_off]);
    let fresnel_rim_blue_diff =
        f64::from(fresnel_rgba[rim_off + 2]) - f64::from(fresnel_rgba[rim_off]);
    assert!(
        fresnel_rim_blue_diff > base_rim_blue_diff + 8.0,
        "Fresnel soft-edge fade must blend silhouette rim toward blue background (base_diff={base_rim_blue_diff:.2}, fresnel_diff={fresnel_rim_blue_diff:.2})"
    );

    // 4. Procedural 3D noise dissolve at threshold 0.55 clips part of the sphere to reveal background.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeMaterialOverride {
                node_id: orb_id,
                override_data: Some(tessel_core::NodeMaterialOverride {
                    dissolve_noise_scale: 8.0,
                    dissolve_threshold: 0.55,
                    ..Default::default()
                }),
            },
        )
        .unwrap();
    let dissolve_rgba = render_capture(&mut viewport, &scene);
    let bg_px = [base_rgba[0], base_rgba[1], base_rgba[2]];
    let mut dissolved_bg_hits = 0usize;
    let mut surviving_fg_hits = 0usize;
    for y in 28..68 {
        for x in 28..68 {
            let off = (y * 96 + x) * 4;
            let dist = dissolve_rgba[off].abs_diff(bg_px[0]) as u32
                + dissolve_rgba[off + 1].abs_diff(bg_px[1]) as u32
                + dissolve_rgba[off + 2].abs_diff(bg_px[2]) as u32;
            if dist <= 6 {
                dissolved_bg_hits += 1;
            } else {
                surviving_fg_hits += 1;
            }
        }
    }
    assert!(
        dissolved_bg_hits > 50 && surviving_fg_hits > 50,
        "Procedural noise dissolve at threshold 0.55 must discard holes while keeping islands (bg_hits={dissolved_bg_hits}, fg_hits={surviving_fg_hits})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C2b wrap/SSS & Fresnel dissolve smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c2c_color_grading_split_toning_vignette_and_dof() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 96, 96);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    // Vivid red foreground box at z = +2.5 (camera at z = +5.5 -> distance = 3.0m)
    let red_idx = PaletteIndex::new(3).unwrap();
    let mut red_entry =
        tessel_core::PaletteEntry::matte("VividRed", tessel_core::Rgba8::rgb(235, 45, 45));
    red_entry.roughness = 0.85;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPaletteEntry {
                index: red_idx,
                entry: red_entry,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "ForegroundCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: red_idx,
            },
        )
        .unwrap();
    let fg_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: fg_id,
                transform: Transform {
                    translation: Vec3::new(-0.9, 0.5, 2.5),
                    ..Transform::default()
                },
            },
        )
        .unwrap();

    // Distant high-contrast vertical striped wall at z = -6.0 (distance ~11.5m from camera)
    let wall_idx = PaletteIndex::new(4).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "BackgroundStripedWall".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: wall_idx,
            },
        )
        .unwrap();
    let wall_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: wall_id,
                transform: Transform {
                    translation: Vec3::new(0.0, -3.5, -6.0),
                    scale: Vec3::new(14.0, 10.0, 0.4),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::FillMeshTexture {
                node_id: wall_id,
                color: tessel_core::Rgba8::rgb(255, 255, 255),
            },
        )
        .unwrap();
    let mut stripe_rgba = vec![255u8; 256 * 256 * 4];
    for y in 0..256usize {
        for x in 0..256usize {
            let v = if (x / 3) % 2 == 0 { 245u8 } else { 56u8 };
            let off = (y * 256 + x) * 4;
            stripe_rgba[off..off + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    if let Some(m) = scene.lowpoly_meshes.get_mut(&wall_id) {
        let mesh = std::sync::Arc::make_mut(m);
        mesh.texture = Some(tessel_core::MeshTexture {
            width: 256,
            height: 256,
            rgba: stripe_rgba,
        });
        mesh.material.unlit = true;
    }
    scene.mark_modified();

    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.35, 0.35, 0.38];
    scene.lighting.key_intensity = 1.1;
    scene.lighting.ambient_intensity = 0.85;
    scene.post_process = tessel_core::PostProcessSettings {
        aces_enabled: true,
        exposure: 1.0,
        ..Default::default()
    };
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.8, 0.0);
    cam.distance = 5.5;
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState, draft: bool| -> Vec<u8> {
        vp.sync_scene_with_draft(&device, &queue, sc, None, None, draft);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c2c"),
        });
        vp.render_with_options(
            &queue,
            &mut enc,
            sc,
            &cam,
            &cam_2d,
            1.0,
            tessel_render::ViewportRenderOptions {
                render_preview: true,
                draft_mode: draft,
            },
            sc.light_azimuth,
            sc.light_elevation,
        );
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C2c GPU readback must succeed")
            .2
    };

    let region_avg =
        |rgba: &[u8], xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| -> [f64; 3] {
            let mut sum = [0.0f64; 3];
            let mut n = 0.0f64;
            for y in ys {
                for x in xs.clone() {
                    let off = (y * 96 + x) * 4;
                    sum[0] += f64::from(rgba[off]);
                    sum[1] += f64::from(rgba[off + 1]);
                    sum[2] += f64::from(rgba[off + 2]);
                    n += 1.0;
                }
            }
            [sum[0] / n, sum[1] / n, sum[2] / n]
        };

    let horiz_gradient_energy =
        |rgba: &[u8], xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| -> f64 {
            let mut sum = 0.0f64;
            let mut count = 0.0f64;
            for y in ys {
                for x in xs.start..xs.end.saturating_sub(1) {
                    let a = (y * 96 + x) * 4;
                    let b = (y * 96 + x + 1) * 4;
                    sum += (f64::from(rgba[a]) - f64::from(rgba[b])).abs();
                    count += 1.0;
                }
            }
            sum / count.max(1.0)
        };

    // 1. Neutral baseline
    let base_rgba = render_capture(&mut viewport, &scene, false);
    let base_fg = region_avg(&base_rgba, 16..34, 44..64);
    assert!(
        base_fg[0] > base_fg[2] + 35.0,
        "baseline foreground cube must be vividly red (got {base_fg:?})"
    );
    let base_wall_edge = horiz_gradient_energy(&base_rgba, 54..88, 22..72);
    assert!(
        base_wall_edge > 8.0,
        "baseline striped background wall must show crisp high-contrast stripes (energy={base_wall_edge:.2})"
    );

    // 2. Saturation = 0.0 desaturates red foreground to neutral grayscale
    let base_pp = scene.post_process;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                saturation: 0.0,
                ..base_pp
            }),
        )
        .unwrap();
    let desat_rgba = render_capture(&mut viewport, &scene, false);
    let desat_fg = region_avg(&desat_rgba, 16..34, 44..64);
    assert!(
        (desat_fg[0] - desat_fg[2]).abs() < 3.0 && (desat_fg[0] - desat_fg[1]).abs() < 3.0,
        "saturation=0.0 must collapse foreground chroma to grayscale (got {desat_fg:?})"
    );

    // 3. Contrast boost + Split-Toning (cool blue shadows, warm gold highlights) + Vignette
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                saturation: 1.0,
                contrast: 1.5,
                shadow_tint: [0.35, 0.65, 1.0],
                highlight_tint: [1.0, 0.85, 0.45],
                vignette_strength: 0.9,
                ..Default::default()
            }),
        )
        .unwrap();
    let graded_rgba = render_capture(&mut viewport, &scene, false);
    let base_corner = region_avg(&base_rgba, 1..6, 1..6);
    let graded_corner = region_avg(&graded_rgba, 1..6, 1..6);
    let base_corner_luma = base_corner[0] + base_corner[1] + base_corner[2];
    let graded_corner_luma = graded_corner[0] + graded_corner[1] + graded_corner[2];
    assert!(
        graded_corner_luma < base_corner_luma * 0.72,
        "vignette_strength=0.9 must visibly darken viewport corners (base={base_corner:?}, graded={graded_corner:?})"
    );
    // Verify split-toning independently on bright wall stripes (warm highlight_tint) and dark stripes (cool shadow_tint).
    let (mut hi_rb_sum, mut hi_n, mut lo_br_sum, mut lo_n) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for y in 24..72 {
        for x in 54..88 {
            let off = (y * 96 + x) * 4;
            let base_luma = (f64::from(base_rgba[off])
                + f64::from(base_rgba[off + 1])
                + f64::from(base_rgba[off + 2]))
                / 3.0;
            let gr = f64::from(graded_rgba[off]);
            let gb = f64::from(graded_rgba[off + 2]);
            if base_luma > 160.0 {
                hi_rb_sum += gr - gb;
                hi_n += 1.0;
            } else if base_luma < 70.0 {
                lo_br_sum += gb - gr;
                lo_n += 1.0;
            }
        }
    }
    assert!(
        hi_n > 20.0 && lo_n > 20.0,
        "expected both bright and dark stripes in sampled wall region (hi_n={hi_n}, lo_n={lo_n})"
    );
    let avg_hi_warmth = hi_rb_sum / hi_n;
    let avg_lo_coolness = lo_br_sum / lo_n;
    assert!(
        avg_hi_warmth > 20.0,
        "warm highlight_tint must warm bright stripes (R-B={avg_hi_warmth:.2})"
    );
    assert!(
        avg_lo_coolness > 5.0,
        "cool shadow_tint must cool dark stripes (B-R={avg_lo_coolness:.2})"
    );

    // 4. Depth of Field focused on foreground cube (~3.0m) blurs distant striped wall (~11.5m)
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                dof_enabled: true,
                dof_focus_distance: 3.0,
                dof_aperture: 0.95,
                ..Default::default()
            }),
        )
        .unwrap();
    let dof_rgba = render_capture(&mut viewport, &scene, false);
    let dof_wall_edge = horiz_gradient_energy(&dof_rgba, 54..88, 22..72);
    assert!(
        dof_wall_edge < base_wall_edge * 0.75,
        "DoF focused at 3m must visibly blur the distant striped wall (base_edge={base_wall_edge:.2}, dof_edge={dof_wall_edge:.2})"
    );

    // Draft Mode must bypass DoF and keep background stripes crisp.
    let draft_rgba = render_capture(&mut viewport, &scene, true);
    let draft_wall_edge = horiz_gradient_energy(&draft_rgba, 54..88, 22..72);
    assert!(
        draft_wall_edge > dof_wall_edge * 1.15,
        "Draft mode must bypass DoF blur (draft_edge={draft_wall_edge:.2}, dof_edge={dof_wall_edge:.2})"
    );

    // 4x MSAA parity with DoF active must render cleanly without validation errors.
    scene.npr_look.msaa_samples = 4;
    let _msaa_dof = render_capture(&mut viewport, &scene, false);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C2c color grading / vignette / DoF smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c2d_mipmaps_anisotropy_cubemap_and_planar_reflections() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 96, 96);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();

    // 1. Grazing-angle checkerboard floor verifying mipmapping + 16x anisotropic filtering.
    let floor_idx = PaletteIndex::new(2).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "AnisoRoadFloor".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: floor_idx,
            },
        )
        .unwrap();
    let floor_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: floor_id,
                transform: Transform {
                    translation: Vec3::new(0.0, -0.2, 0.0),
                    scale: Vec3::new(14.0, 0.2, 14.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::FillMeshTexture {
                node_id: floor_id,
                color: tessel_core::Rgba8::rgb(255, 255, 255),
            },
        )
        .unwrap();
    let mut checker = vec![255u8; 64 * 64 * 4];
    for y in 0..64usize {
        for x in 0..64usize {
            let v = if (x + y) % 2 == 0 { 250u8 } else { 10u8 };
            let off = (y * 64 + x) * 4;
            checker[off..off + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    if let Some(m) = scene.lowpoly_meshes.get_mut(&floor_id) {
        std::sync::Arc::make_mut(m).texture = Some(tessel_core::MeshTexture {
            width: 64,
            height: 64,
            rgba: checker,
        });
    }
    scene.mark_modified();

    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.02, 0.02, 0.03];
    scene.environment.sky_horizon_color = [0.9, 0.45, 0.2];
    scene.environment.sky_zenith_color = [0.15, 0.45, 0.95];
    scene.environment.ibl_enabled = true;
    scene.environment.ibl_intensity = 1.2;
    scene.environment.reflection_probe_enabled = true;
    scene.environment.reflection_probe_intensity = 1.2;
    scene.environment.planar_reflection_enabled = false;
    scene.post_process.aces_enabled = false;
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.1, -2.0);
    cam.distance = 6.5;
    cam.yaw = 0.0;
    cam.pitch = 0.18;
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState, c: &OrbitCamera| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c2d"),
        });
        vp.render(&queue, &mut enc, sc, c, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C2d GPU readback must succeed")
            .2
    };

    let aniso_rgba = render_capture(&mut viewport, &scene, &cam);
    // Distant grazing-angle checkerboard pixels should filter smoothly near mid-gray rather than binary 0/255 spikes.
    let mut mid_gray_hits = 0usize;
    for y in 52..68 {
        for x in 28..68 {
            let off = (y * 96 + x) * 4;
            let r = aniso_rgba[off];
            if (40..=225).contains(&r) {
                mid_gray_hits += 1;
            }
        }
    }
    assert!(
        mid_gray_hits > 300,
        "mipmapped anisotropic grazing-angle checkerboard must filter smoothly (mid_gray_hits={mid_gray_hits})"
    );
    assert_eq!(
        viewport.cubemap_bake_count(),
        1,
        "HDR reflection probe cubemap must bake once on initial frame"
    );

    // Re-rendering with unchanged sky/sun must reuse the cached cubemap (bake count stays 1).
    cam.yaw = 0.12;
    let _aniso_moved = render_capture(&mut viewport, &scene, &cam);
    assert_eq!(
        viewport.cubemap_bake_count(),
        1,
        "unchanged environment/sun must reuse cached cubemap probe without re-baking"
    );

    // 2. Real-time Planar Reflection: smooth dark canal water at y=0 reflecting a bright red tower above it.
    history
        .execute(&mut scene, tessel_core::Command::DeleteNode(floor_id))
        .unwrap();
    let dark_water_idx = PaletteIndex::new(5).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPaletteEntry {
                index: dark_water_idx,
                entry: tessel_core::PaletteEntry::matte(
                    "CanalWater",
                    tessel_core::Rgba8::rgb(12, 20, 32),
                ),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "CanalWaterPlane".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: dark_water_idx,
            },
        )
        .unwrap();
    let water_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: water_id,
                transform: Transform {
                    translation: Vec3::new(0.0, -0.2, 0.0),
                    scale: Vec3::new(14.0, 0.2, 14.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: water_id,
                material: tessel_core::MeshMaterial {
                    metallic: 0.0,
                    roughness: 0.06,
                    ..Default::default()
                },
            },
        )
        .unwrap();

    let tower_idx = PaletteIndex::new(6).unwrap();
    let mut tower_entry =
        tessel_core::PaletteEntry::matte("RedTower", tessel_core::Rgba8::rgb(255, 25, 25));
    tower_entry.emissive = 2.0;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPaletteEntry {
                index: tower_idx,
                entry: tower_entry,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "RedTower".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: tower_idx,
            },
        )
        .unwrap();
    let tower_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: tower_id,
                transform: Transform {
                    translation: Vec3::new(0.0, 0.0, -3.5),
                    scale: Vec3::new(3.2, 4.0, 1.0),
                    ..Transform::default()
                },
            },
        )
        .unwrap();

    // Darken sky slightly so the bright red tower reflection stands out unmistakably on the water.
    scene.environment.sky_horizon_color = [0.05, 0.08, 0.16];
    scene.environment.sky_zenith_color = [0.04, 0.08, 0.18];
    scene.environment.ibl_intensity = 0.35;
    scene.environment.planar_reflection_enabled = false;
    scene.environment.planar_reflection_height = 0.0;
    scene.environment.planar_reflection_intensity = 1.4;
    scene.environment.planar_reflection_roughness_cutoff = 0.45;
    scene.mark_modified();

    let mut water_cam = OrbitCamera::new();
    water_cam.target = Vec3::new(0.0, 0.6, -2.5);
    water_cam.distance = 6.0;
    water_cam.yaw = 0.0;
    water_cam.pitch = 0.24;

    let water_no_planar = render_capture(&mut viewport, &scene, &water_cam);
    assert_eq!(
        viewport.cubemap_bake_count(),
        2,
        "changing sky horizon/zenith colors must re-bake the cubemap reflection probe"
    );
    assert_eq!(
        viewport.planar_reflection_render_count(),
        0,
        "planar reflection pass must not run when planar_reflection_enabled is false"
    );

    scene.environment.planar_reflection_enabled = true;
    scene.mark_modified();
    let water_with_planar = render_capture(&mut viewport, &scene, &water_cam);
    assert_eq!(
        viewport.planar_reflection_render_count(),
        1,
        "enabling planar_reflection_enabled must execute the planar reflection pass"
    );

    // Sample the water plane region in the lower half of the viewport directly beneath the red tower.
    let mut red_off = 0.0f64;
    let mut red_on = 0.0f64;
    let mut blue_on = 0.0f64;
    let mut samples = 0.0f64;
    for y in 60..84 {
        for x in 32..64 {
            let off = (y * 96 + x) * 4;
            red_off += f64::from(water_no_planar[off]);
            red_on += f64::from(water_with_planar[off]);
            blue_on += f64::from(water_with_planar[off + 2]);
            samples += 1.0;
        }
    }
    red_off /= samples;
    red_on /= samples;
    blue_on /= samples;
    assert!(
        red_on > red_off + 20.0 && red_on > blue_on + 15.0,
        "planar reflection must reflect the bright red tower onto the dark water floor (red_off={red_off:.1}, red_on={red_on:.1}, blue_on={blue_on:.1})"
    );

    // 4x MSAA + Resize parity with cubemap & planar reflections active must stay validation-clean.
    scene.npr_look.msaa_samples = 4;
    viewport.resize(&device, 128, 96);
    let _msaa_resized = render_capture(&mut viewport, &scene, &water_cam);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C2d mipmap/anisotropy/cubemap/planar reflection smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c2e_projected_decals_crack_moss_stain_zero_zfighting_and_msaa_parity() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 96, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.05, 0.08, 0.14];

    // Bright pale stone wall centered at origin facing +Z so projected weathering is clearly measurable.
    let wall_mat = PaletteIndex::new(5).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPaletteEntry {
                index: wall_mat,
                entry: tessel_core::PaletteEntry::matte(
                    "PaleStone",
                    tessel_core::Rgba8::rgb(220, 216, 206),
                ),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "StoneWall".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: wall_mat,
            },
        )
        .unwrap();
    let wall_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: wall_id,
                transform: Transform {
                    translation: Vec3::new(0.0, 0.0, -0.5),
                    rotation: glam::Quat::IDENTITY,
                    scale: Vec3::new(6.0, 1.4, 1.0),
                },
            },
        )
        .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 1.1, 0.0);
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    cam.distance = 5.5;
    let cam_2d = PixelCamera2D::new();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c2e-decals"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C2e decal readback must succeed")
            .2
    };

    let base_rgba = render_capture(&mut viewport, &scene);
    assert_eq!(viewport.decal_render_count(), 0);
    assert_eq!(viewport.last_decal_count(), 0);

    // Place Crack (left), Moss (center), Stain/Multiply (right), Additive accent on the wall
    // (y = 0.0..1.4), plus a floating sky decal well above the wall (y = 2.35) to verify
    // screen-space depth clipping never draws decals in empty air.
    let face_z = tessel_core::quat_from_decal_normal(Vec3::Z).unwrap();
    for (name, pos, decal) in [
        (
            "WallCrack",
            Vec3::new(-1.8, 0.7, 0.0),
            tessel_core::DecalNode {
                box_extents: [0.85, 0.65, 0.35],
                preset: tessel_core::DecalPreset::Crack,
                color: [0.05, 0.04, 0.04],
                opacity: 1.0,
                blend_mode: tessel_core::DecalBlendMode::Alpha,
                seed: 11,
                ..tessel_core::DecalNode::default()
            },
        ),
        (
            "WallMoss",
            Vec3::new(0.0, 0.7, 0.0),
            tessel_core::DecalNode {
                box_extents: [0.9, 0.65, 0.35],
                preset: tessel_core::DecalPreset::Moss,
                color: [0.10, 0.55, 0.12],
                opacity: 1.0,
                blend_mode: tessel_core::DecalBlendMode::Alpha,
                seed: 22,
                ..tessel_core::DecalNode::default()
            },
        ),
        (
            "WallStain",
            Vec3::new(1.8, 0.7, 0.0),
            tessel_core::DecalNode {
                box_extents: [0.85, 0.65, 0.35],
                preset: tessel_core::DecalPreset::Stain,
                color: [0.22, 0.16, 0.12],
                opacity: 1.0,
                blend_mode: tessel_core::DecalBlendMode::Multiply,
                seed: 33,
                ..tessel_core::DecalNode::default()
            },
        ),
        (
            "WallRuneGlow",
            Vec3::new(0.0, 0.3, 0.0),
            tessel_core::DecalNode {
                box_extents: [0.4, 0.25, 0.3],
                preset: tessel_core::DecalPreset::Custom,
                color: [0.9, 0.4, 0.1],
                opacity: 0.6,
                blend_mode: tessel_core::DecalBlendMode::Additive,
                seed: 44,
                ..tessel_core::DecalNode::default()
            },
        ),
        (
            "FloatingAirDecal",
            Vec3::new(0.0, 2.35, 0.0),
            tessel_core::DecalNode {
                box_extents: [0.7, 0.35, 0.35],
                preset: tessel_core::DecalPreset::Custom,
                color: [1.0, 0.0, 1.0],
                opacity: 1.0,
                blend_mode: tessel_core::DecalBlendMode::Alpha,
                seed: 55,
                ..tessel_core::DecalNode::default()
            },
        ),
    ] {
        history
            .execute(
                &mut scene,
                tessel_core::Command::AddDecalNode {
                    name: name.into(),
                    decal,
                    transform: Transform {
                        translation: pos,
                        rotation: face_z,
                        scale: Vec3::ONE,
                    },
                    parent: None,
                },
            )
            .unwrap();
    }

    let decal_rgba = render_capture(&mut viewport, &scene);
    assert_eq!(viewport.decal_render_count(), 1);
    assert_eq!(viewport.last_decal_count(), 5);

    // Wall region (lower-middle band y=26..56) must show strong projected decal changes across presets.
    let mut wall_changed_pixels = 0usize;
    for y in 26..56 {
        for x in 10..86 {
            let off = (y * 96 + x) * 4;
            let dr = (i32::from(decal_rgba[off]) - i32::from(base_rgba[off])).abs();
            let dg = (i32::from(decal_rgba[off + 1]) - i32::from(base_rgba[off + 1])).abs();
            let db = (i32::from(decal_rgba[off + 2]) - i32::from(base_rgba[off + 2])).abs();
            if dr + dg + db > 18 {
                wall_changed_pixels += 1;
            }
        }
    }
    assert!(
        wall_changed_pixels >= 80,
        "projected decals must visibly alter wall surface pixels (changed={wall_changed_pixels})"
    );

    // Top sky band (y=0..10, directly overlapping FloatingAirDecal above the wall) must be sky
    // in the baseline and remain 100% untouched because depth reconstruction discards sky depth.
    for y in 0..10 {
        for x in 32..64 {
            let off = (y * 96 + x) * 4;
            assert!(
                base_rgba[off] < 80 && base_rgba[off + 1] < 95,
                "expected empty sky in baseline at ({x},{y}), got {:?}",
                &base_rgba[off..off + 3]
            );
            assert_eq!(
                &decal_rgba[off..off + 3],
                &base_rgba[off..off + 3],
                "floating decal in empty sky must not render at pixel ({x},{y})"
            );
        }
    }

    // 4x MSAA + resize parity with projected decals active must pass with zero wgpu validation errors.
    scene.npr_look.msaa_samples = 4;
    viewport.resize(&device, 128, 80);
    let _msaa_rgba = render_capture(&mut viewport, &scene);
    assert!(viewport.decal_render_count() >= 2);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C2e projected decals smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c2f_static_draw_call_batching_reduces_draws_preserves_hierarchy_outlines_and_dirty_rebuild(
) {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 96, 64);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
        .unwrap();
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.02, 0.03, 0.05];

    let pal_stone = PaletteIndex::new(2).unwrap();
    let pal_roof = PaletteIndex::new(3).unwrap();
    let custom_stone_mat = tessel_core::MeshMaterial {
        roughness: 0.65,
        metallic: 0.15,
        ..tessel_core::MeshMaterial::default()
    };

    // Build 32 distinct static opaque meshes (16 palette-shaded + 16 custom-material),
    // each with its own unique LowPolyMesh Arc and distinct transform (including 1 negative scale).
    let mut palette_ids = Vec::with_capacity(16);
    let mut custom_ids = Vec::with_capacity(16);
    for i in 0..16usize {
        let col = (i % 4) as f32;
        let row = (i / 4) as f32;
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreatePrimitiveMesh {
                    name: format!("PalHouse_{i}"),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 0.6 + (i as f32) * 0.01,
                    material: pal_stone,
                },
            )
            .unwrap();
        let pid = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetNodeTransform {
                    node_id: pid,
                    transform: Transform {
                        translation: Vec3::new(col * 1.1 - 1.65, 0.3, row * 1.1 - 1.65),
                        rotation: glam::Quat::from_rotation_y((i as f32) * 0.15),
                        scale: if i == 3 {
                            Vec3::new(-1.0, 1.0, 1.0)
                        } else {
                            Vec3::ONE
                        },
                    },
                },
            )
            .unwrap();
        palette_ids.push(pid);

        history
            .execute(
                &mut scene,
                tessel_core::Command::CreatePrimitiveMesh {
                    name: format!("CustomRoof_{i}"),
                    kind: tessel_core::PrimitiveKind::Cone,
                    size: 0.65 + (i as f32) * 0.01,
                    material: pal_roof,
                },
            )
            .unwrap();
        let cid = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetMeshMaterial {
                    node_id: cid,
                    material: custom_stone_mat,
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetNodeTransform {
                    node_id: cid,
                    transform: Transform {
                        translation: Vec3::new(col * 1.1 - 1.65, 0.95, row * 1.1 - 1.65),
                        rotation: glam::Quat::IDENTITY,
                        scale: Vec3::ONE,
                    },
                },
            )
            .unwrap();
        custom_ids.push(cid);
    }

    // 1. User node hierarchy remains 100% untouched (32 distinct SceneNodes & LowPolyMeshes).
    assert_eq!(scene.nodes.len(), 32);
    assert_eq!(scene.lowpoly_meshes.len(), 32);

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.5, 0.0);
    cam.distance = 6.5;
    cam.yaw = 0.45;
    cam.pitch = 0.45;
    let cam_2d = PixelCamera2D::new();

    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.static_batch_count(),
        2,
        "16 palette meshes + 16 identical-material custom meshes must coalesce into 2 static batches"
    );
    assert_eq!(viewport.static_batched_mesh_count(), 32);
    assert_eq!(
        viewport.custom_mesh_upload_count(),
        1,
        "16 custom meshes sharing identical material must upload only 1 batched GPU mesh"
    );

    let render_capture =
        |vp: &mut ViewportRenderer, sc: &SceneState, render_preview: bool| -> Vec<u8> {
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tessel-smoke-c2f-static-batching"),
            });
            vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, render_preview);
            queue.submit(Some(enc.finish()));
            vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
                .expect("C2f static batching readback must succeed")
                .2
        };

    let pbr_rgba = render_capture(&mut viewport, &scene, true);
    assert!(pbr_rgba.iter().any(|&b| b > 20));
    assert_eq!(
        viewport.last_draw_call_count(),
        2,
        "32 static opaque meshes across 2 materials must execute in exactly 2 draw_indexed calls"
    );

    // 2. Selection highlight & NPR Sumi-e outline remain accurate while static batching is active.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SelectNode(Some(palette_ids[0])),
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let selected_overlay_rgba = render_capture(&mut viewport, &scene, false);
    assert_ne!(
        pbr_rgba, selected_overlay_rgba,
        "selection wireframe/gizmo overlay must remain visibly rendered for batched nodes"
    );

    history
        .execute(
            &mut scene,
            tessel_core::Command::SetShadingMode(tessel_core::ViewportShadingMode::NprSumie),
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let sumie_rgba = render_capture(&mut viewport, &scene, true);
    assert!(sumie_rgba.iter().any(|&b| b > 20));
    assert_eq!(viewport.last_draw_call_count(), 2);

    // 3. Per-node dirty rebuild accuracy: editing 1 custom mesh must re-triangulate ONLY that 1 node
    //    and leave the untouched palette group arena at 0 extra GPU uploads.
    let lp_rebuilds_before = viewport.lowpoly_node_rebuild_count();
    let arena_uploads_before = viewport.arena_upload_count();
    let custom_uploads_before = viewport.custom_mesh_upload_count();
    let edited_id = custom_ids[5];
    let face_ids: Vec<_> = (0..scene.lowpoly_meshes[&edited_id].faces.len())
        .map(tessel_core::FaceId)
        .collect();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshFaceMaterials {
                node_id: edited_id,
                face_ids,
                material: pal_stone,
            },
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    assert_eq!(
        viewport.lowpoly_node_rebuild_count(),
        lp_rebuilds_before + 1,
        "editing 1 batched mesh must re-triangulate ONLY that 1 dirty node, not all 32"
    );
    assert_eq!(
        viewport.arena_upload_count(),
        arena_uploads_before,
        "editing a custom-material batched mesh must trigger 0 uploads on the untouched palette arena"
    );
    assert_eq!(
        viewport.custom_mesh_upload_count(),
        custom_uploads_before + 1,
        "only the affected custom static batch must re-upload to GPU"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C2f static batching smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_c3a_smart_material_noise_triplanar_patterns_and_pbr_presets() {
    let Some((device, queue, info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping C3a GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    eprintln!(
        "C3a GPU smoke adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    scene.active_mode = AppMode::Poly;
    scene.npr_look.msaa_samples = 1;

    let cam = OrbitCamera {
        target: Vec3::new(0.0, 1.0, 0.0),
        distance: 4.2,
        yaw: 0.65,
        pitch: 0.35,
        ..Default::default()
    };
    let cam_2d = PixelCamera2D::default();

    let render_capture = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-c3a-materials"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("C3a readback must succeed")
            .2
    };

    let pixel_luma_stddev = |rgba: &[u8]| -> f32 {
        let mut vals = Vec::new();
        for px in rgba.as_chunks::<4>().0 {
            let l =
                (0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2]))
                    / 255.0;
            if l > 0.08 {
                vals.push(l);
            }
        }
        if vals.is_empty() {
            return 0.0;
        }
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        let var = vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / vals.len() as f32;
        var.sqrt()
    };

    // 1. Create a cube with intentionally collapsed/degenerate UVs ([0.05, 0.05] everywhere)
    //    to prove GPU triplanar mapping projects procedural Brick pattern + auto-normal cleanly.
    let stone_idx = PaletteIndex::new(10).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetPaletteEntry {
                index: stone_idx,
                entry: tessel_core::PbrMaterialPreset::StoneWeathered.to_palette_entry(None),
            },
        )
        .unwrap();
    let mut collapsed_cube =
        tessel_core::mesh::ops::create_primitive(tessel_core::PrimitiveKind::Cube, 2.0, stone_idx);
    for face in &mut collapsed_cube.faces {
        face.uvs = vec![[0.05, 0.05]; face.vertices.len()];
    }
    history
        .execute(
            &mut scene,
            tessel_core::Command::ImportLowPolyMesh {
                name: "WallBlock".into(),
                mesh: Box::new(collapsed_cube),
            },
        )
        .unwrap();
    let wall_id = scene.selected_node.unwrap();

    let mut pat_params = tessel_core::PatternFillParams::from_primary(
        tessel_core::ProceduralPatternKind::Brick,
        tessel_core::PbrMaterialPreset::Terracotta.base_color(),
    );
    pat_params.secondary_color = tessel_core::Rgba8::rgb(112, 54, 38);
    pat_params.mortar_color = tessel_core::Rgba8::rgb(42, 38, 36);
    pat_params.resolution = 128;
    pat_params.repeat_x = 4.0;
    pat_params.repeat_y = 4.0;
    pat_params.bump_strength = 2.0;
    let brick_out = tessel_core::generate_pattern_texture(None, &pat_params).unwrap();

    // First render with standard UV mapping (collapsed UVs -> uniform flat texel).
    history
        .execute(
            &mut scene,
            tessel_core::Command::Transaction(vec![
                tessel_core::Command::SetMeshTexture {
                    node_id: wall_id,
                    texture: Some(brick_out.albedo.clone()),
                },
                tessel_core::Command::SetMeshNormalMap {
                    node_id: wall_id,
                    normal_map: brick_out.normal_map.clone(),
                },
                tessel_core::Command::SetMeshMaterial {
                    node_id: wall_id,
                    material: tessel_core::MeshMaterial {
                        triplanar_mapping: false,
                        ..tessel_core::PbrMaterialPreset::Terracotta.to_mesh_material()
                    },
                },
            ]),
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let collapsed_uv_rgba = render_capture(&mut viewport, &scene);

    // Enable GPU triplanar mapping -> bricks & mortar + whiteout normals appear cleanly across all faces.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: wall_id,
                material: tessel_core::MeshMaterial {
                    triplanar_mapping: true,
                    triplanar_scale: 1.5,
                    triplanar_sharpness: 4.0,
                    ..tessel_core::PbrMaterialPreset::Terracotta.to_mesh_material()
                },
            },
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let triplanar_rgba = render_capture(&mut viewport, &scene);

    assert_ne!(
        collapsed_uv_rgba, triplanar_rgba,
        "GPU triplanar mapping must visibly project pattern + normal relief even on degenerate UVs"
    );
    let tri_std = pixel_luma_stddev(&triplanar_rgba);
    assert!(
        tri_std > 0.03,
        "GPU triplanar brick render must show strong brick/mortar luminance variation (std={tri_std:.4})"
    );

    // 2. Smart Material procedural StoneGrain + auto-normal + Water PBR preset (Pass 2.5 refraction).
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "WaterSlab".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.4,
                material: stone_idx,
            },
        )
        .unwrap();
    let water_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeTransform {
                node_id: water_id,
                transform: Transform {
                    translation: Vec3::new(1.5, 0.0, 0.5),
                    ..Transform::default()
                },
            },
        )
        .unwrap();
    let water_mesh = scene.lowpoly_meshes[&water_id].clone();
    let mut sm_params = tessel_core::SmartMaterialParams::from_base(
        tessel_core::PbrMaterialPreset::StoneWeathered.base_color(),
    );
    sm_params.resolution = 64;
    sm_params.samples = 8;
    sm_params.noise_kind = tessel_core::SmartMaterialNoiseKind::StoneGrain;
    sm_params.bump_strength = 1.5;
    sm_params.triplanar = true;
    let sm_out = tessel_core::generate_smart_material_texture(&water_mesh, &sm_params).unwrap();
    assert!(sm_out.normal_map.is_some());

    history
        .execute(
            &mut scene,
            tessel_core::Command::Transaction(vec![
                tessel_core::Command::SetMeshTexture {
                    node_id: water_id,
                    texture: Some(sm_out.albedo),
                },
                tessel_core::Command::SetMeshNormalMap {
                    node_id: water_id,
                    normal_map: sm_out.normal_map,
                },
                tessel_core::Command::SetMeshMaterial {
                    node_id: water_id,
                    material: tessel_core::MeshMaterial {
                        triplanar_mapping: true,
                        triplanar_scale: 1.2,
                        triplanar_sharpness: 4.0,
                        ..tessel_core::PbrMaterialPreset::Water.to_mesh_material()
                    },
                },
            ]),
        )
        .unwrap();
    viewport.sync_scene(&device, &queue, &scene, None, None);
    let final_rgba = render_capture(&mut viewport, &scene);
    assert!(final_rgba.iter().any(|&b| b > 25));

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on C3a GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_d1b_and_d1c_radial_array_scatter_instancing_and_auto_smooth_split_normals() {
    let Some((device, queue, info, _gpu_guard)) = request_test_device() else {
        eprintln!(
            "skipping D1b/D1c GPU smoke test: no compatible GPU or software adapter available"
        );
        return;
    };
    eprintln!(
        "D1b/D1c GPU smoke adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.studio_render_config = tessel_core::StudioRenderConfig::studio_default();

    let stone_idx = PaletteIndex::new(1).unwrap();
    scene.palette.set(
        stone_idx,
        tessel_core::PaletteEntry::matte("Stone", tessel_core::Rgba8::rgb(195, 190, 180)),
    );

    // 1. D1c Auto-Smooth on a Cylinder: flat vs full-smooth vs auto_smooth_angle_deg=40°
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreatePrimitiveMesh {
                name: "AutoSmoothCylinder".into(),
                kind: tessel_core::PrimitiveKind::Cylinder,
                size: 1.8,
                material: stone_idx,
            },
        )
        .unwrap();
    let cyl_id = scene.selected_node.unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.9, 0.0);
    cam.distance = 3.2;
    cam.yaw = 0.55;
    cam.pitch = 0.55;
    let cam_2d = PixelCamera2D::new();

    let render_frame = |vp: &mut ViewportRenderer, sc: &SceneState, c: &OrbitCamera| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-d1-frame"),
        });
        vp.render(&queue, &mut enc, sc, c, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        let (_, _, rgba) = vp
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("D1 GPU readback must succeed");
        rgba
    };

    let rgba_flat = render_frame(&mut viewport, &scene, &cam);
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshSmoothShading {
                node_id: cyl_id,
                smooth: true,
                auto_smooth_angle_deg: None,
            },
        )
        .unwrap();
    let rgba_full_smooth = render_frame(&mut viewport, &scene, &cam);

    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshSmoothShading {
                node_id: cyl_id,
                smooth: true,
                auto_smooth_angle_deg: Some(50.0),
            },
        )
        .unwrap();
    let rgba_auto_smooth = render_frame(&mut viewport, &scene, &cam);

    let diff_bytes = |a: &[u8], b: &[u8]| -> usize {
        a.iter()
            .zip(b.iter())
            .filter(|(x, y)| x.abs_diff(**y) > 4)
            .count()
    };
    assert!(
        diff_bytes(&rgba_flat, &rgba_auto_smooth) > 20,
        "auto_smooth_angle_deg=50° must smooth 45° cylinder barrel compared to flat shading"
    );
    assert!(
        diff_bytes(&rgba_full_smooth, &rgba_auto_smooth) > 20,
        "auto_smooth_angle_deg=50° must preserve crisp 90° cylinder cap rim compared to full smooth"
    );

    // 2. D1b Radial Array + Scatter hardware GPU instancing: collapses into 1 draw call per master mesh!
    let radial_trs = tessel_core::compute_radial_array_transforms(
        &Transform::default(),
        &tessel_core::RadialArrayParams {
            count: 8,
            radius: 3.5,
            center: Vec3::ZERO,
            start_angle_deg: 0.0,
            angle_deg: 360.0,
            axis: 1,
            align_to_arc: true,
            include_end: false,
        },
    )
    .unwrap();
    let base_mat = glam::Mat4::from_scale_rotation_translation(
        radial_trs[0].scale,
        radial_trs[0].rotation,
        radial_trs[0].translation,
    );
    let rel_radial =
        tessel_core::compute_relative_instance_transforms(base_mat, &radial_trs[1..]).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::Transaction(vec![
                tessel_core::Command::SetNodeTransform {
                    node_id: cyl_id,
                    transform: radial_trs[0],
                },
                tessel_core::Command::SetMeshInstances {
                    node_id: cyl_id,
                    transforms: rel_radial,
                },
            ]),
        )
        .unwrap();

    cam.target = Vec3::new(0.0, 0.5, 0.0);
    cam.distance = 10.5;
    let rgba_radial = render_frame(&mut viewport, &scene, &cam);
    assert!(rgba_radial.iter().any(|&b| b > 20));
    assert_eq!(
        viewport.last_draw_call_count(),
        1,
        "8 radial-array pillars must collapse into 1 single hardware instanced draw call"
    );
    assert_eq!(viewport.last_instanced_count(), 8);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on D1b/D1c GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_d2b_billboard_crossed_and_camera_facing_alpha_cards() {
    let Some((device, queue, info, _gpu_guard)) = request_test_device() else {
        eprintln!(
            "skipping D2b billboard GPU smoke test: no compatible GPU or software adapter available"
        );
        return;
    };
    eprintln!(
        "D2b billboard GPU smoke adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let (w, h) = (160u32, 160u32);
    let mut viewport = ViewportRenderer::new(&device, w, h);
    let pixel_cam = PixelCamera2D::new();

    let render_frame =
        |vp: &mut ViewportRenderer, scene: &SceneState, cam: &OrbitCamera| -> Vec<u8> {
            vp.sync_scene(&device, &queue, scene, None, None);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("d2b-billboard-smoke"),
            });
            vp.render(&queue, &mut encoder, scene, cam, &pixel_cam, 1.0, true);
            queue.submit(Some(encoder.finish()));
            let (_, _, rgba) = vp
                .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
                .expect("D2b billboard GPU readback must succeed");
            rgba
        };

    // 1. Camera-facing Spherical billboard card viewed edge-on from +X (yaw = PI/2):
    // A static XY quad disappears edge-on, whereas a camera-facing billboard stays full width!
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.02, 0.02, 0.04];

    let steam_mat = PaletteIndex::new(2).unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateBillboardMesh {
                name: "SteamCard".into(),
                params: tessel_core::BillboardParams {
                    width: 2.2,
                    height: 2.2,
                    style: tessel_core::BillboardStyle::CameraSpherical,
                    anchor: tessel_core::PrimitiveAnchor::Center,
                    material: steam_mat,
                    preset: tessel_core::BillboardTexturePreset::SoftPuff,
                    texture_size: 64,
                    opacity: 0.95,
                    unlit: Some(true),
                    ..tessel_core::BillboardParams::default()
                },
                transform: Transform::default(),
            },
        )
        .unwrap();
    let bb_id = scene.active_lowpoly_node().unwrap();

    // Camera looking from +X along -X (90 degrees edge-on to local XY quad).
    let mut cam = OrbitCamera::new();
    cam.target = Vec3::ZERO;
    cam.distance = 4.0;
    cam.yaw = std::f32::consts::FRAC_PI_2;
    cam.pitch = 0.0;

    let rgba_billboard = render_frame(&mut viewport, &scene, &cam);
    let bright_bb_pixels = rgba_billboard
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 45 || px[1] > 45 || px[2] > 45)
        .count();

    // Now switch billboard_mode to None (static XY quad viewed edge-on from +X).
    let mut static_mat = scene.lowpoly_meshes[&bb_id].material;
    static_mat.billboard_mode = tessel_core::BillboardMode::None;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: bb_id,
                material: static_mat,
            },
        )
        .unwrap();
    let rgba_edge_on = render_frame(&mut viewport, &scene, &cam);
    let bright_edge_pixels = rgba_edge_on
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 45 || px[1] > 45 || px[2] > 45)
        .count();

    assert!(
        bright_bb_pixels > 800 && bright_bb_pixels > bright_edge_pixels * 8,
        "camera-facing billboard must rotate to face +X camera (bb={bright_bb_pixels}px vs edge-on static={bright_edge_pixels}px)"
    );

    // 2. Crossed-plane alpha-masked foliage card renders lush interior with transparent corners.
    let mut foliage_scene = SceneState::new();
    let mut foliage_hist = tessel_core::HistoryStack::new();
    foliage_scene.active_mode = AppMode::Poly;
    foliage_scene.environment.show_grid = false;
    foliage_scene.environment.show_ground_shadow = false;
    foliage_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    foliage_scene.environment.background_color = [0.02, 0.02, 0.05];
    let green_mat = PaletteIndex::new(5).unwrap();
    foliage_hist
        .execute(
            &mut foliage_scene,
            tessel_core::Command::CreateBillboardMesh {
                name: "FoliageCross".into(),
                params: tessel_core::BillboardParams {
                    width: 2.0,
                    height: 2.0,
                    style: tessel_core::BillboardStyle::Crossed,
                    planes: 3,
                    anchor: tessel_core::PrimitiveAnchor::Center,
                    material: green_mat,
                    preset: tessel_core::BillboardTexturePreset::Foliage,
                    texture_size: 64,
                    ..tessel_core::BillboardParams::default()
                },
                transform: Transform::default(),
            },
        )
        .unwrap();
    cam.yaw = 0.6;
    cam.pitch = 0.25;
    let rgba_foliage = render_frame(&mut viewport, &foliage_scene, &cam);
    let foliage_px = rgba_foliage
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[1] > 35)
        .count();
    let bg_px = rgba_foliage
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] < 25 && px[1] < 25 && px[2] < 35)
        .count();
    assert!(
        foliage_px > 400 && bg_px > 400,
        "crossed foliage billboard must render alpha-masked leaves over background (foliage={foliage_px}, bg={bg_px})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on D2b billboard GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_d2d_single_bounce_gi_lightmap_and_vertex_bounce_preview() {
    let Some((device, queue, info, _gpu_guard)) = request_test_device() else {
        eprintln!(
            "skipping D2d GI lightmap GPU smoke test: no compatible GPU or software adapter available"
        );
        return;
    };
    eprintln!(
        "D2d GI lightmap GPU smoke adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let pixel_cam = PixelCamera2D::new();

    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.02, 0.02, 0.03];
    scene.environment.hemisphere_intensity = 0.0;
    scene.environment.ibl_enabled = false;
    scene.lighting.key_intensity = 2.0;
    scene.lighting.fill_intensity = 0.0;
    scene.lighting.rim_intensity = 0.0;
    scene.lighting.key_light_color = [1.0, 1.0, 1.0];
    scene.light_azimuth = std::f32::consts::PI;
    scene.light_elevation = 0.25;

    let white_idx = PaletteIndex::new(20).unwrap();
    let red_idx = PaletteIndex::new(21).unwrap();
    scene.palette.set(
        white_idx,
        tessel_core::PaletteEntry::matte("WhitePlaster", tessel_core::Rgba8::rgb(245, 245, 245)),
    );
    scene.palette.set(
        red_idx,
        tessel_core::PaletteEntry::matte("RedBounceWall", tessel_core::Rgba8::rgb(245, 18, 18)),
    );

    let mut floor = tessel_core::PolyMesh::new();
    floor.vertices = vec![
        Vec3::new(-1.0, 0.0, -1.0),
        Vec3::new(1.0, 0.0, -1.0),
        Vec3::new(1.0, 0.0, 1.0),
        Vec3::new(-1.0, 0.0, 1.0),
    ];
    floor.faces = vec![tessel_core::Face::with_uvs(
        vec![0, 3, 2, 1],
        white_idx,
        vec![[0.05, 0.05], [0.05, 0.95], [0.95, 0.95], [0.95, 0.05]],
    )];
    history
        .execute(
            &mut scene,
            tessel_core::Command::ImportLowPolyMesh {
                name: "WhiteFloor".into(),
                mesh: Box::new(floor),
            },
        )
        .unwrap();
    let floor_id = scene.active_lowpoly_node().unwrap();

    let mut red_wall = tessel_core::PolyMesh::new();
    red_wall.vertices = vec![
        Vec3::new(-1.5, 0.0, 1.05),
        Vec3::new(1.5, 0.0, 1.05),
        Vec3::new(1.5, 2.5, 1.05),
        Vec3::new(-1.5, 2.5, 1.05),
    ];
    red_wall.faces = vec![tessel_core::Face::new(vec![0, 1, 2, 3], red_idx)];
    red_wall.material.double_sided = true;
    history
        .execute(
            &mut scene,
            tessel_core::Command::ImportLowPolyMesh {
                name: "RedWall".into(),
                mesh: Box::new(red_wall),
            },
        )
        .unwrap();
    let wall_id = scene.active_lowpoly_node().unwrap();

    let baked = tessel_core::bake_mesh_maps_in_scene(
        &scene,
        floor_id,
        &tessel_core::BakeParams {
            resolution: 32,
            samples: 32,
            max_distance: 8.0,
            bias: 1e-3,
            dilation_px: 2,
            maps: vec![
                tessel_core::BakeMapKind::Lightmap,
                tessel_core::BakeMapKind::VertexGi,
            ],
            max_triangles: None,
        },
        &tessel_core::GiBakeParams {
            direct_intensity: 0.7,
            bounce_intensity: 2.5,
            sky_intensity: 0.0,
            include_scene_occluders: true,
            ..tessel_core::GiBakeParams::default()
        },
    )
    .unwrap();
    let lightmap_tex = baked.lightmap.expect("baked GI lightmap");
    let vertex_gi = baked.vertex_gi.expect("baked vertex GI");

    // Hide the red wall while inspecting the floor top-down so center pixels read pure floor color.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetNodeVisibility {
                node_id: wall_id,
                visible: false,
            },
        )
        .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::ZERO;
    cam.distance = 3.2;
    cam.yaw = 0.0;
    cam.pitch = 1.45; // nearly top-down looking at the white floor

    let center_rgb = |rgba: &[u8]| -> (f32, f32, f32) {
        let mut r = 0.0f32;
        let mut g = 0.0f32;
        let mut b = 0.0f32;
        let mut n = 0.0f32;
        for y in 44..84 {
            for x in 44..84 {
                let off = (y * 128 + x) * 4;
                r += f32::from(rgba[off]);
                g += f32::from(rgba[off + 1]);
                b += f32::from(rgba[off + 2]);
                n += 1.0;
            }
        }
        (r / n, g / n, b / n)
    };

    let render_128 = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d2d-gi-smoke-enc"),
        });
        vp.render(&queue, &mut encoder, sc, &cam, &pixel_cam, 1.0, true);
        queue.submit(Some(encoder.finish()));
        let (_, _, rgba) = vp
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("D2d GI lightmap GPU readback must succeed");
        rgba
    };

    // Baseline without lightmap: neutral white floor under white sun -> R ~= B.
    let base_rgba = render_128(&mut viewport, &scene);
    let (br, _bg, bb) = center_rgb(&base_rgba);
    assert!(
        (br - bb).abs() < 12.0,
        "unbaked white floor should be neutral (R={br:.1}, B={bb:.1})"
    );

    // 1. Attach baked GI lightmap -> red bounce bleed visibly warms the white floor (R > B).
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshLightmap {
                node_id: floor_id,
                lightmap: Some(lightmap_tex),
            },
        )
        .unwrap();
    let lm_rgba = render_128(&mut viewport, &scene);
    let (lr, _lg, lb) = center_rgb(&lm_rgba);
    assert!(
        lr > lb + 18.0,
        "baked GI lightmap preview must visibly show red bounce on white floor (R={lr:.1}, B={lb:.1})"
    );

    // 2. Boost lightmap_intensity -> visibly brighter floor in viewport.
    let mut boosted_mat = scene.lowpoly_meshes[&floor_id].material;
    boosted_mat.lightmap_intensity = 2.0;
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshMaterial {
                node_id: floor_id,
                material: boosted_mat,
            },
        )
        .unwrap();
    let lm_boost_rgba = render_128(&mut viewport, &scene);
    let (lbr, _, _) = center_rgb(&lm_boost_rgba);
    assert!(
        lbr > lr + 10.0,
        "higher lightmap_intensity must brighten viewport preview (boost={lbr:.1} vs base={lr:.1})"
    );

    // 3. Clear lightmap and bind baked Vertex GI (`COLOR_0`) -> warm red bounce also renders live.
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshLightmap {
                node_id: floor_id,
                lightmap: None,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetMeshVertexColors {
                node_id: floor_id,
                updates: vertex_gi.into_iter().collect(),
            },
        )
        .unwrap();
    let vgi_rgba = render_128(&mut viewport, &scene);
    let (vr, _vg, vb) = center_rgb(&vgi_rgba);
    assert!(
        vr > vb + 12.0,
        "baked Vertex GI COLOR_0 preview must visibly warm white floor (R={vr:.1}, B={vb:.1})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on D2d GI lightmap GPU smoke test: {validation_err:?}"
    );
}

fn make_smoke_cube_mesh(half: f32, pal_raw: u8) -> PolyMesh {
    let pal = PaletteIndex::new(pal_raw).unwrap();
    let mut mesh = PolyMesh::new();
    mesh.vertices = vec![
        Vec3::new(-half, 0.0, half),
        Vec3::new(half, 0.0, half),
        Vec3::new(half, half * 2.0, half),
        Vec3::new(-half, half * 2.0, half),
        Vec3::new(-half, 0.0, -half),
        Vec3::new(half, 0.0, -half),
        Vec3::new(half, half * 2.0, -half),
        Vec3::new(-half, half * 2.0, -half),
    ];
    mesh.faces = vec![
        Face {
            vertices: vec![0, 1, 2, 3],
            material: pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
        Face {
            vertices: vec![5, 4, 7, 6],
            material: pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
        Face {
            vertices: vec![4, 0, 3, 7],
            material: pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
        Face {
            vertices: vec![1, 5, 6, 2],
            material: pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
        Face {
            vertices: vec![3, 2, 6, 7],
            material: pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
        Face {
            vertices: vec![4, 5, 1, 0],
            material: pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
    ];
    mesh
}

#[test]
fn smoke_ar3_1_indirect_multidraw_slab_compaction_gpu_skinning_and_cascade_shadows() {
    let Some((device, queue, _info, _gpu_guard)) =
        request_test_device_with_recommended_features(true)
    else {
        eprintln!("skipping AR3.1 GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    viewport.set_gpu_rebuild_budget(None);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.02, 0.02, 0.03];
    scene.post_process.bloom_enabled = false;
    scene.post_process.fog_enabled = false;
    scene.post_process.ssao_enabled = false;

    // 1. Unified Slab Sub-Allocation, Indirect Multi-Draw, Per-Arena Frustum Culling & Compaction
    let add_grouped_cube = |sc: &mut SceneState, name: &str, pos: Vec3, pal_raw: u8| {
        let gid = sc.allocate_node_id();
        sc.nodes.insert(
            gid,
            SceneNode {
                id: gid,
                name: format!("Group_{name}"),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        let nid = sc.allocate_node_id();
        sc.nodes.insert(
            nid,
            SceneNode {
                id: nid,
                name: name.to_string(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: Some(gid),
                transform: Transform {
                    translation: pos,
                    ..Transform::default()
                },
            },
        );
        sc.lowpoly_meshes.insert(
            nid,
            std::sync::Arc::new(make_smoke_cube_mesh(0.55, pal_raw)),
        );
        (gid, nid)
    };

    let (_g_near, _n_near) = add_grouped_cube(&mut scene, "Near", Vec3::new(-1.0, 0.0, 0.0), 3);
    let (g_off, n_off) = add_grouped_cube(&mut scene, "OffFrustum", Vec3::new(140.0, 0.0, 0.0), 4);
    let (_g_right, _n_right) = add_grouped_cube(&mut scene, "Right", Vec3::new(1.0, 0.0, 0.0), 5);
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.5, 0.0);
    cam.distance = 5.5;
    cam.yaw = 0.0;
    cam.pitch = 0.25;
    let cam_2d = PixelCamera2D::new();

    let render_frame = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-ar3-1"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("AR3.1 readback must succeed")
            .2
    };

    let before_compact_rgba = render_frame(&mut viewport, &scene);
    assert!(
        viewport.arena_count() >= 3,
        "expected >= 3 sub-allocated group arenas, got {}",
        viewport.arena_count()
    );
    assert!(
        viewport.arena_frustum_culled_count() >= 1,
        "off-frustum arena at x=140 must be culled by per-arena frustum culling"
    );
    if viewport.supports_multi_draw_indirect() {
        assert!(
            viewport.indirect_multi_draw_batch_count() >= 1 && viewport.indirect_draw_count() >= 2,
            "multi_draw_indexed_indirect must submit visible arenas in batched indirect calls"
        );
    }

    // Delete middle group arena and compact GPU slabs -> fragmentation returns to 0 and visual output stays identical.
    scene.lowpoly_meshes.remove(&n_off);
    scene.nodes.remove(&n_off);
    scene.nodes.remove(&g_off);
    scene.mark_modified();
    let _ = render_frame(&mut viewport, &scene);
    viewport.compact_arenas(&device, &queue);
    assert!(
        viewport.arena_compaction_count() >= 1,
        "GPU-to-GPU slab compaction must increment compaction counter"
    );
    assert_eq!(viewport.arena_vertex_fragmentation(), 0.0);
    assert_eq!(viewport.arena_index_fragmentation(), 0.0);
    scene.dirty_viewport = true;
    let after_compact_rgba = render_frame(&mut viewport, &scene);
    assert_eq!(
        before_compact_rgba, after_compact_rgba,
        "compacting GPU slabs must preserve pixel-identical rendering for remaining arenas"
    );

    // 2. GPU Compute Skinning (Zero CPU Vertex Re-Upload across animated bone poses)
    let rig_nid = scene.allocate_node_id();
    scene.nodes.insert(
        rig_nid,
        SceneNode {
            id: rig_nid,
            name: "SkinnedChar".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut char_mesh = make_smoke_cube_mesh(0.5, 2);
    for vi in 0..char_mesh.vertices.len() {
        char_mesh.skin_weights.insert(
            vi,
            tessel_core::VertexSkinWeights {
                joints: [0, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
        );
    }
    scene
        .lowpoly_meshes
        .insert(rig_nid, std::sync::Arc::new(char_mesh));

    let mut rig = tessel_core::CharacterRig::biped_template();
    let root_bone = rig.bones[0].id;
    rig.bindings.push(tessel_core::SkinBinding {
        bone_id: root_bone,
        node_id: rig_nid,
    });
    scene.character_rig = Some(rig);
    scene.mark_modified();

    let pose0_rgba = render_frame(&mut viewport, &scene);
    let rest_uploads_0 = viewport.gpu_skinning_rest_upload_count();
    let lp_rebuilds_0 = viewport.lowpoly_node_rebuild_count();
    let custom_uploads_0 = viewport.custom_mesh_upload_count();
    let dispatches_0 = viewport.gpu_skinning_dispatch_count();
    assert!(rest_uploads_0 >= 1, "rest-pose vertices must upload once");
    assert!(
        dispatches_0 >= 1,
        "GPU compute skinning must dispatch on pose 0"
    );

    // Animate bone pose without modifying mesh geometry -> zero CPU triangulation / vertex re-upload!
    if let Some(rig) = scene.character_rig.as_mut() {
        rig.bones[0].pose_local.translation = Vec3::new(1.8, 0.9, 0.0);
        rig.playback_time = 0.5;
    }
    scene.mark_modified();
    let pose1_rgba = render_frame(&mut viewport, &scene);

    assert!(
        viewport.gpu_skinning_dispatch_count() > dispatches_0,
        "GPU compute skinning must dispatch again on animated pose"
    );
    assert_eq!(
        viewport.gpu_skinning_rest_upload_count(),
        rest_uploads_0,
        "animation frame must NOT re-upload rest-pose vertices"
    );
    assert_eq!(
        viewport.lowpoly_node_rebuild_count(),
        lp_rebuilds_0,
        "animation frame must NOT re-triangulate low-poly mesh on CPU"
    );
    assert_eq!(
        viewport.custom_mesh_upload_count(),
        custom_uploads_0,
        "animation frame must NOT upload new CPU vertex buffers"
    );
    assert_ne!(
        pose0_rgba, pose1_rgba,
        "GPU-skinned character must visibly deform to the new animated bone pose"
    );

    // 3. Optional 2-Cascade Directional Shadow Map (`Near 0..10m` + `Mid 0..45m`)
    let floor_id = scene.allocate_node_id();
    scene.nodes.insert(
        floor_id,
        SceneNode {
            id: floor_id,
            name: "CascadeFloor".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut floor = PolyMesh::new();
    floor.vertices = vec![
        Vec3::new(-22.0, 0.0, 22.0),
        Vec3::new(22.0, 0.0, 22.0),
        Vec3::new(22.0, 0.0, -22.0),
        Vec3::new(-22.0, 0.0, -22.0),
    ];
    floor.faces = vec![Face {
        vertices: vec![0, 1, 2, 3],
        material: PaletteIndex::new(1).unwrap(),
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    }];
    scene
        .lowpoly_meshes
        .insert(floor_id, std::sync::Arc::new(floor));
    scene.environment.shadow_cascade_enabled = true;
    scene.environment.shadow_cascade_split_m = 10.0;
    scene.mark_modified();
    let _cascade_rgba = render_frame(&mut viewport, &scene);
    assert!(
        viewport.shadow_cascade_render_count() >= 1,
        "enabling 2-cascade shadow split must execute Cascade 1 (Mid) shadow depth pass"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on AR3.1 GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_ar3_2_ssao_halfres_cutout_ambient_split_dissolve_shadow_burn_edge_tilted_planar_halfres_dof_and_cube_lut(
) {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping AR3.2 GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    viewport.set_gpu_rebuild_budget(None);
    let cam_2d = PixelCamera2D::new();

    let render_128 = |vp: &mut ViewportRenderer, sc: &SceneState, cam: &OrbitCamera| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-ar3-2"),
        });
        vp.render(&queue, &mut enc, sc, cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("AR3.2 readback must succeed")
            .2
    };

    let region_avg_rgb = |rgba: &[u8], x0: usize, y0: usize, x1: usize, y1: usize| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut n = 0.0f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * 128 + x) * 4;
                sum[0] += f32::from(rgba[i]);
                sum[1] += f32::from(rgba[i + 1]);
                sum[2] += f32::from(rgba[i + 2]);
                n += 1.0;
            }
        }
        [sum[0] / n, sum[1] / n, sum[2] / n]
    };

    // 1. Half-res SSAO bilateral upsample + Ambient/IBL-only split vs post-composite
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.05, 0.06, 0.08];
    scene.environment.hemisphere_intensity = 1.2;
    scene.environment.ibl_enabled = true;
    scene.environment.ibl_intensity = 0.6;
    scene.lighting.key_intensity = 1.8;
    scene.lighting.ambient_intensity = 0.8;
    scene.lighting.shadow_strength = 0.0;
    scene.post_process.bloom_enabled = false;
    scene.post_process.fog_enabled = false;
    let white_pal = PaletteIndex::new(1).unwrap();
    scene.palette.set(
        white_pal,
        tessel_core::PaletteEntry::matte("White", tessel_core::Rgba8::rgb(235, 235, 235)),
    );

    // Build concave corner (floor + back wall + left wall)
    let corner_id = scene.allocate_node_id();
    scene.nodes.insert(
        corner_id,
        SceneNode {
            id: corner_id,
            name: "Corner".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut corner = PolyMesh::new();
    corner.vertices = vec![
        // Floor y=0
        Vec3::new(-3.0, 0.0, 3.0),
        Vec3::new(3.0, 0.0, 3.0),
        Vec3::new(3.0, 0.0, -3.0),
        Vec3::new(-3.0, 0.0, -3.0),
        // Back wall z=-1.0
        Vec3::new(-3.0, 0.0, -1.0),
        Vec3::new(3.0, 0.0, -1.0),
        Vec3::new(3.0, 4.0, -1.0),
        Vec3::new(-3.0, 4.0, -1.0),
    ];
    corner.faces = vec![
        Face {
            vertices: vec![0, 1, 2, 3],
            material: white_pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
        Face {
            vertices: vec![4, 5, 6, 7],
            material: white_pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        },
    ];
    scene
        .lowpoly_meshes
        .insert(corner_id, std::sync::Arc::new(corner));
    scene.mark_modified();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.4, -0.8);
    cam.distance = 3.2;
    cam.yaw = 0.0;
    cam.pitch = 0.45;

    scene.post_process.ssao_enabled = false;
    scene.mark_modified();
    let no_ssao = render_128(&mut viewport, &scene, &cam);

    scene.post_process.ssao_enabled = true;
    scene.post_process.ssao_half_res = true;
    scene.post_process.ssao_ambient_only = true;
    scene.post_process.ssao_radius = 1.2;
    scene.post_process.ssao_intensity = 2.5;
    scene.mark_modified();
    let half_amb_ssao = render_128(&mut viewport, &scene, &cam);
    assert!(
        viewport.ssao_half_res_render_count() >= 1,
        "half-res SSAO bilateral upsample pass must execute"
    );

    scene.post_process.ssao_ambient_only = false;
    scene.mark_modified();
    let half_post_ssao = render_128(&mut viewport, &scene, &cam);

    let luma = |rgb: [f32; 3]| rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722;
    let l_none = luma(region_avg_rgb(&no_ssao, 48, 52, 80, 76));
    let l_amb = luma(region_avg_rgb(&half_amb_ssao, 48, 52, 80, 76));
    let l_post = luma(region_avg_rgb(&half_post_ssao, 48, 52, 80, 76));
    assert!(
        l_amb < l_none - 1.5,
        "half-res ambient-only SSAO must visibly darken concave crease (amb={l_amb:.2} vs none={l_none:.2})"
    );
    assert!(
        l_amb > l_post + 1.0,
        "ambient/IBL-only SSAO must preserve more direct sun luminance than post-composite multiply (amb={l_amb:.2} vs post={l_post:.2})"
    );

    // 2. Alpha-Mask Cutout SSAO Prepass: fully transparent cutout quad must NOT cast solid box AO
    let cutout_id = scene.allocate_node_id();
    scene.nodes.insert(
        cutout_id,
        SceneNode {
            id: cutout_id,
            name: "TransparentCutoutCard".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut card = PolyMesh::new();
    card.vertices = vec![
        Vec3::new(-1.5, 0.05, 0.1),
        Vec3::new(1.5, 0.05, 0.1),
        Vec3::new(1.5, 2.0, 0.1),
        Vec3::new(-1.5, 2.0, 0.1),
    ];
    card.faces = vec![Face {
        vertices: vec![0, 1, 2, 3],
        material: white_pal,
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    }];
    card.texture = Some(MeshTexture {
        width: 2,
        height: 2,
        rgba: vec![0u8; 16], // alpha == 0 everywhere
    });
    card.material.alpha_mode = tessel_core::AlphaMode::Mask { cutoff: 0.5 };
    card.material.double_sided = true;
    scene
        .lowpoly_meshes
        .insert(cutout_id, std::sync::Arc::new(card));
    scene.post_process.ssao_ambient_only = true;
    scene.mark_modified();
    let with_transparent_cutout = render_128(&mut viewport, &scene, &cam);
    assert_eq!(
        half_amb_ssao, with_transparent_cutout,
        "transparent alpha-mask cutout pixels must be discarded in SSAO prepass (no rectangular box AO)"
    );
    scene.lowpoly_meshes.remove(&cutout_id);
    scene.nodes.remove(&cutout_id);

    // 3. Noise Dissolve Shadow Perforation + Emissive Burn-Edge VFX
    let mut dis_scene = SceneState::new();
    dis_scene.active_mode = AppMode::Poly;
    dis_scene.environment.show_grid = false;
    dis_scene.environment.show_ground_shadow = false;
    dis_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    dis_scene.environment.background_color = [0.02, 0.02, 0.03];
    dis_scene.lighting.shadow_strength = 0.9;
    dis_scene.lighting.key_intensity = 1.6;
    dis_scene.lighting.ambient_intensity = 0.2;
    dis_scene.light_azimuth = 0.0;
    dis_scene.light_elevation = 1.45; // nearly overhead sun
    dis_scene.post_process.bloom_enabled = false;
    dis_scene.post_process.ssao_enabled = false;
    dis_scene.palette.set(
        white_pal,
        tessel_core::PaletteEntry::matte("White", tessel_core::Rgba8::rgb(240, 240, 240)),
    );
    let dark_blocker_pal = PaletteIndex::new(2).unwrap();
    dis_scene.palette.set(
        dark_blocker_pal,
        tessel_core::PaletteEntry::matte("DarkBlocker", tessel_core::Rgba8::rgb(32, 36, 44)),
    );

    let fl_id = dis_scene.allocate_node_id();
    dis_scene.nodes.insert(
        fl_id,
        SceneNode {
            id: fl_id,
            name: "ShadowFloor".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut fl = PolyMesh::new();
    fl.vertices = vec![
        Vec3::new(-4.0, 0.0, 4.0),
        Vec3::new(4.0, 0.0, 4.0),
        Vec3::new(4.0, 0.0, -4.0),
        Vec3::new(-4.0, 0.0, -4.0),
    ];
    fl.faces = vec![Face {
        vertices: vec![0, 1, 2, 3],
        material: white_pal,
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    }];
    dis_scene
        .lowpoly_meshes
        .insert(fl_id, std::sync::Arc::new(fl));

    let blocker_id = dis_scene.allocate_node_id();
    dis_scene.nodes.insert(
        blocker_id,
        SceneNode {
            id: blocker_id,
            name: "DissolveBlocker".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let make_blocker = |thresh: f32, edge_intensity: f32| {
        let mut m = PolyMesh::new();
        m.vertices = vec![
            Vec3::new(-2.0, 1.8, 2.0),
            Vec3::new(2.0, 1.8, 2.0),
            Vec3::new(2.0, 1.8, -2.0),
            Vec3::new(-2.0, 1.8, -2.0),
        ];
        m.faces = vec![Face {
            vertices: vec![0, 1, 2, 3],
            material: dark_blocker_pal,
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        }];
        m.material.double_sided = true;
        m.material.cast_shadow = true;
        m.material.dissolve_threshold = thresh;
        m.material.dissolve_noise_scale = 5.0;
        m.material.dissolve_edge_width = 0.16;
        m.material.dissolve_edge_color = [1.0, 0.25, 0.0];
        m.material.dissolve_edge_intensity = edge_intensity;
        std::sync::Arc::new(m)
    };
    dis_scene
        .lowpoly_meshes
        .insert(blocker_id, make_blocker(0.0, 6.0));
    dis_scene.mark_modified();

    let mut floor_cam = OrbitCamera::new();
    floor_cam.target = Vec3::new(0.0, 0.0, 0.0);
    floor_cam.distance = 3.2;
    floor_cam.yaw = 0.0;
    floor_cam.pitch = 0.25;
    let solid_shadow_rgba = render_128(&mut viewport, &dis_scene, &floor_cam);

    dis_scene
        .lowpoly_meshes
        .insert(blocker_id, make_blocker(0.65, 6.0));
    dis_scene.mark_modified();
    let dissolved_shadow_rgba = render_128(&mut viewport, &dis_scene, &floor_cam);
    let solid_floor_l = luma(region_avg_rgb(&solid_shadow_rgba, 36, 72, 92, 110));
    let dissolved_floor_l = luma(region_avg_rgb(&dissolved_shadow_rgba, 36, 72, 92, 110));
    assert!(
        dissolved_floor_l > solid_floor_l + 4.0,
        "noise dissolve in shadow_depth must perforate cast shadow and let light through (dissolved={dissolved_floor_l:.2} vs solid={solid_floor_l:.2})"
    );

    // Look directly down at the dark dissolving quad to verify orange HDR burn-edge emissive pixels
    // vs baseline dissolve with `dissolve_edge_intensity = 0.0`.
    let mut top_cam = OrbitCamera::new();
    top_cam.target = Vec3::new(0.0, 1.8, 0.0);
    top_cam.distance = 3.5;
    top_cam.yaw = 0.0;
    top_cam.pitch = 1.45;
    let burn_edge_rgba = render_128(&mut viewport, &dis_scene, &top_cam);
    let warm_burn_pixels = burn_edge_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 170 && px[0] > px[2].saturating_add(70))
        .count();
    assert!(
        warm_burn_pixels >= 20,
        "emissive dissolve burn-edge must produce visible warm glowing fringe pixels (found {warm_burn_pixels})"
    );
    dis_scene
        .lowpoly_meshes
        .insert(blocker_id, make_blocker(0.65, 0.0));
    dis_scene.mark_modified();
    let no_burn_rgba = render_128(&mut viewport, &dis_scene, &top_cam);
    let no_burn_warm_pixels = no_burn_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 170 && px[0] > px[2].saturating_add(70))
        .count();
    assert_eq!(
        no_burn_warm_pixels, 0,
        "disabling dissolve_edge_intensity must eliminate warm burn-edge pixels"
    );

    // 4. Tilted Arbitrary-Plane Planar Reflection + Multi-Mip Roughness Blur
    let mut refl_scene = SceneState::new();
    refl_scene.active_mode = AppMode::Poly;
    refl_scene.environment.show_grid = false;
    refl_scene.environment.show_ground_shadow = false;
    refl_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    refl_scene.environment.background_color = [0.02, 0.02, 0.04];
    refl_scene.environment.ibl_enabled = false;
    refl_scene.lighting.shadow_strength = 0.0;
    refl_scene.post_process.bloom_enabled = false;
    refl_scene.post_process.ssao_enabled = false;
    let dark_pal = PaletteIndex::new(1).unwrap();
    let red_pal = PaletteIndex::new(2).unwrap();
    refl_scene.palette.set(
        dark_pal,
        tessel_core::PaletteEntry::matte("Dark", tessel_core::Rgba8::rgb(35, 38, 44)),
    );
    refl_scene.palette.set(
        red_pal,
        tessel_core::PaletteEntry::matte("Red", tessel_core::Rgba8::rgb(255, 25, 20)),
    );

    // Tilted 45-deg mirror ramp: normal = normalize(0, 1, 1), passing through origin (offset = 0)
    let tilt_n = Vec3::new(0.0, 1.0, 1.0).normalize();
    let ramp_id = refl_scene.allocate_node_id();
    refl_scene.nodes.insert(
        ramp_id,
        SceneNode {
            id: ramp_id,
            name: "TiltedMirror".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut ramp = PolyMesh::new();
    ramp.vertices = vec![
        Vec3::new(-3.0, -2.0, 2.0),
        Vec3::new(3.0, -2.0, 2.0),
        Vec3::new(3.0, 2.0, -2.0),
        Vec3::new(-3.0, 2.0, -2.0),
    ];
    ramp.faces = vec![Face {
        vertices: vec![0, 1, 2, 3],
        material: dark_pal,
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    }];
    ramp.material.roughness = 0.12;
    ramp.material.metallic = 0.85;
    refl_scene
        .lowpoly_meshes
        .insert(ramp_id, std::sync::Arc::new(ramp));

    // Bright red cube positioned directly above the 45-deg tilted mirror (+normal side, out of
    // direct camera sight when viewing horizontally along -Z so only its reflection lands at center).
    let red_id = refl_scene.allocate_node_id();
    refl_scene.nodes.insert(
        red_id,
        SceneNode {
            id: red_id,
            name: "ReflectedRedCube".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform {
                translation: Vec3::new(0.0, 2.2, 0.0),
                ..Transform::default()
            },
        },
    );
    let mut red_cube = make_smoke_cube_mesh(0.65, 2);
    red_cube.material.unlit = true;
    refl_scene
        .lowpoly_meshes
        .insert(red_id, std::sync::Arc::new(red_cube));
    refl_scene.mark_modified();

    let mut mirror_cam = OrbitCamera::new();
    mirror_cam.target = Vec3::new(0.0, 0.0, 0.0);
    mirror_cam.distance = 5.0;
    mirror_cam.yaw = 0.0;
    mirror_cam.pitch = 0.05;

    refl_scene.environment.planar_reflection_enabled = false;
    refl_scene.mark_modified();
    let mirror_off = render_128(&mut viewport, &refl_scene, &mirror_cam);

    refl_scene.environment.planar_reflection_enabled = true;
    refl_scene.environment.planar_reflection_normal = tilt_n.to_array();
    refl_scene.environment.planar_reflection_height = 0.0;
    refl_scene.environment.planar_reflection_intensity = 1.6;
    refl_scene.environment.planar_reflection_roughness_cutoff = 0.65;
    refl_scene.environment.planar_reflection_blur = 1.0;
    refl_scene.mark_modified();
    let mirror_on = render_128(&mut viewport, &refl_scene, &mirror_cam);
    assert!(
        viewport.planar_reflection_render_count() >= 1,
        "tilted planar reflection pass must execute"
    );
    assert!(
        viewport.planar_reflection_mip_blur_count() >= 1,
        "multi-mip roughness blur downsample chain must execute"
    );
    let mirror_center_off = region_avg_rgb(&mirror_off, 52, 52, 76, 76);
    let mirror_center_on = region_avg_rgb(&mirror_on, 52, 52, 76, 76);
    assert!(
        mirror_center_on[0] > mirror_center_off[0] + 25.0,
        "tilted 45-deg arbitrary-plane planar reflection must visibly reflect the overhead red cube onto the center of the angled mirror (off={mirror_center_off:?}, on={mirror_center_on:?})"
    );

    // 5. Half-Res DoF with Depth-Aware Bilateral Upsample
    let mut dof_cam = OrbitCamera::new();
    dof_cam.target = Vec3::new(0.0, 2.85, 0.0);
    dof_cam.distance = 4.2;
    dof_cam.yaw = 0.0;
    dof_cam.pitch = 0.1;
    refl_scene.environment.planar_reflection_enabled = false;
    refl_scene.post_process.dof_enabled = false;
    refl_scene.mark_modified();
    let dof_off = render_128(&mut viewport, &refl_scene, &dof_cam);

    refl_scene.post_process.dof_enabled = true;
    refl_scene.post_process.dof_half_res = true;
    refl_scene.post_process.dof_focus_distance = 1.2;
    refl_scene.post_process.dof_aperture = 0.95;
    refl_scene.mark_modified();
    let dof_half_on = render_128(&mut viewport, &refl_scene, &dof_cam);
    assert!(
        viewport.dof_half_res_render_count() >= 1,
        "half-resolution DoF gather pass must execute"
    );
    assert_ne!(
        dof_off, dof_half_on,
        "half-res DoF bilateral upsample must visibly blur out-of-focus regions"
    );

    // 6. 3D `.cube` Color Grading LUT (RB channel swap turns bright red cube distinctly blue)
    let rb_swap_cube = "\
TITLE \"RB Swap\"
LUT_3D_SIZE 2
DOMAIN_MIN 0.0 0.0 0.0
DOMAIN_MAX 1.0 1.0 1.0
0.0 0.0 0.0
0.0 0.0 1.0
0.0 1.0 0.0
0.0 1.0 1.0
1.0 0.0 0.0
1.0 0.0 1.0
1.0 1.0 0.0
1.0 1.0 1.0
";
    let lut = tessel_core::ColorGradingLut3D::parse_cube(rb_swap_cube).unwrap();
    refl_scene.post_process.dof_enabled = false;
    refl_scene.post_process.lut_intensity = 1.0;
    refl_scene.color_grading_lut = Some(std::sync::Arc::new(lut));
    refl_scene.mark_modified();

    let mut cube_cam = OrbitCamera::new();
    cube_cam.target = Vec3::new(0.0, 2.85, 0.0);
    cube_cam.distance = 2.4;
    cube_cam.yaw = 0.0;
    cube_cam.pitch = 0.1;
    let lut_rgba = render_128(&mut viewport, &refl_scene, &cube_cam);
    assert!(
        viewport.lut_3d_upload_count() >= 1,
        "3D .cube LUT texture must upload to GPU"
    );
    let center_lut = region_avg_rgb(&lut_rgba, 52, 52, 76, 76);
    assert!(
        center_lut[2] > center_lut[0] + 40.0,
        "RB-swap 3D .cube LUT must turn pure red cube distinctly blue (got RGB={center_lut:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on AR3.2 GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_ar3_3_decal_custom_tex_normal_blend_local_triplanar_live_modifiers_and_hdr_lightmap() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping AR3.3 GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    viewport.set_gpu_rebuild_budget(None);
    let cam_2d = PixelCamera2D::new();
    let render_128 = |vp: &mut ViewportRenderer, sc: &SceneState, cam: &OrbitCamera| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-ar3-3"),
        });
        vp.render(&queue, &mut enc, sc, cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("AR3.3 readback must succeed")
            .2
    };
    let region_avg_rgb = |rgba: &[u8], x0: usize, y0: usize, x1: usize, y1: usize| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut n = 0.0f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * 128 + x) * 4;
                sum[0] += f32::from(rgba[i]);
                sum[1] += f32::from(rgba[i + 1]);
                sum[2] += f32::from(rgba[i + 2]);
                n += 1.0;
            }
        }
        [sum[0] / n, sum[1] / n, sum[2] / n]
    };

    // 1. Custom Decal Texture Upload (`Command::SetDecalTexture`) + Normal-Map Blending (`DecalPass`).
    let mut decal_scene = SceneState::new();
    decal_scene.active_mode = AppMode::Poly;
    decal_scene.environment.show_grid = false;
    decal_scene.environment.show_ground_shadow = false;
    decal_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    decal_scene.environment.background_color = [0.05, 0.05, 0.07];
    decal_scene.lighting.ambient_intensity = 0.2;
    decal_scene.lighting.key_intensity = 1.4;
    decal_scene.light_azimuth = 0.55;
    decal_scene.light_elevation = 0.65;
    decal_scene.post_process.bloom_enabled = false;
    decal_scene.post_process.ssao_enabled = false;
    let mut history = tessel_core::HistoryStack::new();
    let white_slot = PaletteIndex::new(1).unwrap();
    decal_scene.palette.set(
        white_slot,
        tessel_core::PaletteEntry::matte("Wall", tessel_core::Rgba8::rgb(200, 200, 200)),
    );

    let mut wall =
        tessel_core::mesh::ops::create_primitive(tessel_core::PrimitiveKind::Cube, 1.0, white_slot);
    for v in &mut wall.vertices {
        v.x *= 3.0;
        v.y *= 3.0;
        v.z *= 0.2;
    }
    let wall_id = decal_scene.allocate_node_id();
    decal_scene.nodes.insert(
        wall_id,
        SceneNode {
            id: wall_id,
            name: "Wall".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    decal_scene.lowpoly_meshes.insert(wall_id, wall.share());

    // Bright cyan custom decal image with opaque center & transparent border.
    let mut custom_albedo_rgba = vec![0u8; 16 * 16 * 4];
    let mut normal_towards_light = vec![0u8; 16 * 16 * 4];
    let mut normal_away_light = vec![0u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            let idx = (y * 16 + x) * 4;
            let inside = (2..14).contains(&x) && (2..14).contains(&y);
            custom_albedo_rgba[idx..idx + 4].copy_from_slice(if inside {
                &[30, 230, 240, 255]
            } else {
                &[0, 0, 0, 0]
            });
            normal_towards_light[idx..idx + 4].copy_from_slice(&[245, 245, 165, 255]);
            normal_away_light[idx..idx + 4].copy_from_slice(&[10, 10, 165, 255]);
        }
    }
    history
        .execute(
            &mut decal_scene,
            tessel_core::Command::SetDecalTexture {
                texture_id: "cyan_sign".into(),
                texture: Some(MeshTexture {
                    width: 16,
                    height: 16,
                    rgba: custom_albedo_rgba,
                }),
                normal_map: Some(MeshTexture {
                    width: 16,
                    height: 16,
                    rgba: normal_towards_light,
                }),
            },
        )
        .unwrap();
    history
        .execute(
            &mut decal_scene,
            tessel_core::Command::AddDecalNode {
                name: "CustomSignDecal".into(),
                decal: tessel_core::DecalNode {
                    box_extents: [0.9, 0.9, 0.35],
                    preset: tessel_core::DecalPreset::Custom,
                    texture_id: Some("cyan_sign".into()),
                    color: [1.0, 1.0, 1.0],
                    opacity: 1.0,
                    blend_mode: tessel_core::DecalBlendMode::Alpha,
                    normal_fade: 0.1,
                    normal_strength: 1.8,
                    ..tessel_core::DecalNode::default()
                },
                transform: Transform {
                    translation: Vec3::new(0.0, 0.0, 0.12),
                    ..Transform::default()
                },
                parent: None,
            },
        )
        .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::ZERO;
    cam.distance = 3.2;
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    let decal_lit_pos = render_128(&mut viewport, &decal_scene, &cam);
    let center_pos = region_avg_rgb(&decal_lit_pos, 52, 52, 76, 76);
    assert!(
        center_pos[2] > center_pos[0] + 40.0 && center_pos[1] > center_pos[0] + 35.0,
        "custom uploaded decal texture must render distinct cyan color at center (got {center_pos:?})"
    );

    // Swap decal normal map to tilt away from the directional key light -> center luminance must shift.
    let existing_cyan = decal_scene.decal_textures.get("cyan_sign").cloned();
    history
        .execute(
            &mut decal_scene,
            tessel_core::Command::SetDecalTexture {
                texture_id: "cyan_sign".into(),
                texture: existing_cyan,
                normal_map: Some(MeshTexture {
                    width: 16,
                    height: 16,
                    rgba: normal_away_light,
                }),
            },
        )
        .unwrap();
    let decal_lit_neg = render_128(&mut viewport, &decal_scene, &cam);
    let center_neg = region_avg_rgb(&decal_lit_neg, 52, 52, 76, 76);
    let luma_pos = center_pos[0] + center_pos[1] + center_pos[2];
    let luma_neg = center_neg[0] + center_neg[1] + center_neg[2];
    assert!(
        (luma_pos - luma_neg).abs() > 15.0,
        "decal tangent-space normal-map blending must shift directional lighting response (pos={center_pos:?}, neg={center_neg:?})"
    );

    // 2. Local-Space Triplanar Mapping (`triplanar_local_space = true`): translating mesh + camera
    // identically must produce zero texture swimming (pixel-identical surface pattern).
    let mut tri_scene = SceneState::new();
    tri_scene.active_mode = AppMode::Poly;
    tri_scene.environment.show_grid = false;
    tri_scene.environment.show_ground_shadow = false;
    tri_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    tri_scene.environment.background_color = [0.04, 0.04, 0.06];
    tri_scene.post_process.bloom_enabled = false;
    tri_scene.post_process.ssao_enabled = false;
    let mut stripe_rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            let idx = (y * 16 + x) * 4;
            let stripe = (x / 4) % 2 == 0;
            stripe_rgba[idx..idx + 4].copy_from_slice(if stripe {
                &[240, 40, 40, 255]
            } else {
                &[40, 40, 240, 255]
            });
        }
    }
    let mut tri_cube =
        tessel_core::mesh::ops::create_primitive(tessel_core::PrimitiveKind::Cube, 1.0, white_slot);
    tri_cube.texture = Some(MeshTexture {
        width: 16,
        height: 16,
        rgba: stripe_rgba,
    });
    tri_cube.material.triplanar_mapping = true;
    tri_cube.material.triplanar_scale = 1.0;
    tri_cube.material.triplanar_sharpness = 6.0;
    tri_cube.material.triplanar_local_space = true;
    tri_cube.material.unlit = true;
    let tri_id = tri_scene.allocate_node_id();
    tri_scene.nodes.insert(
        tri_id,
        SceneNode {
            id: tri_id,
            name: "TriCube".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    tri_scene.lowpoly_meshes.insert(tri_id, tri_cube.share());

    let mut tri_cam_a = OrbitCamera::new();
    tri_cam_a.target = Vec3::ZERO;
    tri_cam_a.distance = 2.6;
    tri_cam_a.yaw = 0.0;
    tri_cam_a.pitch = 0.0;
    let tri_frame_a = render_128(&mut viewport, &tri_scene, &tri_cam_a);

    tri_scene
        .nodes
        .get_mut(&tri_id)
        .unwrap()
        .transform
        .translation
        .x = 1.37;
    tri_scene.mark_modified();
    let mut tri_cam_b = tri_cam_a;
    tri_cam_b.target.x = 1.37;
    let tri_frame_b = render_128(&mut viewport, &tri_scene, &tri_cam_b);

    let max_diff_local = tri_frame_a
        .iter()
        .zip(tri_frame_b.iter())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(255);
    let sum_diff_local: u64 = tri_frame_a
        .iter()
        .zip(tri_frame_b.iter())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let avg_diff_local = sum_diff_local as f64 / tri_frame_a.len().max(1) as f64;
    let strong_diff_bytes = tri_frame_a
        .iter()
        .zip(tri_frame_b.iter())
        .filter(|(a, b)| a.abs_diff(**b) > 24)
        .count();
    assert!(
        avg_diff_local < 1.0 && strong_diff_bytes == 0 && max_diff_local <= 24,
        "local-space triplanar mapping must stay locked to object coordinates with zero texture swimming (avg_diff={avg_diff_local:.4}, max_diff={max_diff_local}, strong_diff_bytes={strong_diff_bytes})"
    );

    // Contrast with world-space triplanar (`triplanar_local_space = false`) under the exact same
    // translation so the assertion proves the test catches real texture swimming.
    let mut world_tri_scene = tri_scene.clone();
    tessel_core::PolyMesh::cow_mut(world_tri_scene.lowpoly_meshes.get_mut(&tri_id).unwrap())
        .material
        .triplanar_local_space = false;
    world_tri_scene
        .nodes
        .get_mut(&tri_id)
        .unwrap()
        .transform
        .translation
        .x = 0.0;
    world_tri_scene.mark_modified();
    let world_frame_a = render_128(&mut viewport, &world_tri_scene, &tri_cam_a);
    world_tri_scene
        .nodes
        .get_mut(&tri_id)
        .unwrap()
        .transform
        .translation
        .x = 1.37;
    world_tri_scene.mark_modified();
    let world_frame_b = render_128(&mut viewport, &world_tri_scene, &tri_cam_b);
    let sum_diff_world: u64 = world_frame_a
        .iter()
        .zip(world_frame_b.iter())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let avg_diff_world = sum_diff_world as f64 / world_frame_a.len().max(1) as f64;
    assert!(
        avg_diff_world > 10.0 && avg_diff_local * 20.0 < avg_diff_world,
        "world-space triplanar mapping must visibly swim while local-space stays locked (avg_local={avg_diff_local:.4}, avg_world={avg_diff_world:.4})"
    );

    // 3. Live Non-Destructive Modifier Stack Preview (`MeshModifier::Mirror` before `ApplyMeshModifiers`).
    let mut mod_scene = SceneState::new();
    mod_scene.active_mode = AppMode::Poly;
    mod_scene.environment.show_grid = false;
    mod_scene.environment.show_ground_shadow = false;
    mod_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    mod_scene.environment.background_color = [0.02, 0.02, 0.03];
    mod_scene.post_process.bloom_enabled = false;
    mod_scene.post_process.ssao_enabled = false;
    mod_scene.palette.set(
        white_slot,
        tessel_core::PaletteEntry::matte("White", tessel_core::Rgba8::rgb(235, 235, 235)),
    );
    let mut mod_history = tessel_core::HistoryStack::new();
    let mut right_cube =
        tessel_core::mesh::ops::create_primitive(tessel_core::PrimitiveKind::Cube, 0.6, white_slot);
    for v in &mut right_cube.vertices {
        v.x += 1.0;
    }
    right_cube.material.unlit = true;
    let base_face_count = right_cube.faces.len();
    let mod_id = mod_scene.allocate_node_id();
    mod_scene.nodes.insert(
        mod_id,
        SceneNode {
            id: mod_id,
            name: "HalfModel".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    mod_scene.lowpoly_meshes.insert(mod_id, right_cube.share());

    let mut mod_cam = OrbitCamera::new();
    mod_cam.target = Vec3::ZERO;
    mod_cam.distance = 4.2;
    mod_cam.yaw = 0.0;
    mod_cam.pitch = 0.0;
    let before_mod = render_128(&mut viewport, &mod_scene, &mod_cam);
    let left_before = region_avg_rgb(&before_mod, 18, 52, 46, 76);

    mod_history
        .execute(
            &mut mod_scene,
            tessel_core::Command::AddMeshModifier {
                node_id: mod_id,
                modifier: tessel_core::MeshModifier::Mirror {
                    axis: 0,
                    enabled: true,
                },
            },
        )
        .unwrap();
    assert_eq!(
        mod_scene.lowpoly_meshes[&mod_id].faces.len(),
        base_face_count
    );
    let after_mod = render_128(&mut viewport, &mod_scene, &mod_cam);
    let left_after = region_avg_rgb(&after_mod, 18, 52, 46, 76);
    assert!(
        left_after[0] > left_before[0] + 40.0,
        "live non-destructive Mirror modifier must render mirrored left-half geometry before ApplyMeshModifiers (before={left_before:?}, after={left_after:?})"
    );

    // 4. HDR RGBM -> `Rgba16Float` Lightmap preserving irradiance > 1.0 without LDR clamping.
    let mut lm_scene = SceneState::new();
    lm_scene.active_mode = AppMode::Poly;
    lm_scene.environment.show_grid = false;
    lm_scene.environment.show_ground_shadow = false;
    lm_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    lm_scene.environment.background_color = [0.02, 0.02, 0.03];
    lm_scene.post_process.bloom_enabled = false;
    lm_scene.post_process.ssao_enabled = false;
    let mid_grey = PaletteIndex::new(2).unwrap();
    lm_scene.palette.set(
        mid_grey,
        tessel_core::PaletteEntry::matte("MidGrey", tessel_core::Rgba8::rgb(110, 110, 110)),
    );

    let mut lm_cube =
        tessel_core::mesh::ops::create_primitive(tessel_core::PrimitiveKind::Cube, 1.2, mid_grey);
    lm_cube.material.unlit = true;
    lm_cube.material.lightmap_intensity = 1.0;
    lm_cube.lightmap = Some(MeshTexture {
        width: 4,
        height: 4,
        rgba: vec![255u8; 4 * 4 * 4],
    });
    lm_cube.material.lightmap_hdr_range = 0.0;
    let lm_id = lm_scene.allocate_node_id();
    lm_scene.nodes.insert(
        lm_id,
        SceneNode {
            id: lm_id,
            name: "LightmapCube".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    lm_scene.lowpoly_meshes.insert(lm_id, lm_cube.share());

    let mut lm_cam = OrbitCamera::new();
    lm_cam.target = Vec3::ZERO;
    lm_cam.distance = 2.8;
    lm_cam.yaw = 0.0;
    lm_cam.pitch = 0.0;
    let ldr_lm_frame = render_128(&mut viewport, &lm_scene, &lm_cam);
    let ldr_center = region_avg_rgb(&ldr_lm_frame, 52, 52, 76, 76);

    let hdr_px = tessel_core::encode_rgbm_hdr(Vec3::splat(4.5), 8.0);
    let mut hdr_rgba = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        hdr_rgba.extend_from_slice(&hdr_px);
    }
    let lm_mut = PolyMesh::cow_mut(lm_scene.lowpoly_meshes.get_mut(&lm_id).unwrap());
    lm_mut.lightmap = Some(MeshTexture {
        width: 4,
        height: 4,
        rgba: hdr_rgba,
    });
    lm_mut.material.lightmap_hdr_range = 8.0;
    lm_mut.mark_dirty();
    lm_scene.mark_modified();
    let hdr_lm_frame = render_128(&mut viewport, &lm_scene, &lm_cam);
    let hdr_center = region_avg_rgb(&hdr_lm_frame, 52, 52, 76, 76);
    assert!(
        hdr_center[0] > ldr_center[0] + 40.0,
        "HDR RGBM Rgba16Float lightmap (4.5x radiance) must render significantly brighter than 1.0-clamped LDR lightmap (ldr={ldr_center:?}, hdr={hdr_center:?})"
    );

    // 5. AR4.2 Per-instance GPU `InstanceRaw::inst_color_tint` via `SceneState::mesh_instance_tints`.
    let mut tint_scene = SceneState::new();
    tint_scene.active_mode = AppMode::Poly;
    tint_scene.environment.show_grid = false;
    tint_scene.environment.show_ground_shadow = false;
    tint_scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    tint_scene.environment.background_color = [0.02, 0.02, 0.03];
    tint_scene.post_process.bloom_enabled = false;
    tint_scene.post_process.ssao_enabled = false;
    tint_scene.palette.set(
        white_slot,
        tessel_core::PaletteEntry::matte("White", tessel_core::Rgba8::rgb(235, 235, 235)),
    );
    let mut inst_cube =
        tessel_core::mesh::ops::create_primitive(tessel_core::PrimitiveKind::Cube, 0.7, white_slot);
    inst_cube.material.unlit = true;
    let inst_id = tint_scene.allocate_node_id();
    tint_scene.nodes.insert(
        inst_id,
        SceneNode {
            id: inst_id,
            name: "MasterCube".into(),
            kind: NodeKind::PolyMesh,
            visible: true,
            parent: None,
            transform: Transform {
                translation: Vec3::new(-1.1, 0.0, 0.0),
                ..Transform::default()
            },
        },
    );
    tint_scene.lowpoly_meshes.insert(inst_id, inst_cube.share());
    tint_scene.mesh_instances.insert(
        inst_id,
        vec![Transform {
            translation: Vec3::new(2.2, 0.0, 0.0),
            ..Transform::default()
        }],
    );
    tint_scene
        .mesh_instance_tints
        .insert(inst_id, vec![[0.15, 0.95, 0.2, 1.0]]);
    tint_scene.mark_modified();

    let mut tint_cam = OrbitCamera::new();
    tint_cam.target = Vec3::ZERO;
    tint_cam.distance = 4.2;
    tint_cam.yaw = 0.0;
    tint_cam.pitch = 0.0;
    let tint_frame = render_128(&mut viewport, &tint_scene, &tint_cam);
    let left_master = region_avg_rgb(&tint_frame, 28, 56, 46, 72);
    let right_inst = region_avg_rgb(&tint_frame, 82, 56, 100, 72);
    assert!(
        (left_master[0] - left_master[1]).abs() < 12.0
            && (left_master[1] - left_master[2]).abs() < 12.0,
        "master cube should remain neutral grey without tint (got {left_master:?})"
    );
    assert!(
        right_inst[1] > right_inst[0] + 30.0 && right_inst[1] > right_inst[2] + 25.0,
        "per-instance inst_color_tint must render green-tinted scattered instance in 1 GPU draw call (got {right_inst:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on AR3.3/AR4.2 GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_pv4_voxel_character_view_renderer_proxy() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();
    history
        .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Voxel))
        .unwrap();

    // Populate a small voxel floor slab so Voxel View Renderer renders real voxel geometry
    // alongside the VoxelCharacter walkthrough proxy.
    history
        .execute(
            &mut scene,
            tessel_core::Command::CreateVoxelVolume {
                name: "PV4Floor".into(),
            },
        )
        .unwrap();
    let vox_id = scene.active_voxel_node().unwrap();
    let mut edits = Vec::new();
    for x in -2..=2 {
        for z in -2..=2 {
            edits.push(tessel_core::VoxelEdit {
                coord: tessel_core::VoxelCoord::new(x, 0, z),
                color: Some(tessel_core::PaletteIndex::new(1).unwrap()),
            });
        }
    }
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetVoxels {
                node_id: vox_id,
                edits,
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            tessel_core::Command::SetViewRenderer {
                active: true,
                helper: Some(tessel_core::ViewRendererHelper::SpawnCharacterHelper),
            },
        )
        .unwrap();

    // Frame 1: grounded walking VoxelCharacter proxy.
    viewport.set_walkthrough_capsule(Some(tessel_render::WalkthroughCapsuleOverlay {
        feet_position: [0.0, 1.0, 0.5],
        height: 1.75,
        radius: 0.30,
        yaw: 0.35,
        grounded: true,
        blocked_by_wall: false,
        visual: tessel_render::WalkthroughHelperVisual::VoxelCharacter,
        walk_phase: std::f32::consts::FRAC_PI_2,
        walk_blend: 1.0,
    }));
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 1.6, 0.5);
    cam.distance = 4.2;
    let cam_2d = PixelCamera2D::new();

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-pv4-voxel-character-grounded"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: false,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc.finish()));

    let (w, h, rgba) = viewport
        .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
        .expect("PV4 VoxelCharacter View Renderer readback must succeed");
    assert_eq!((w, h), (128, 128));
    assert_eq!(rgba.len(), 128 * 128 * 4);
    let first_px = &rgba[0..4];
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .any(|px| px.as_slice() != first_px),
        "PV4 VoxelCharacter View Renderer frame must contain visible scene content"
    );
    assert!(
        viewport.structural_clay_draw_count() > 0,
        "VoxelCharacter Spawn Character Helper must issue structural_clay.wgsl draw calls"
    );

    // Frame 2: airborne + wall-blocked VoxelCharacter status tint path.
    viewport.set_walkthrough_capsule(Some(tessel_render::WalkthroughCapsuleOverlay {
        feet_position: [0.0, 1.35, 0.5],
        height: 1.75,
        radius: 0.30,
        yaw: 0.35,
        grounded: false,
        blocked_by_wall: true,
        visual: tessel_render::WalkthroughHelperVisual::VoxelCharacter,
        walk_phase: 0.0,
        walk_blend: 0.0,
    }));
    viewport.sync_scene_with_draft(&device, &queue, &scene, None, None, false);
    let mut enc2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-smoke-pv4-voxel-character-blocked"),
    });
    viewport.render_with_options(
        &queue,
        &mut enc2,
        &scene,
        &cam,
        &cam_2d,
        1.0,
        tessel_render::ViewportRenderOptions {
            render_preview: true,
            draft_mode: false,
        },
        scene.light_azimuth,
        scene.light_elevation,
    );
    queue.submit(Some(enc2.finish()));
    assert!(
        viewport.structural_clay_draw_count() > 0,
        "airborne/blocked VoxelCharacter must continue issuing structural_clay.wgsl draw calls"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on PV4 VoxelCharacter GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_issue_35_glass_depth_rejection_thin_walled_multi_layer_and_fresnel() {
    use tessel_core::PrimitiveKind;
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 128, 128);
    let cam_2d = PixelCamera2D::new();

    let render_rgba = |vp: &mut ViewportRenderer, scene: &SceneState, cam: &OrbitCamera| {
        vp.sync_scene_with_draft(&device, &queue, scene, None, None, false);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-smoke-issue-35-glass"),
        });
        vp.render_with_options(
            &queue,
            &mut enc,
            scene,
            cam,
            &cam_2d,
            1.0,
            tessel_render::ViewportRenderOptions {
                render_preview: true,
                draft_mode: false,
            },
            scene.light_azimuth,
            scene.light_elevation,
        );
        queue.submit(Some(enc.finish()));
        let (_w, _h, rgba) = vp
            .capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .expect("Issue #35 glass readback must succeed");
        rgba
    };
    let sample_patch = |rgba: &[u8], cx: u32, cy: u32, half: u32| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in cy.saturating_sub(half)..=(cy + half).min(127) {
            for x in cx.saturating_sub(half)..=(cx + half).min(127) {
                let off = ((y * 128 + x) * 4) as usize;
                sum[0] += f32::from(rgba[off]);
                sum[1] += f32::from(rgba[off + 1]);
                sum[2] += f32::from(rgba[off + 2]);
                count += 1.0;
            }
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };

    // 1. Depth rejection: foreground bright magenta pillar standing in front of & beside a thick
    // curved/volumetric glass mesh over a deep blue background must NOT bleed magenta onto glass.
    {
        let mut scene = SceneState::new();
        scene.shading_mode = ViewportShadingMode::Pbr;
        scene.environment.show_grid = false;
        scene.environment.show_ground_shadow = false;
        scene.post_process.aces_enabled = false;
        scene.post_process.bloom_enabled = false;
        scene.post_process.ssao_enabled = false;
        let blue_idx = PaletteIndex::new(10).unwrap();
        let magenta_idx = PaletteIndex::new(11).unwrap();
        let glass_idx = PaletteIndex::new(12).unwrap();
        scene.palette.set(
            blue_idx,
            tessel_core::PaletteEntry::matte("DeepBlue", tessel_core::Rgba8::rgb(20, 45, 190)),
        );
        scene.palette.set(
            magenta_idx,
            tessel_core::PaletteEntry {
                emissive: 4.0,
                ..tessel_core::PaletteEntry::matte(
                    "FgPillar",
                    tessel_core::Rgba8::rgb(255, 10, 220),
                )
            },
        );
        scene.palette.set(
            glass_idx,
            tessel_core::PaletteEntry::matte("ClearGlass", tessel_core::Rgba8::rgb(230, 240, 250)),
        );

        // Background wall at z = -3.0
        tessel_core::Command::CreatePrimitiveMesh {
            name: "BgWall".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: blue_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let bg_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: bg_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, -3.0),
                scale: Vec3::new(10.0, 8.0, 0.2),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        // Volumetric glass sphere at z = 0.0 (curved normals create strong screen-space refraction offset)
        tessel_core::Command::CreatePrimitiveMesh {
            name: "VolGlass".into(),
            kind: PrimitiveKind::Sphere,
            size: 2.0,
            material: glass_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let glass_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: glass_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
        tessel_core::Command::SetMeshMaterial {
            node_id: glass_id,
            material: tessel_core::MeshMaterial {
                transmission: 0.90,
                ior: 1.85,
                roughness: 0.06,
                thin_walled: false,
                ..tessel_core::MeshMaterial::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        // Foreground bright magenta pillar right in front of the left side of the glass (z = +1.4, x = -0.55)
        tessel_core::Command::CreatePrimitiveMesh {
            name: "FgPillar".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: magenta_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let pillar_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: pillar_id,
            transform: Transform {
                translation: Vec3::new(-0.55, 0.0, 1.4),
                scale: Vec3::new(0.35, 4.0, 0.35),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        let mut cam = OrbitCamera::new();
        cam.target = Vec3::new(0.0, 0.0, 0.0);
        cam.distance = 3.5;
        cam.yaw = 0.0;
        cam.pitch = 0.0;

        let rgba = render_rgba(&mut viewport, &scene, &cam);
        // Sample glass pixels immediately to the right of the foreground pillar (near center-left x=56..62, y=64).
        // Without depth rejection, negative-X sphere normals refract left into the bright magenta pillar (R>>G).
        // With depth rejection, those glass pixels stay blue-tinted (B > R) with zero magenta halo!
        let adj_glass = sample_patch(&rgba, 58, 64, 2);
        assert!(
            adj_glass[2] > adj_glass[0],
            "depth rejection must prevent foreground magenta pillar from bleeding onto adjacent glass (got RGB={adj_glass:?})"
        );
    }

    // 2 & 3. Glass-behind-glass visibility (tested for BOTH thin_walled AND volumetric 2-layer grab-pass).
    for thin_walled in [true, false] {
        let mut scene = SceneState::new();
        scene.shading_mode = ViewportShadingMode::Pbr;
        scene.environment.show_grid = false;
        scene.environment.show_ground_shadow = false;
        scene.post_process.aces_enabled = false;
        scene.post_process.bloom_enabled = false;
        scene.post_process.ssao_enabled = false;
        let bg_idx = PaletteIndex::new(10).unwrap();
        let front_idx = PaletteIndex::new(11).unwrap();
        let rear_idx = PaletteIndex::new(12).unwrap();
        scene.palette.set(
            bg_idx,
            tessel_core::PaletteEntry::matte("NeutralBg", tessel_core::Rgba8::rgb(210, 210, 210)),
        );
        scene.palette.set(
            front_idx,
            tessel_core::PaletteEntry::matte("FrontGlass", tessel_core::Rgba8::rgb(235, 240, 245)),
        );
        scene.palette.set(
            rear_idx,
            tessel_core::PaletteEntry {
                emissive: 1.5,
                ..tessel_core::PaletteEntry::matte(
                    "RearOrangeGlass",
                    tessel_core::Rgba8::rgb(255, 90, 20),
                )
            },
        );

        tessel_core::Command::CreatePrimitiveMesh {
            name: "Bg".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: bg_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let bg_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: bg_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, -4.0),
                scale: Vec3::new(10.0, 8.0, 0.2),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        // Front pane at z = 0.0
        tessel_core::Command::CreatePrimitiveMesh {
            name: "FrontPane".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: front_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let front_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: front_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, 0.0),
                scale: Vec3::new(3.0, 3.0, 0.08),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
        tessel_core::Command::SetMeshMaterial {
            node_id: front_id,
            material: tessel_core::MeshMaterial {
                transmission: 0.85,
                ior: 1.52,
                roughness: 0.06,
                thin_walled,
                ..tessel_core::MeshMaterial::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        let mut cam = OrbitCamera::new();
        cam.target = Vec3::new(0.0, 0.0, 0.0);
        cam.distance = 3.0;
        cam.yaw = 0.0;
        cam.pitch = 0.0;

        let rgba_front_only = render_rgba(&mut viewport, &scene, &cam);
        let center_front_only = sample_patch(&rgba_front_only, 64, 64, 4);

        // Add rear glass pane at z = -1.6 behind FrontPane
        tessel_core::Command::CreatePrimitiveMesh {
            name: "RearPane".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: rear_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let rear_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: rear_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, -1.6),
                scale: Vec3::new(2.5, 2.5, 0.08),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
        tessel_core::Command::SetMeshMaterial {
            node_id: rear_id,
            material: tessel_core::MeshMaterial {
                transmission: 0.55,
                ior: 1.52,
                roughness: 0.12,
                emissive: [1.0, 0.35, 0.08],
                emissive_intensity: 1.5,
                thin_walled,
                ..tessel_core::MeshMaterial::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        let rgba_two_panes = render_rgba(&mut viewport, &scene, &cam);
        let center_two_panes = sample_patch(&rgba_two_panes, 64, 64, 4);

        let red_delta = center_two_panes[0] - center_front_only[0];
        let warm_shift = (center_two_panes[0] - center_two_panes[2])
            - (center_front_only[0] - center_front_only[2]);
        assert!(
            red_delta > 15.0 || warm_shift > 20.0,
            "glass-behind-glass (thin_walled={thin_walled}) must remain visible behind front pane (front_only={center_front_only:?}, two_panes={center_two_panes:?})"
        );
    }

    // 4. Grazing-angle Schlick Fresnel clarity on clear (roughness=0.06) and frosted (roughness=0.28) glass.
    for (label, roughness, transmission) in [("clear_smoked", 0.06, 0.88), ("frosted", 0.28, 0.24)]
    {
        let mut scene = SceneState::new();
        scene.shading_mode = ViewportShadingMode::Pbr;
        scene.environment.show_grid = false;
        scene.environment.show_ground_shadow = false;
        scene.post_process.aces_enabled = false;
        scene.post_process.bloom_enabled = false;
        scene.post_process.ssao_enabled = false;
        let dark_bg = PaletteIndex::new(10).unwrap();
        let smoked_idx = PaletteIndex::new(11).unwrap();
        scene.palette.set(
            dark_bg,
            tessel_core::PaletteEntry::matte("DarkRoom", tessel_core::Rgba8::rgb(12, 14, 18)),
        );
        scene.palette.set(
            smoked_idx,
            tessel_core::PaletteEntry::matte("SmokedGlass", tessel_core::Rgba8::rgb(28, 32, 38)),
        );

        // Dark backdrop behind the glass pane so reflection readability stands out clearly
        tessel_core::Command::CreatePrimitiveMesh {
            name: "Backdrop".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: dark_bg,
        }
        .apply(&mut scene)
        .unwrap();
        let bd_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: bd_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, -3.0),
                scale: Vec3::new(20.0, 12.0, 0.2),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        tessel_core::Command::CreatePrimitiveMesh {
            name: "ArchPane".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: smoked_idx,
        }
        .apply(&mut scene)
        .unwrap();
        let pane_id = scene.selected_node.unwrap();
        tessel_core::Command::SetNodeTransform {
            node_id: pane_id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, 0.0),
                scale: Vec3::new(4.0, 3.0, 0.08),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
        tessel_core::Command::SetMeshMaterial {
            node_id: pane_id,
            material: tessel_core::MeshMaterial {
                transmission,
                ior: 1.52,
                roughness,
                thin_walled: true,
                ..tessel_core::MeshMaterial::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        let mut cam_normal = OrbitCamera::new();
        cam_normal.target = Vec3::new(0.0, 0.0, 0.0);
        cam_normal.distance = 2.6;
        cam_normal.yaw = 0.0;
        cam_normal.pitch = 0.0;
        let normal_rgb = sample_patch(&render_rgba(&mut viewport, &scene, &cam_normal), 64, 64, 4);
        let normal_luma = 0.2126 * normal_rgb[0] + 0.7152 * normal_rgb[1] + 0.0722 * normal_rgb[2];

        let mut cam_grazing = OrbitCamera::new();
        cam_grazing.target = Vec3::new(0.0, 0.0, 0.0);
        cam_grazing.distance = 2.6;
        cam_grazing.yaw = 76.0_f32.to_radians();
        cam_grazing.pitch = 0.0;
        let grazing_rgb =
            sample_patch(&render_rgba(&mut viewport, &scene, &cam_grazing), 64, 64, 4);
        let grazing_luma =
            0.2126 * grazing_rgb[0] + 0.7152 * grazing_rgb[1] + 0.0722 * grazing_rgb[2];

        assert!(
            grazing_luma > normal_luma + 15.0,
            "{label} architectural glass must exhibit crisp grazing-angle Fresnel reflection (normal_luma={normal_luma:.1}, grazing_luma={grazing_luma:.1})"
        );
    }

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on Issue #35 glass GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_ts4_group_palette_namespacing_and_studio_scenario_rendering() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_color = [0.05, 0.05, 0.05];
    scene.studio_workspace = true;
    scene.studio_render_config.structural_clay_only = false;

    let main_l = tessel_core::GroupPath::studio_group("left_zone").unwrap();
    let child_l = main_l.join("cube").unwrap();
    let main_r = tessel_core::GroupPath::studio_group("right_zone").unwrap();
    let child_r = main_r.join("cube").unwrap();
    for (gp, name) in [
        (&main_l, "Left"),
        (&child_l, "LeftCube"),
        (&main_r, "Right"),
        (&child_r, "RightCube"),
    ] {
        tessel_core::Command::CreateStudioGroup {
            group_path: gp.clone(),
            name: name.into(),
            type_file: tessel_core::GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
    }

    // Both cubes use PaletteIndex(1), but MainGroup `left_zone` maps slot 1 -> Red and `right_zone` maps slot 1 -> Blue!
    let slot1 = PaletteIndex::new(1).unwrap();
    tessel_core::Command::SetGroupPaletteEntry {
        group_path: main_l.clone(),
        index: slot1,
        entry: Some(tessel_core::PaletteEntry::matte(
            "PureRed",
            tessel_core::Rgba8::rgb(245, 20, 20),
        )),
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::SetGroupPaletteEntry {
        group_path: main_r.clone(),
        index: slot1,
        entry: Some(tessel_core::PaletteEntry::matte(
            "PureBlue",
            tessel_core::Rgba8::rgb(20, 40, 245),
        )),
    }
    .apply(&mut scene)
    .unwrap();

    tessel_core::Command::CreateInStudioChildGroup {
        child_group_path: child_l,
        parent_node: None,
        command: Box::new(tessel_core::Command::CreatePrimitiveMesh {
            name: "RedCube".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.4,
            material: slot1,
        }),
    }
    .apply(&mut scene)
    .unwrap();
    let red_id = scene.selected_node.unwrap();
    tessel_core::Command::SetNodeTransform {
        node_id: red_id,
        transform: Transform {
            translation: Vec3::new(-1.1, 0.0, 0.0),
            ..Transform::default()
        },
    }
    .apply(&mut scene)
    .unwrap();

    tessel_core::Command::CreateInStudioChildGroup {
        child_group_path: child_r,
        parent_node: None,
        command: Box::new(tessel_core::Command::CreatePrimitiveMesh {
            name: "BlueCube".into(),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 1.4,
            material: slot1,
        }),
    }
    .apply(&mut scene)
    .unwrap();
    let blue_id = scene.selected_node.unwrap();
    tessel_core::Command::SetNodeTransform {
        node_id: blue_id,
        transform: Transform {
            translation: Vec3::new(1.1, 0.0, 0.0),
            ..Transform::default()
        },
    }
    .apply(&mut scene)
    .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::ZERO;
    cam.distance = 5.0;
    cam.yaw = 0.0;
    cam.pitch = 0.1;
    let cam_2d = PixelCamera2D::default();

    let render = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ts4-smoke"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, false);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .unwrap()
            .2
    };

    let base_rgba = render(&mut viewport, &scene);
    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 3] {
        let i = (y * 64 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    let left_px = px(&base_rgba, 18, 32);
    let right_px = px(&base_rgba, 46, 32);
    assert!(
        left_px[0] > left_px[2] + 40,
        "left MainGroup cube must render red via its namespaced slot 1, got {left_px:?}"
    );
    assert!(
        right_px[2] > right_px[0] + 40,
        "right MainGroup cube must render blue via its namespaced slot 1, got {right_px:?}"
    );

    // Activate non-destructive Studio Scenario hiding `right_zone` -> blue cube disappears while red stays!
    let mut hide_right = tessel_core::StudioScenario::new("HideRight");
    hide_right.group_visibility.insert(main_r, false);
    tessel_core::Command::UpsertStudioScenario(Box::new(hide_right))
        .apply(&mut scene)
        .unwrap();
    tessel_core::Command::SetActiveStudioScenario(Some("HideRight".into()))
        .apply(&mut scene)
        .unwrap();
    let sc_rgba = render(&mut viewport, &scene);
    let right_hidden_px = px(&sc_rgba, 46, 32);
    assert!(
        right_hidden_px[2] < right_px[2].saturating_sub(30),
        "StudioScenario group_visibility=false must hide right MainGroup non-destructively (before={right_px:?}, after={right_hidden_px:?})"
    );
    assert!(scene.nodes[&blue_id].visible);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on TS4 GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_ts5_scoped_multi_rig_gpu_skinning_isolation() {
    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping TS5 GPU smoke test: no compatible GPU or software adapter available");
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.environment.background_mode = tessel_core::ViewportBackgroundMode::Solid;
    scene.environment.background_color = [0.02, 0.02, 0.03];
    scene.post_process.bloom_enabled = false;
    scene.post_process.ssao_enabled = false;

    let main_a = tessel_core::GroupPath::studio_group("rig_left").unwrap();
    let child_a = main_a.join("mesh").unwrap();
    let main_b = tessel_core::GroupPath::studio_group("rig_right").unwrap();
    let child_b = main_b.join("mesh").unwrap();

    tessel_core::Command::SetStudioWorkspace(true)
        .apply(&mut scene)
        .unwrap();
    for (gp, label, x) in [
        (&main_a, "RigLeft", -1.4_f32),
        (&child_a, "MeshL", 0.0),
        (&main_b, "RigRight", 1.4_f32),
        (&child_b, "MeshR", 0.0),
    ] {
        tessel_core::Command::CreateStudioGroup {
            group_path: gp.clone(),
            name: label.into(),
            type_file: tessel_core::GroupTypeFile::LowPoly,
            transform: Transform {
                translation: Vec3::new(x, 0.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
    }
    let red_slot = PaletteIndex::new(1).unwrap();
    let blue_slot = PaletteIndex::new(2).unwrap();
    scene.palette.set(
        red_slot,
        tessel_core::PaletteEntry::matte("LeftRed", tessel_core::Rgba8::rgb(240, 30, 30)),
    );
    scene.palette.set(
        blue_slot,
        tessel_core::PaletteEntry::matte("RightBlue", tessel_core::Rgba8::rgb(30, 60, 240)),
    );

    for (child, name, slot) in [
        (&child_a, "CubeA", red_slot),
        (&child_b, "CubeB", blue_slot),
    ] {
        tessel_core::Command::CreateInStudioChildGroup {
            child_group_path: child.clone(),
            parent_node: None,
            command: Box::new(tessel_core::Command::CreatePrimitiveMesh {
                name: name.into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: slot,
            }),
        }
        .apply(&mut scene)
        .unwrap();
    }

    let mut rig_a = tessel_core::CharacterRig::biped_template();
    for b in &mut rig_a.bones {
        if b.parent.is_none() {
            b.rest_local.translation = Vec3::new(-1.4, 0.0, 0.0);
            b.pose_local.translation = b.rest_local.translation;
        }
    }
    let mut rig_b = tessel_core::CharacterRig::biped_template();
    for b in &mut rig_b.bones {
        if b.parent.is_none() {
            b.rest_local.translation = Vec3::new(1.4, 0.0, 0.0);
            b.pose_local.translation = b.rest_local.translation;
        }
    }
    tessel_core::Command::UpsertScopedRig {
        rig_id: "rig_a".into(),
        group_path: main_a,
        rig: Box::new(rig_a),
    }
    .apply(&mut scene)
    .unwrap();
    tessel_core::Command::UpsertScopedRig {
        rig_id: "rig_b".into(),
        group_path: main_b,
        rig: Box::new(rig_b),
    }
    .apply(&mut scene)
    .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.5, 0.0);
    cam.distance = 5.5;
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    let cam_2d = PixelCamera2D::default();

    let render = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ts5-smoke"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .unwrap()
            .2
    };

    let base_rgba = render(&mut viewport, &scene);
    let rest_uploads_0 = viewport.gpu_skinning_rest_upload_count();
    let dispatches_0 = viewport.gpu_skinning_dispatch_count();
    assert!(
        rest_uploads_0 >= 2,
        "both scoped-rig cubes must upload rest skin buffers"
    );
    assert!(
        dispatches_0 >= 2,
        "both scoped-rig cubes must dispatch GPU compute skinning"
    );

    // Shift ONLY rig_a root bone upward out of frame via pose_local; rig_b must stay put!
    scene.scoped_rigs.get_mut("rig_a").unwrap().rig.bones[0]
        .pose_local
        .translation += Vec3::new(0.0, 12.0, 0.0);
    scene.mark_modified();
    let moved_rgba = render(&mut viewport, &scene);
    assert!(
        viewport.gpu_skinning_dispatch_count() > dispatches_0,
        "moving rig_a must re-dispatch GPU compute skinning"
    );
    assert_eq!(
        viewport.gpu_skinning_rest_upload_count(),
        rest_uploads_0,
        "pose change must NOT re-upload rest-pose vertices"
    );

    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 3] {
        let i = (y * 64 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    let left_before = px(&base_rgba, 16, 32);
    let left_after = px(&moved_rgba, 16, 32);
    let right_before = px(&base_rgba, 48, 32);
    let right_after = px(&moved_rgba, 48, 32);

    assert!(
        left_before[0] > left_before[2] + 40,
        "left scoped-rig cube must render red before pose, got {left_before:?}"
    );
    assert!(
        left_after[0] + 30 < left_before[0],
        "moving rig_a must deform/move left cube out of view (before={left_before:?}, after={left_after:?})"
    );
    assert_eq!(
        right_before, right_after,
        "moving rig_a must NOT affect isolated rig_b pixels (before={right_before:?}, after={right_after:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on TS5 GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_ts6_group_streaming_proxy_bbox_and_unloaded_states() {
    use tessel_core::{Command, GroupLoadState, GroupPath, GroupTypeFile};

    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    viewport.set_show_gizmo(false);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.background_color = [0.02, 0.02, 0.03];
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.post_process.bloom_enabled = false;
    scene.post_process.ssao_enabled = false;
    Command::SetStudioWorkspace(true).apply(&mut scene).unwrap();

    let red_idx = PaletteIndex::new(50).unwrap();
    let blue_idx = PaletteIndex::new(51).unwrap();
    let mut red =
        tessel_core::PaletteEntry::matte("StreamRed", tessel_core::Rgba8::rgb(245, 30, 30));
    red.emissive = 2.0;
    let mut blue =
        tessel_core::PaletteEntry::matte("StreamBlue", tessel_core::Rgba8::rgb(30, 60, 245));
    blue.emissive = 2.0;
    scene.palette.set(red_idx, red);
    scene.palette.set(blue_idx, blue);

    let main_l = GroupPath::studio_group("left_zone").unwrap();
    let child_l = main_l.join("block").unwrap();
    let main_r = GroupPath::studio_group("right_zone").unwrap();
    let child_r = main_r.join("block").unwrap();

    for (mgp, cgp, mname, cname, x_off, pal) in [
        (&main_l, &child_l, "LeftZone", "LeftBlock", -1.4f32, red_idx),
        (
            &main_r,
            &child_r,
            "RightZone",
            "RightBlock",
            1.4f32,
            blue_idx,
        ),
    ] {
        Command::CreateStudioGroup {
            group_path: mgp.clone(),
            name: mname.into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateStudioGroup {
            group_path: cgp.clone(),
            name: cname.into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateInStudioChildGroup {
            child_group_path: cgp.clone(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                name: format!("{mname}Cube"),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.2,
                material: pal,
            }),
        }
        .apply(&mut scene)
        .unwrap();
        let cid = scene.selected_node.unwrap();
        Command::SetNodeTransform {
            node_id: cid,
            transform: Transform {
                translation: Vec3::new(x_off, 0.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
        let _ = scene.recompute_render_ref_bounds(cgp);
        let _ = scene.recompute_render_ref_bounds(mgp);
    }
    scene.selected_node = None;

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 0.6, 0.0);
    cam.distance = 5.2;
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    let cam_2d = PixelCamera2D::default();

    let render = |vp: &mut ViewportRenderer, sc: &SceneState, preview: bool| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ts6-smoke"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, preview);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .unwrap()
            .2
    };
    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 3] {
        let i = (y * 64 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2]]
    };

    // 1. Both groups Loaded: 2 GPU arenas resident, left=red, right=blue.
    let loaded_rgba = render(&mut viewport, &scene, true);
    assert_eq!(viewport.arena_count(), 2);
    assert!(px(&loaded_rgba, 16, 32)[0] > px(&loaded_rgba, 16, 32)[2] + 40);
    assert!(px(&loaded_rgba, 48, 32)[2] > px(&loaded_rgba, 48, 32)[0] + 40);

    // 2. Switch left_zone -> ProxyBbox: left GPU arena evicted (1 arena), proxy wireframe active!
    Command::SetGroupLoadState {
        group_path: main_l.clone(),
        load_state: GroupLoadState::ProxyBbox,
    }
    .apply(&mut scene)
    .unwrap();
    let proxy_preview_rgba = render(&mut viewport, &scene, true);
    assert_eq!(
        viewport.arena_count(),
        1,
        "ProxyBbox group must evict its heavy GPU mesh arena from VRAM"
    );
    assert!(viewport.last_culling_stats().culled_by_load_state >= 2);
    // Solid red cube is absent in preview; right blue cube remains intact.
    assert!(px(&proxy_preview_rgba, 16, 32)[0] < 40);
    assert!(px(&proxy_preview_rgba, 48, 32)[2] > px(&proxy_preview_rgba, 48, 32)[0] + 40);

    let _proxy_overlay_rgba = render(&mut viewport, &scene, false);
    let proxy_overlay_verts = viewport.overlay_vertex_count();
    assert!(
        proxy_overlay_verts >= 28,
        "ProxyBbox must emit wireframe AABB overlay lines (12 box edges + 2 top diagonals = 28+ verts), got {proxy_overlay_verts}"
    );

    // 3. Switch left_zone -> Unloaded: zero GPU arena AND proxy AABB overlay removed!
    Command::SetGroupLoadState {
        group_path: main_l,
        load_state: GroupLoadState::Unloaded,
    }
    .apply(&mut scene)
    .unwrap();
    let unloaded_rgba = render(&mut viewport, &scene, false);
    assert_eq!(viewport.arena_count(), 1);
    assert!(
        viewport.overlay_vertex_count() + 28 <= proxy_overlay_verts,
        "Unloaded group must not emit ProxyBbox overlay lines (unloaded={}, proxy={})",
        viewport.overlay_vertex_count(),
        proxy_overlay_verts
    );
    assert!(px(&unloaded_rgba, 16, 32)[0] < 40);
    assert!(px(&unloaded_rgba, 48, 32)[2] > px(&unloaded_rgba, 48, 32)[0] + 40);

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on TS6 GPU smoke test: {validation_err:?}"
    );
}

#[test]
fn smoke_ts7_view_renderer_solo_group_and_section_plane_clipping() {
    use tessel_core::{Command, GroupPath, GroupTypeFile, SectionPlaneState, ViewRendererHelper};

    let Some((device, queue, _info, _gpu_guard)) = request_test_device() else {
        eprintln!("skipping GPU smoke test: no compatible GPU or software adapter available");
        return;
    };
    device.push_error_scope(wgpu::ErrorFilter::Validation);

    let mut viewport = ViewportRenderer::new(&device, 64, 64);
    viewport.set_show_gizmo(false);
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Poly;
    scene.environment.background_color = [0.02, 0.02, 0.03];
    scene.environment.show_grid = false;
    scene.environment.show_ground_shadow = false;
    scene.post_process.bloom_enabled = false;
    scene.post_process.ssao_enabled = false;
    Command::SetStudioWorkspace(true).apply(&mut scene).unwrap();

    let red_idx = PaletteIndex::new(52).unwrap();
    let blue_idx = PaletteIndex::new(53).unwrap();
    let mut red = tessel_core::PaletteEntry::matte("CutRed", tessel_core::Rgba8::rgb(245, 30, 30));
    red.emissive = 2.0;
    let mut blue =
        tessel_core::PaletteEntry::matte("CutBlue", tessel_core::Rgba8::rgb(30, 60, 245));
    blue.emissive = 2.0;
    scene.palette.set(red_idx, red);
    scene.palette.set(blue_idx, blue);

    let main_a = GroupPath::studio_group("tall_tower").unwrap();
    let child_a = main_a.join("core").unwrap();
    let main_b = GroupPath::studio_group("side_annex").unwrap();
    let child_b = main_b.join("block").unwrap();

    for (mgp, cgp, mname, cname, x_off, size, pal) in [
        (
            &main_a,
            &child_a,
            "TallTower",
            "Core",
            -1.2f32,
            2.0f32,
            red_idx,
        ),
        (
            &main_b,
            &child_b,
            "SideAnnex",
            "Block",
            1.4f32,
            1.4f32,
            blue_idx,
        ),
    ] {
        Command::CreateStudioGroup {
            group_path: mgp.clone(),
            name: mname.into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateStudioGroup {
            group_path: cgp.clone(),
            name: cname.into(),
            type_file: GroupTypeFile::LowPoly,
            transform: Transform::default(),
        }
        .apply(&mut scene)
        .unwrap();
        Command::CreateInStudioChildGroup {
            child_group_path: cgp.clone(),
            parent_node: None,
            command: Box::new(Command::CreatePrimitiveMesh {
                name: format!("{mname}Mesh"),
                kind: tessel_core::PrimitiveKind::Cube,
                size,
                material: pal,
            }),
        }
        .apply(&mut scene)
        .unwrap();
        let cid = scene.selected_node.unwrap();
        Command::SetNodeTransform {
            node_id: cid,
            transform: Transform {
                translation: Vec3::new(x_off, 0.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();
    }

    // Activate read-only View Renderer mode.
    Command::SetViewRenderer {
        active: true,
        helper: Some(ViewRendererHelper::CameraWalkNoclip),
    }
    .apply(&mut scene)
    .unwrap();

    let mut cam = OrbitCamera::new();
    cam.target = Vec3::new(0.0, 1.0, 0.0);
    cam.distance = 5.5;
    cam.yaw = 0.0;
    cam.pitch = 0.0;
    let cam_2d = PixelCamera2D::default();

    let render = |vp: &mut ViewportRenderer, sc: &SceneState| -> Vec<u8> {
        vp.sync_scene(&device, &queue, sc, None, None);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ts7-smoke"),
        });
        vp.render(&queue, &mut enc, sc, &cam, &cam_2d, 1.0, true);
        queue.submit(Some(enc.finish()));
        vp.capture_rgba_bytes_with_timeout(&device, &queue, Duration::from_secs(5))
            .unwrap()
            .2
    };
    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 3] {
        let i = (y * 64 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2]]
    };

    // 1. Baseline: both left red tower (y in [0, 2]) and right blue annex render.
    let base_rgba = render(&mut viewport, &scene);
    assert!(px(&base_rgba, 18, 22)[0] > px(&base_rgba, 18, 22)[2] + 40);
    assert!(px(&base_rgba, 18, 42)[0] > px(&base_rgba, 18, 42)[2] + 40);
    assert!(px(&base_rgba, 48, 36)[2] > px(&base_rgba, 48, 36)[0] + 40);

    // 2. Non-destructive solo_group isolates tall_tower; side_annex disappears on GPU while node.visible stays true!
    Command::SetSoloGroup(Some(main_a.clone()))
        .apply(&mut scene)
        .unwrap();
    let solo_rgba = render(&mut viewport, &scene);
    assert!(px(&solo_rgba, 18, 32)[0] > px(&solo_rgba, 18, 32)[2] + 40);
    assert!(
        px(&solo_rgba, 48, 36)[2] < 40,
        "non-solo'd blue annex must be hidden while tall_tower is solo'd"
    );
    assert!(scene.nodes.values().all(|n| n.visible));

    // 3. Real-time GPU section plane (`-y` at y=1.0) keeps y <= 1.0 (bottom red) and clips y > 1.0 (top disappears)!
    Command::SetSectionPlane(SectionPlaneState::from_axis("-y", 1.0, true).unwrap())
        .apply(&mut scene)
        .unwrap();
    let cut_rgba = render(&mut viewport, &scene);
    let top_after_cut = px(&cut_rgba, 18, 22);
    let bot_after_cut = px(&cut_rgba, 18, 42);
    assert!(
        top_after_cut[0] < 40,
        "section plane y<=1.0 must clip upper half of red tower (got {top_after_cut:?})"
    );
    assert!(
        bot_after_cut[0] > bot_after_cut[2] + 40,
        "section plane y<=1.0 must preserve lower half of red tower (got {bot_after_cut:?})"
    );

    let validation_err = pollster::block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error on TS7 GPU smoke test: {validation_err:?}"
    );
}
