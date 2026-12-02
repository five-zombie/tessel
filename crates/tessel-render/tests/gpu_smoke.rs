use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());

use glam::Vec3;
use tessel_core::{
    AppMode, Face, LowPolyMesh, MeshTexture, NodeKind, PaletteIndex, PixelCanvas, PixelCoord,
    SceneNode, SceneState, Transform, ViewportShadingMode, VoxelCoord, VoxelVolume,
};
use tessel_render::{OrbitCamera, PixelCamera2D, ViewportRenderer};

fn request_test_device() -> Option<(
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
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("tessel-render-gpu-smoke"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .ok()?;
    Some((device, queue, info, guard))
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
            kind: NodeKind::LowPolyMesh,
            visible: true,
            parent: None,
            transform: Transform::default(),
        },
    );
    let mut mesh = LowPolyMesh::new();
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
    scene.lowpoly_meshes.insert(mesh_id, mesh);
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
    scene.active_mode = AppMode::LowPoly;
    scene.shading_mode = ViewportShadingMode::NprSumie;
    scene.npr_look.msaa_samples = 4;

    let mesh_id = scene.allocate_node_id();
    scene.nodes.insert(
        mesh_id,
        SceneNode {
            id: mesh_id,
            name: "NprHead".into(),
            kind: NodeKind::LowPolyMesh,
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
    scene.lowpoly_meshes.insert(mesh_id, mesh);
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
                kind: NodeKind::LowPolyMesh,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        let mut mesh = LowPolyMesh::new();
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
        scene.lowpoly_meshes.insert(mid, mesh);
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
    scene.active_mode = AppMode::LowPoly;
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
    scene.active_mode = AppMode::LowPoly;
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
    scene.active_mode = AppMode::LowPoly;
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
