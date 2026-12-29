use std::collections::HashSet;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use tessel_core::{AppMode, EdgeId, NodeId, SceneState, SubElementMode, VoxelCoord};
use wgpu::util::DeviceExt;

use crate::camera::{
    gizmo_world_axis_len, GizmoAxis, OrbitCamera, TransformGizmoMode, GIZMO_PLANE_MAX,
    GIZMO_PLANE_MIN,
};
use crate::human_clay::WalkthroughHelperVisual;
use crate::shaders;
use crate::vertex::CameraUniform;

pub const GIZMO_AXIS_LEN: f32 = 0.85;
/// Total visible low-poly face count above which `AppMode::Poly` switches to
/// selected-only wireframe (`O5`) to keep overlay vertex buffers & overdraw bounded.
pub const LOWPOLY_SELECTED_ONLY_FACE_THRESHOLD: usize = 512;
/// Hard per-frame line-segment budget for `AppMode::Poly` wireframe overlays (`O5`).
pub const MAX_LOWPOLY_WIREFRAME_SEGMENTS: usize = 8_192;
/// Maximum unselected vertex crosshair markers drawn per frame in Edit Mode (`UX3`).
pub const MAX_EDIT_VERTEX_MARKERS: usize = 1_024;

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct OverlayVertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

/// Renders 3D line overlays: voxel hover ghost box, low-poly wireframes, and character bones.
pub struct OverlayPass {
    pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertex_buffer: Option<wgpu::Buffer>,
    vertex_capacity: usize,
    vertex_count: u32,
}

/// Wireframe ghost preview for interactive object placement on a grid or surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacementGhost {
    pub position: [f32; 3],
    pub half_extents: [f32; 3],
}

/// 3D viewport overlays for Character mode (`CH-06`): interactive IK target/pole handles,
/// 3D onion skinning ghost poses, and selected-bone motion trail.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharacterViewportOverlay {
    pub ik_target: Option<[f32; 3]>,
    pub ik_pole: Option<[f32; 3]>,
    pub ik_mid_joint: Option<[f32; 3]>,
    pub ik_end_joint: Option<[f32; 3]>,
    /// `0` = none, `1` = target active/hovered, `2` = pole active/hovered.
    pub ik_active_handle: u8,
    pub onion_skin_enabled: bool,
    pub onion_frames: u8,
    pub motion_trail_enabled: bool,
}

/// 3D visual normal drag handle overlay for interactive Low-Poly `Extrude` / `Inset` (`ARP3`, `au-034`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolyFaceHandleOverlay {
    pub origin: [f32; 3],
    pub normal: [f32; 3],
    pub is_inset: bool,
    pub active: bool,
}

/// 3D helper visual representation for `Spawn Character Helper` during `View Renderer` walkthroughs (`§5.1`, `HC1–HC2`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkthroughCapsuleOverlay {
    pub feet_position: [f32; 3],
    pub height: f32,
    pub radius: f32,
    pub yaw: f32,
    pub grounded: bool,
    pub blocked_by_wall: bool,
    pub visual: WalkthroughHelperVisual,
    /// Procedural walk-cycle phase in radians (`[0, TAU)`), advanced by horizontal travel distance.
    pub walk_phase: f32,
    /// Smoothed walk-cycle amplitude blend (`0.0` idle, `1.0` full stride).
    pub walk_blend: f32,
}

impl OverlayPass {
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let overlay_src = shaders::overlay_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-overlay-shader"),
            source: wgpu::ShaderSource::Wgsl(overlay_src.into()),
        });

        let initial_cam = CameraUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 5.0, 5.0, 1.0],
            light_dir: [0.55, 0.82, 0.45, 0.0],
            section_plane: [0.0, 0.0, 0.0, 0.0],
        };
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-overlay-camera-uniform"),
            contents: bytemuck::bytes_of(&initial_cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-overlay-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-overlay-bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-overlay-pipeline-layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<OverlayVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-overlay-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[vertex_layout],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        Self {
            pipeline,
            camera_buffer,
            bind_group,
            vertex_buffer: None,
            vertex_capacity: 0,
            vertex_count: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_lines(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        camera: &OrbitCamera,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        gizmo_mode: TransformGizmoMode,
        show_gizmo: bool,
        show_light_gizmos: bool,
        gizmo_origin_override: Option<[f32; 3]>,
        placement_ghost: Option<PlacementGhost>,
        poly_face_handle: Option<PolyFaceHandleOverlay>,
        walkthrough_capsule: Option<WalkthroughCapsuleOverlay>,
        character_overlay: CharacterViewportOverlay,
    ) {
        let mut lines = Vec::new();
        let amber = [0.90, 0.54, 0.24, 0.95];
        let wire_color = [0.85, 0.76, 0.70, 0.45];

        if scene.view_renderer.active {
            // Read-only View Renderer walkthrough: suppress authoring overlays (wireframes, bones,
            // gizmos, placement ghosts). Draw full wireframe capsule when `WireframeCapsule` is
            // selected, or a subtle ground contact warning ring when a solid proxy hits a wall,
            // plus lightweight AABB proxy boxes for groups in `GroupLoadState::ProxyBbox` (`TS6`).
            append_proxy_bbox_overlays(scene, &mut lines);
            if let Some(capsule) = walkthrough_capsule {
                match capsule.visual {
                    WalkthroughHelperVisual::WireframeCapsule => {
                        push_walkthrough_capsule(&mut lines, capsule);
                    }
                    WalkthroughHelperVisual::HumanClay
                    | WalkthroughHelperVisual::VoxelCharacter => {
                        if capsule.blocked_by_wall {
                            push_walkthrough_wall_ring(&mut lines, capsule);
                        }
                    }
                }
            }
        } else {
            match scene.active_mode {
                AppMode::Voxel => {
                    if let Some(c) = hover_voxel {
                        let s = scene.unit_scale;
                        let min = Vec3::new(c.x as f32 * s, c.y as f32 * s, c.z as f32 * s);
                        let max = min + Vec3::splat(s);
                        let world_mat = scene
                            .active_voxel_node()
                            .map(|nid| scene.node_world_matrix(nid))
                            .unwrap_or(glam::Mat4::IDENTITY);
                        push_transformed_wire_box(&mut lines, world_mat, min, max, amber);
                    }
                }
                AppMode::Poly => {
                    append_lowpoly_wireframe_lines(scene, &mut lines, amber, wire_color);
                }
                AppMode::Character => {
                    if let Some(rig) = &scene.character_rig {
                        let mats = rig.world_pose_matrices();
                        for bone in &rig.bones {
                            let Some(&mat) = mats.get(&bone.id) else {
                                continue;
                            };
                            let joint = mat.transform_point3(Vec3::ZERO);
                            let is_selected = scene.selected_bone == Some(bone.id);
                            let side_color = if bone.name.starts_with("Left")
                                || bone.name.contains("_Left")
                                || bone.name.ends_with("_L")
                            {
                                [0.35, 0.72, 1.0, 1.0]
                            } else if bone.name.starts_with("Right")
                                || bone.name.contains("_Right")
                                || bone.name.ends_with("_R")
                            {
                                [1.0, 0.42, 0.42, 1.0]
                            } else {
                                amber
                            };
                            let r = if is_selected { 0.08 } else { 0.04 };
                            let joint_color = if is_selected {
                                [1.0, 0.95, 0.70, 1.0]
                            } else {
                                side_color
                            };
                            if is_selected {
                                let axis_len = 0.16;
                                let rx =
                                    mat.transform_vector3(Vec3::X).normalize_or_zero() * axis_len;
                                let ry =
                                    mat.transform_vector3(Vec3::Y).normalize_or_zero() * axis_len;
                                let rz =
                                    mat.transform_vector3(Vec3::Z).normalize_or_zero() * axis_len;
                                push_line(&mut lines, joint, joint + rx, [1.0, 0.25, 0.25, 1.0]);
                                push_line(&mut lines, joint, joint + ry, [0.25, 1.0, 0.35, 1.0]);
                                push_line(&mut lines, joint, joint + rz, [0.30, 0.60, 1.0, 1.0]);
                            }
                            push_line(
                                &mut lines,
                                joint - Vec3::X * r,
                                joint + Vec3::X * r,
                                joint_color,
                            );
                            push_line(
                                &mut lines,
                                joint - Vec3::Y * r,
                                joint + Vec3::Y * r,
                                joint_color,
                            );
                            push_line(
                                &mut lines,
                                joint - Vec3::Z * r,
                                joint + Vec3::Z * r,
                                joint_color,
                            );
                            if let Some(pid) = bone.parent {
                                if let Some(&pmat) = mats.get(&pid) {
                                    let parent_pos = pmat.transform_point3(Vec3::ZERO);
                                    if scene.stick_gizmo.enabled {
                                        let stick_color = if is_selected {
                                            [1.0, 0.92, 0.45, 1.0]
                                        } else {
                                            side_color
                                        };
                                        push_octahedral_stick(
                                            &mut lines,
                                            parent_pos,
                                            joint,
                                            stick_color,
                                            is_selected,
                                        );
                                    } else {
                                        push_line(&mut lines, parent_pos, joint, side_color);
                                    }
                                }
                            }
                        }
                        if character_overlay.onion_skin_enabled && !rig.animations.is_empty() {
                            append_character_onion_skin_lines(
                                rig,
                                character_overlay.onion_frames.clamp(1, 3),
                                &mut lines,
                            );
                        }
                        if character_overlay.motion_trail_enabled && !rig.animations.is_empty() {
                            if let Some(sel_bone) = scene
                                .selected_bone
                                .or_else(|| rig.bones.first().map(|b| b.id))
                            {
                                append_character_motion_trail_lines(rig, sel_bone, &mut lines);
                            }
                        }
                        append_character_ik_handle_lines(camera, character_overlay, &mut lines);
                    }
                }
                AppMode::Pixel => {}
            }

            if scene.active_mode != AppMode::Pixel {
                append_proxy_bbox_overlays(scene, &mut lines);
                append_scene_light_gizmos(scene, show_light_gizmos, &mut lines);
                for (&decal_id, decal) in &scene.decals {
                    if !tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
                        continue;
                    }
                    let world_mat = tessel_core::decal_node_world_matrix(scene, decal_id);
                    let is_selected = scene.selected_node == Some(decal_id);
                    push_decal_gizmo(&mut lines, world_mat, decal, is_selected);
                }
                if let Some(handle) = poly_face_handle {
                    let origin = Vec3::from_array(handle.origin);
                    if origin.is_finite() {
                        let axis_len = gizmo_world_axis_len(camera, origin);
                        push_poly_face_normal_handle(&mut lines, handle, axis_len);
                    }
                }
                if let Some(ghost) = placement_ghost {
                    let p = Vec3::from_array(ghost.position);
                    let he = Vec3::from_array(ghost.half_extents).max(Vec3::splat(0.05));
                    let ghost_color = [0.28, 0.90, 0.96, 0.95];
                    let min = Vec3::new(p.x - he.x, p.y, p.z - he.z);
                    let max = Vec3::new(p.x + he.x, p.y + he.y * 2.0, p.z + he.z);
                    push_wire_box(&mut lines, min, max, ghost_color);
                    let cross = he.x.max(he.z) * 0.6;
                    push_line(
                        &mut lines,
                        p - Vec3::X * cross,
                        p + Vec3::X * cross,
                        ghost_color,
                    );
                    push_line(
                        &mut lines,
                        p - Vec3::Z * cross,
                        p + Vec3::Z * cross,
                        ghost_color,
                    );
                }
                if show_gizmo {
                    if let Some(override_origin) = gizmo_origin_override {
                        let world_origin = Vec3::from_array(override_origin);
                        if world_origin.is_finite() {
                            let axis_len = gizmo_world_axis_len(camera, world_origin);
                            push_move_gizmo(&mut lines, world_origin, active_gizmo_axis, axis_len);
                        }
                    } else if let Some(selected_id) = scene.selected_node {
                        if let Some(world_origin) = gizmo_world_origin_for_node(scene, selected_id)
                        {
                            let axis_len = gizmo_world_axis_len(camera, world_origin);
                            match gizmo_mode {
                                TransformGizmoMode::Move => {
                                    push_move_gizmo(
                                        &mut lines,
                                        world_origin,
                                        active_gizmo_axis,
                                        axis_len,
                                    );
                                }
                                TransformGizmoMode::Rotate => {
                                    // Rendered in screen-space as a floating circular trackball disc in tessel-app.
                                }
                                TransformGizmoMode::Scale => {
                                    let world_rot = node_world_rotation(scene, selected_id);
                                    push_scale_gizmo(
                                        &mut lines,
                                        world_origin,
                                        world_rot,
                                        active_gizmo_axis,
                                        axis_len,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        if lines.is_empty() {
            self.vertex_count = 0;
            return;
        }
        if lines.len() > self.vertex_capacity || self.vertex_buffer.is_none() {
            let new_cap = lines.len().next_power_of_two().max(256);
            let byte_size = (new_cap * std::mem::size_of::<OverlayVertex>()) as wgpu::BufferAddress;
            self.vertex_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tessel-overlay-vb"),
                size: byte_size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.vertex_capacity = new_cap;
        }
        if let Some(vb) = &self.vertex_buffer {
            queue.write_buffer(vb, 0, bytemuck::cast_slice(&lines));
        }
        self.vertex_count = lines.len() as u32;
    }

    pub const fn vertex_count(&self) -> u32 {
        self.vertex_count
    }

    pub fn update_camera(&self, queue: &wgpu::Queue, uniform: &CameraUniform) {
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
    }

    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(vb) = &self.vertex_buffer else {
            return;
        };
        if self.vertex_count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, vb.slice(..));
        pass.draw(0..self.vertex_count, 0..1);
    }
}

fn append_proxy_bbox_overlays(scene: &SceneState, out: &mut Vec<OverlayVertex>) {
    if scene.render_refs.is_empty() {
        return;
    }
    let is_valid_proxy_box = |bmin: Vec3, bmax: Vec3| -> bool {
        bmin.is_finite()
            && bmax.is_finite()
            && bmin.x <= bmax.x
            && bmin.y <= bmax.y
            && bmin.z <= bmax.z
            && (bmax - bmin).length_squared() > 1e-8
    };
    let mut main_has_valid_child: HashSet<String> = HashSet::new();
    for (gp, entry) in &scene.render_refs {
        if gp.is_studio_direct_child_group() && scene.effective_group_load_state(gp).is_proxy() {
            let (bmin, bmax) = entry.world_aabb_vecs();
            if is_valid_proxy_box(bmin, bmax) {
                if let Some(main_gp) = gp.studio_main_group() {
                    main_has_valid_child.insert(main_gp.to_string());
                }
            }
        }
    }
    let proxy_color = [0.20, 0.86, 0.92, 0.95];
    let diag_color = [0.20, 0.86, 0.92, 0.45];
    for (gp, entry) in &scene.render_refs {
        if !scene.effective_group_load_state(gp).is_proxy()
            || !scene.is_group_visible_under_solo(gp)
        {
            continue;
        }
        if gp.is_studio_main_group() && main_has_valid_child.contains(gp.as_str()) {
            continue;
        }
        let (bmin, bmax) = entry.world_aabb_vecs();
        if !is_valid_proxy_box(bmin, bmax) {
            continue;
        }
        push_wire_box(out, bmin, bmax, proxy_color);
        // Subtle top-face diagonal cross distinguishes proxy bounds from selection wireframes.
        push_line(
            out,
            Vec3::new(bmin.x, bmax.y, bmin.z),
            Vec3::new(bmax.x, bmax.y, bmax.z),
            diag_color,
        );
        push_line(
            out,
            Vec3::new(bmax.x, bmax.y, bmin.z),
            Vec3::new(bmin.x, bmax.y, bmax.z),
            diag_color,
        );
    }
}

fn append_scene_light_gizmos(
    scene: &SceneState,
    show_light_gizmos: bool,
    out: &mut Vec<OverlayVertex>,
) {
    if !show_light_gizmos {
        return;
    }
    for (&light_id, light) in &scene.scene_lights {
        if !tessel_core::is_light_node_effectively_visible(scene, light_id) {
            continue;
        }
        let world_mat = tessel_core::light_node_world_matrix(scene, light_id);
        let is_selected = scene.selected_node == Some(light_id);
        push_scene_light_gizmo(out, world_mat, light, is_selected);
    }
}

fn push_poly_face_normal_handle(
    out: &mut Vec<OverlayVertex>,
    handle: PolyFaceHandleOverlay,
    axis_len: f32,
) {
    let origin = Vec3::from_array(handle.origin);
    let normal = Vec3::from_array(handle.normal).normalize_or_zero();
    if !origin.is_finite() || !normal.is_finite() || normal.length_squared() < 1e-6 {
        return;
    }
    let scale = (axis_len / GIZMO_AXIS_LEN).max(0.05);
    let ref_up = if normal.y.abs() < 0.9 {
        Vec3::Y
    } else {
        Vec3::X
    };
    let u = normal.cross(ref_up).normalize_or_zero();
    let v = normal.cross(u).normalize_or_zero();

    let color = if handle.active {
        [1.0, 0.92, 0.40, 1.0]
    } else if handle.is_inset {
        [0.34, 0.88, 0.96, 0.98]
    } else {
        [0.95, 0.62, 0.24, 0.98]
    };
    let accent = [1.0, 0.96, 0.82, 0.95];

    // Base centroid cross on the face.
    let base_r = 0.06 * scale;
    push_line(out, origin - u * base_r, origin + u * base_r, accent);
    push_line(out, origin - v * base_r, origin + v * base_r, accent);

    if handle.is_inset {
        // Inset handle: shorter normal stem + tangent diamond ring + 4 inward ticks.
        let stem_len = axis_len * 0.52;
        let tip = origin + normal * stem_len;
        push_line(out, origin, tip, color);
        let ring_r = 0.14 * scale;
        let inner_r = 0.065 * scale;
        let corners = [
            tip + u * ring_r,
            tip + v * ring_r,
            tip - u * ring_r,
            tip - v * ring_r,
        ];
        for i in 0..4 {
            push_line(out, corners[i], corners[(i + 1) % 4], color);
        }
        for dir in [u, v, -u, -v] {
            push_line(out, tip + dir * ring_r, tip + dir * inner_r, accent);
        }
    } else {
        // Extrude handle: full normal shaft + 4-fin 3D arrowhead + diamond tip collar.
        let stem_len = axis_len * 0.88;
        let tip = origin + normal * stem_len;
        push_line(out, origin, tip, color);
        let back = tip - normal * (0.14 * scale);
        let spread = 0.06 * scale;
        let fins = [
            back + u * spread,
            back + v * spread,
            back - u * spread,
            back - v * spread,
        ];
        for i in 0..4 {
            push_line(out, tip, fins[i], color);
            push_line(out, fins[i], fins[(i + 1) % 4], accent);
        }
    }
}

fn push_octahedral_stick(
    out: &mut Vec<OverlayVertex>,
    base: Vec3,
    tip: Vec3,
    color: [f32; 4],
    selected: bool,
) {
    let dir = tip - base;
    let len = dir.length();
    if len < 1e-5 {
        return;
    }
    let axis = dir / len;
    let ref_up = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let u = axis.cross(ref_up).normalize_or_zero();
    let v = axis.cross(u).normalize_or_zero();
    let shoulder = base + axis * (len * 0.2);
    let radius = (len * 0.14).clamp(0.015, 0.08);
    let corners = [
        shoulder + u * radius,
        shoulder + v * radius,
        shoulder - u * radius,
        shoulder - v * radius,
    ];
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        push_line(out, base, a, color);
        push_line(out, a, tip, color);
        push_line(out, a, b, color);
    }
    if selected {
        // Explicit orientation roll/twist fin ring at shoulder for active stick handle
        let ring_color = [0.35, 0.92, 1.0, 0.95];
        let fin_r = radius * 1.65;
        let segs = 12usize;
        for i in 0..segs {
            let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
            let p0 = shoulder + (u * a0.cos() + v * a0.sin()) * fin_r;
            let p1 = shoulder + (u * a1.cos() + v * a1.sin()) * fin_r;
            push_line(out, p0, p1, ring_color);
        }
    }
}

fn push_line(out: &mut Vec<OverlayVertex>, a: Vec3, b: Vec3, color: [f32; 4]) {
    out.push(OverlayVertex {
        position: a.to_array(),
        color,
    });
    out.push(OverlayVertex {
        position: b.to_array(),
        color,
    });
}

fn push_diamond_marker(out: &mut Vec<OverlayVertex>, center: Vec3, r: f32, color: [f32; 4]) {
    let px = center + Vec3::X * r;
    let nx = center - Vec3::X * r;
    let py = center + Vec3::Y * r;
    let ny = center - Vec3::Y * r;
    let pz = center + Vec3::Z * r;
    let nz = center - Vec3::Z * r;
    for (a, b) in [
        (py, px),
        (py, nx),
        (py, pz),
        (py, nz),
        (ny, px),
        (ny, nx),
        (ny, pz),
        (ny, nz),
        (px, pz),
        (pz, nx),
        (nx, nz),
        (nz, px),
    ] {
        push_line(out, a, b, color);
    }
}

fn append_character_ik_handle_lines(
    camera: &OrbitCamera,
    ov: CharacterViewportOverlay,
    out: &mut Vec<OverlayVertex>,
) {
    if let Some(target_arr) = ov.ik_target {
        let target = Vec3::from_array(target_arr);
        if target.is_finite() {
            let scale = (gizmo_world_axis_len(camera, target) / GIZMO_AXIS_LEN).max(0.05);
            let r = 0.095 * scale;
            let color = if ov.ik_active_handle == 1 {
                [1.0, 0.94, 0.35, 1.0]
            } else {
                [0.24, 0.92, 0.98, 0.98]
            };
            push_diamond_marker(out, target, r, color);
            let cross = r * 1.45;
            push_line(
                out,
                target - Vec3::X * cross,
                target + Vec3::X * cross,
                color,
            );
            push_line(
                out,
                target - Vec3::Y * cross,
                target + Vec3::Y * cross,
                color,
            );
            push_line(
                out,
                target - Vec3::Z * cross,
                target + Vec3::Z * cross,
                color,
            );
            if let Some(end_arr) = ov.ik_end_joint {
                let end_p = Vec3::from_array(end_arr);
                if end_p.is_finite() {
                    push_line(out, end_p, target, [0.24, 0.92, 0.98, 0.55]);
                }
            }
        }
    }
    if let Some(pole_arr) = ov.ik_pole {
        let pole = Vec3::from_array(pole_arr);
        if pole.is_finite() {
            let scale = (gizmo_world_axis_len(camera, pole) / GIZMO_AXIS_LEN).max(0.05);
            let r = 0.075 * scale;
            let color = if ov.ik_active_handle == 2 {
                [1.0, 0.94, 0.35, 1.0]
            } else {
                [0.96, 0.38, 0.92, 0.98]
            };
            push_diamond_marker(out, pole, r, color);
            if let Some(mid_arr) = ov.ik_mid_joint {
                let mid_p = Vec3::from_array(mid_arr);
                if mid_p.is_finite() {
                    push_line(out, mid_p, pole, [0.96, 0.38, 0.92, 0.55]);
                }
            }
        }
    }
}

fn append_character_onion_skin_lines(
    rig: &tessel_core::CharacterRig,
    frames_each_side: u8,
    out: &mut Vec<OverlayVertex>,
) {
    let Some(clip) = rig.animations.get(rig.active_animation) else {
        return;
    };
    let dur = clip.duration_secs.max(0.05);
    let step_dt = clip
        .stepped_fps
        .filter(|fps| fps.is_finite() && *fps >= 1.0)
        .map(|fps| 1.0 / fps)
        .unwrap_or(1.0 / 12.0)
        .min(dur * 0.25);
    let cur_t = rig.active_clip_time();
    let count = i32::from(frames_each_side.clamp(1, 3));

    for offset in -count..=count {
        if offset == 0 {
            continue;
        }
        let sample_t = (cur_t + offset as f32 * step_dt).rem_euclid(dur);
        let Some(poses) = rig.sample_clip_pose(rig.active_animation, sample_t) else {
            continue;
        };
        let pos_map: std::collections::HashMap<tessel_core::BoneId, Vec3> = poses
            .into_iter()
            .map(|p| (p.bone_id, p.world_position))
            .collect();
        let alpha = (0.52 / offset.unsigned_abs() as f32).clamp(0.16, 0.55);
        let color = if offset < 0 {
            [1.0, 0.38, 0.38, alpha]
        } else {
            [0.28, 0.92, 0.68, alpha]
        };
        for bone in &rig.bones {
            let (Some(pid), Some(&child_pos)) = (bone.parent, pos_map.get(&bone.id)) else {
                continue;
            };
            if let Some(&parent_pos) = pos_map.get(&pid) {
                push_line(out, parent_pos, child_pos, color);
            }
        }
    }
}

fn append_character_motion_trail_lines(
    rig: &tessel_core::CharacterRig,
    bone_id: tessel_core::BoneId,
    out: &mut Vec<OverlayVertex>,
) {
    let Some(clip) = rig.animations.get(rig.active_animation) else {
        return;
    };
    let dur = clip.duration_secs.max(0.05);
    const SAMPLES: usize = 24;
    let mut prev: Option<Vec3> = None;
    for i in 0..=SAMPLES {
        let t = (i as f32 / SAMPLES as f32) * dur;
        let Some(poses) = rig.sample_clip_pose(rig.active_animation, t) else {
            continue;
        };
        let Some(pos) = poses
            .iter()
            .find(|p| p.bone_id == bone_id)
            .map(|p| p.world_position)
        else {
            continue;
        };
        if !pos.is_finite() {
            continue;
        }
        if let Some(p0) = prev {
            let frac = i as f32 / SAMPLES as f32;
            let color = [0.25 + 0.70 * frac, 0.85 - 0.35 * frac, 0.98, 0.85];
            push_line(out, p0, pos, color);
        }
        if i % 4 == 0 {
            let r = 0.025;
            push_line(
                out,
                pos - Vec3::Y * r,
                pos + Vec3::Y * r,
                [1.0, 0.92, 0.40, 0.9],
            );
        }
        prev = Some(pos);
    }
}

fn push_walkthrough_wall_ring(out: &mut Vec<OverlayVertex>, capsule: WalkthroughCapsuleOverlay) {
    let feet = Vec3::from_array(capsule.feet_position);
    if !feet.is_finite() || !capsule.radius.is_finite() {
        return;
    }
    let r = capsule.radius.clamp(0.10, 1.50);
    let warn_color = [0.98, 0.34, 0.34, 0.95];
    const SEGS: usize = 20;
    for i in 0..SEGS {
        let a0 = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / SEGS as f32) * std::f32::consts::TAU;
        let p0 = feet + Vec3::new(a0.cos() * r, 0.03, a0.sin() * r);
        let p1 = feet + Vec3::new(a1.cos() * r, 0.03, a1.sin() * r);
        push_line(out, p0, p1, warn_color);
    }
}

fn push_walkthrough_capsule(out: &mut Vec<OverlayVertex>, capsule: WalkthroughCapsuleOverlay) {
    let feet = Vec3::from_array(capsule.feet_position);
    if !feet.is_finite() || !capsule.height.is_finite() || !capsule.radius.is_finite() {
        return;
    }
    let r = capsule.radius.clamp(0.10, 1.50);
    let h = capsule.height.clamp(r * 2.0 + 0.05, 5.0);
    let body_color = if capsule.blocked_by_wall {
        [0.98, 0.34, 0.34, 0.98]
    } else if capsule.grounded {
        [0.24, 0.90, 0.86, 0.96]
    } else {
        [0.98, 0.80, 0.26, 0.96]
    };
    let accent_color = [1.0, 0.96, 0.82, 0.98];

    let ring_heights = [0.02, r, h * 0.55, (h - r).max(r), h];
    let ring_radii = [r * 0.95, r, r, r * 0.88, r * 0.42];
    const SEGS: usize = 16;
    for (&ry, &rr) in ring_heights.iter().zip(ring_radii.iter()) {
        for i in 0..SEGS {
            let a0 = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / SEGS as f32) * std::f32::consts::TAU;
            let p0 = feet + Vec3::new(a0.cos() * rr, ry, a0.sin() * rr);
            let p1 = feet + Vec3::new(a1.cos() * rr, ry, a1.sin() * rr);
            push_line(out, p0, p1, body_color);
        }
    }

    // 4 vertical silhouette ribs + dome arcs at feet/head
    for k in 0..4 {
        let ang = (k as f32) * std::f32::consts::FRAC_PI_2;
        let dir = Vec3::new(ang.cos(), 0.0, ang.sin());
        let p_bot = feet + dir * (r * 0.95) + Vec3::Y * 0.02;
        let p_low = feet + dir * r + Vec3::Y * r;
        let p_hi = feet + dir * (r * 0.88) + Vec3::Y * (h - r).max(r);
        let p_top = feet + Vec3::Y * h;
        push_line(out, p_bot, p_low, body_color);
        push_line(out, p_low, p_hi, body_color);
        push_line(out, p_hi, p_top, body_color);
    }

    // Simple internal spine + shoulder bar + forward facing arrow at eye level
    let yaw = if capsule.yaw.is_finite() {
        capsule.yaw
    } else {
        0.0
    };
    let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos()).normalize_or_zero();
    let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin()).normalize_or_zero();
    let hip = feet + Vec3::Y * (h * 0.52);
    let shoulder = feet + Vec3::Y * (h * 0.78);
    let eye = feet + Vec3::Y * (h * 0.90);
    push_line(out, hip, eye, accent_color);
    push_line(
        out,
        hip,
        feet - right * (r * 0.45) + Vec3::Y * 0.02,
        accent_color,
    );
    push_line(
        out,
        hip,
        feet + right * (r * 0.45) + Vec3::Y * 0.02,
        accent_color,
    );
    push_line(
        out,
        shoulder - right * (r * 0.85),
        shoulder + right * (r * 0.85),
        accent_color,
    );
    let arrow_tip = eye + forward * (r * 2.1);
    push_line(out, eye, arrow_tip, accent_color);
    push_line(
        out,
        arrow_tip,
        arrow_tip - forward * 0.12 + right * 0.08,
        accent_color,
    );
    push_line(
        out,
        arrow_tip,
        arrow_tip - forward * 0.12 - right * 0.08,
        accent_color,
    );
}

fn push_wire_box(out: &mut Vec<OverlayVertex>, min: Vec3, max: Vec3, color: [f32; 4]) {
    push_transformed_wire_box(out, glam::Mat4::IDENTITY, min, max, color);
}

fn push_transformed_wire_box(
    out: &mut Vec<OverlayVertex>,
    mat: glam::Mat4,
    min: Vec3,
    max: Vec3,
    color: [f32; 4],
) {
    let c = [
        mat.transform_point3(Vec3::new(min.x, min.y, min.z)),
        mat.transform_point3(Vec3::new(max.x, min.y, min.z)),
        mat.transform_point3(Vec3::new(max.x, min.y, max.z)),
        mat.transform_point3(Vec3::new(min.x, min.y, max.z)),
        mat.transform_point3(Vec3::new(min.x, max.y, min.z)),
        mat.transform_point3(Vec3::new(max.x, max.y, min.z)),
        mat.transform_point3(Vec3::new(max.x, max.y, max.z)),
        mat.transform_point3(Vec3::new(min.x, max.y, max.z)),
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (i, j) in edges {
        push_line(out, c[i], c[j], color);
    }
}

fn transform_aabb_world(mat: glam::Mat4, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    tessel_core::math::transform_aabb_finite(mat, min, max)
        .unwrap_or((Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)))
}

fn node_subtree_world_bounds(
    scene: &SceneState,
    node_id: NodeId,
    depth: usize,
) -> Option<(Vec3, Vec3)> {
    if depth >= 16 || !is_lowpoly_node_effectively_visible(scene, node_id) {
        return None;
    }
    let node = scene.nodes.get(&node_id)?;
    if node.kind == tessel_core::NodeKind::Group {
        let mut wmin = Vec3::splat(f32::INFINITY);
        let mut wmax = Vec3::splat(f32::NEG_INFINITY);
        let mut any = false;
        for (&cid, cnode) in &scene.nodes {
            if cnode.parent == Some(node_id) {
                if let Some((cmin, cmax)) = node_subtree_world_bounds(scene, cid, depth + 1) {
                    wmin = wmin.min(cmin);
                    wmax = wmax.max(cmax);
                    any = true;
                }
            }
        }
        return (any && wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
    }
    if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
        if !mesh.vertices.is_empty() {
            let (lmin, lmax) = mesh.bounds();
            let (wmin, wmax) = transform_aabb_world(scene.node_world_matrix(node_id), lmin, lmax);
            return (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
        }
    }
    if let Some(vol) = scene.voxel_volumes.get(&node_id) {
        if !vol.is_empty() {
            let s = scene.unit_scale;
            let mut min_c = glam::IVec3::splat(i32::MAX);
            let mut max_c = glam::IVec3::splat(i32::MIN);
            for (coord, _) in vol.iter_voxels() {
                min_c = min_c.min(glam::IVec3::new(coord.x, coord.y, coord.z));
                max_c = max_c.max(glam::IVec3::new(coord.x, coord.y, coord.z));
            }
            let lmin = min_c.as_vec3() * s;
            let lmax = (max_c + glam::IVec3::ONE).as_vec3() * s;
            let (wmin, wmax) = transform_aabb_world(scene.node_world_matrix(node_id), lmin, lmax);
            return (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
        }
    }
    if let Some(decal) = scene.decals.get(&node_id) {
        let ext = Vec3::from_array(decal.box_extents).max(Vec3::splat(0.01));
        let (wmin, wmax) = transform_aabb_world(
            tessel_core::decal_node_world_matrix(scene, node_id),
            -ext,
            ext,
        );
        return (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax));
    }
    if scene.scene_lights.contains_key(&node_id) {
        let p = tessel_core::light_node_world_matrix(scene, node_id).transform_point3(Vec3::ZERO);
        return p.is_finite().then_some((p, p));
    }
    None
}

/// Resolves the authoritative 3D gizmo world-space anchor for `node_id` (`G4`):
/// - In Low-Poly Edit Mode: selected sub-element centroid.
/// - For `NodeKind::Group` with visible children: center of the aggregated child world bounds.
/// - Otherwise: node world origin.
pub fn gizmo_world_origin_for_node(scene: &SceneState, node_id: NodeId) -> Option<Vec3> {
    if !is_lowpoly_node_effectively_visible(scene, node_id) {
        return None;
    }
    let node = scene.nodes.get(&node_id)?;
    if scene.is_mesh_edit_active() {
        return scene.active_edit_gizmo_origin().filter(|o| o.is_finite());
    }
    if node.kind == tessel_core::NodeKind::Group {
        if let Some((wmin, wmax)) = node_subtree_world_bounds(scene, node_id, 0) {
            let center = (wmin + wmax) * 0.5;
            if center.is_finite() {
                return Some(center);
            }
        }
    }
    let pos = scene
        .node_world_matrix(node_id)
        .transform_point3(Vec3::ZERO);
    pos.is_finite().then_some(pos)
}

fn push_move_gizmo(
    out: &mut Vec<OverlayVertex>,
    origin: Vec3,
    active: Option<GizmoAxis>,
    axis_len: f32,
) {
    let scale = (axis_len / GIZMO_AXIS_LEN).max(0.05);
    let axes = [
        (GizmoAxis::X, Vec3::X, [0.95, 0.30, 0.30, 1.0]),
        (GizmoAxis::Y, Vec3::Y, [0.35, 0.88, 0.42, 1.0]),
        (GizmoAxis::Z, Vec3::Z, [0.32, 0.58, 0.96, 1.0]),
    ];
    let highlight = [1.0, 0.92, 0.40, 1.0];

    for (axis, dir, base_color) in axes {
        let axis_highlighted = active == Some(axis)
            || matches!(
                (axis, active),
                (GizmoAxis::X, Some(GizmoAxis::XY | GizmoAxis::XZ))
                    | (GizmoAxis::Y, Some(GizmoAxis::XY | GizmoAxis::YZ))
                    | (GizmoAxis::Z, Some(GizmoAxis::XZ | GizmoAxis::YZ))
            );
        let color = if axis_highlighted {
            highlight
        } else {
            base_color
        };
        let tip = origin + dir * axis_len;
        push_line(out, origin, tip, color);

        // Simple 3D arrowhead fins
        let ortho_a = if dir.y.abs() < 0.9 {
            dir.cross(Vec3::Y).normalize()
        } else {
            dir.cross(Vec3::X).normalize()
        };
        let ortho_b = dir.cross(ortho_a).normalize();
        let back = tip - dir * (0.12 * scale);
        let spread = 0.045 * scale;
        push_line(out, tip, back + ortho_a * spread, color);
        push_line(out, tip, back - ortho_a * spread, color);
        push_line(out, tip, back + ortho_b * spread, color);
        push_line(out, tip, back - ortho_b * spread, color);
    }

    // Planar move square handles (XY = blue normal Z, XZ = green normal Y, YZ = red normal X).
    let p_min = GIZMO_PLANE_MIN * scale;
    let p_max = GIZMO_PLANE_MAX * scale;
    let planes = [
        (GizmoAxis::XY, Vec3::X, Vec3::Y, [0.32, 0.58, 0.96, 0.95]),
        (GizmoAxis::XZ, Vec3::X, Vec3::Z, [0.35, 0.88, 0.42, 0.95]),
        (GizmoAxis::YZ, Vec3::Y, Vec3::Z, [0.95, 0.30, 0.30, 0.95]),
    ];
    for (plane, u, v, base_color) in planes {
        let color = if active == Some(plane) {
            highlight
        } else {
            base_color
        };
        let p00 = origin + u * p_min + v * p_min;
        let p10 = origin + u * p_max + v * p_min;
        let p11 = origin + u * p_max + v * p_max;
        let p01 = origin + u * p_min + v * p_max;
        push_line(out, p00, p10, color);
        push_line(out, p10, p11, color);
        push_line(out, p11, p01, color);
        push_line(out, p01, p00, color);
        // Subtle inner diagonal hatch so planar handles read clearly against the 3D grid.
        let hatch_color = [color[0], color[1], color[2], color[3] * 0.55];
        push_line(out, p00, p11, hatch_color);
        push_line(out, p10, p01, hatch_color);
    }
}

fn node_world_rotation(scene: &SceneState, node_id: tessel_core::NodeId) -> glam::Quat {
    let mut acc = glam::Quat::IDENTITY;
    let mut cur = Some(node_id);
    let mut depth = 0usize;
    while let Some(id) = cur {
        if depth >= 64 {
            break;
        }
        let Some(node) = scene.nodes.get(&id) else {
            break;
        };
        let q = if node.transform.rotation.length_squared().is_finite()
            && node.transform.rotation.length_squared() > 1e-8
        {
            node.transform.rotation.normalize()
        } else {
            glam::Quat::IDENTITY
        };
        acc = (q * acc).normalize();
        cur = node.parent;
        depth += 1;
    }
    acc
}

fn push_scale_gizmo(
    out: &mut Vec<OverlayVertex>,
    origin: Vec3,
    world_rot: glam::Quat,
    active: Option<GizmoAxis>,
    axis_len: f32,
) {
    let scale = (axis_len / GIZMO_AXIS_LEN).max(0.05);
    let axes = [
        (GizmoAxis::X, world_rot * Vec3::X, [0.95, 0.30, 0.30, 1.0]),
        (GizmoAxis::Y, world_rot * Vec3::Y, [0.35, 0.88, 0.42, 1.0]),
        (GizmoAxis::Z, world_rot * Vec3::Z, [0.32, 0.58, 0.96, 1.0]),
    ];
    let highlight = [1.0, 0.92, 0.40, 1.0];
    let half = Vec3::splat(0.055 * scale);

    for (axis, dir, base_color) in axes {
        let color = if active == Some(axis) {
            highlight
        } else {
            base_color
        };
        let tip = origin + dir * axis_len;
        push_line(out, origin, tip, color);
        push_wire_box(out, tip - half, tip + half, color);
    }
}

fn collect_selected_subtree(scene: &SceneState) -> HashSet<NodeId> {
    let mut subtree = HashSet::new();
    let Some(root_id) = scene.selected_node else {
        return subtree;
    };
    subtree.insert(root_id);
    for &nid in scene.nodes.keys() {
        let mut curr = Some(nid);
        let mut depth = 0usize;
        while let Some(id) = curr {
            if depth >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
                break;
            }
            if id == root_id {
                subtree.insert(nid);
                break;
            }
            curr = scene.nodes.get(&id).and_then(|n| n.parent);
            depth += 1;
        }
    }
    subtree
}

fn is_lowpoly_node_effectively_visible(scene: &SceneState, node_id: NodeId) -> bool {
    if !scene.is_node_payload_loaded(node_id) || !scene.is_node_visible_under_solo(node_id) {
        return false;
    }
    let mut curr = Some(node_id);
    let mut depth = 0usize;
    while let Some(id) = curr {
        if depth >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
            break;
        }
        let vis = scene
            .effective_node_visibility_override(id)
            .unwrap_or_else(|| scene.nodes.get(&id).map(|n| n.visible).unwrap_or(true));
        if !vis {
            return false;
        }
        curr = scene.nodes.get(&id).and_then(|n| n.parent);
        depth += 1;
    }
    true
}

fn append_lowpoly_wireframe_lines(
    scene: &SceneState,
    lines: &mut Vec<OverlayVertex>,
    amber: [f32; 4],
    wire_color: [f32; 4],
) {
    let selected_subtree = collect_selected_subtree(scene);
    let mut visible_selected_nodes: Vec<NodeId> = Vec::new();
    let mut visible_other_nodes: Vec<NodeId> = Vec::new();
    let mut total_visible_faces = 0usize;

    for (&node_id, mesh) in &scene.lowpoly_meshes {
        if mesh.faces.is_empty() || !is_lowpoly_node_effectively_visible(scene, node_id) {
            continue;
        }
        total_visible_faces = total_visible_faces.saturating_add(mesh.faces.len());
        if selected_subtree.contains(&node_id) {
            visible_selected_nodes.push(node_id);
        } else {
            visible_other_nodes.push(node_id);
        }
    }

    if visible_selected_nodes.is_empty() && visible_other_nodes.is_empty() {
        return;
    }

    // Selected-only mode (`O5`): on dense scenes (> threshold faces) with an active selection,
    // render wireframe solely for the selected node / group subtree; otherwise prioritize
    // selected nodes first and cap total segments at `MAX_LOWPOLY_WIREFRAME_SEGMENTS`.
    let selected_only = total_visible_faces > LOWPOLY_SELECTED_ONLY_FACE_THRESHOLD
        && !visible_selected_nodes.is_empty();
    let ordered_nodes: Vec<NodeId> = if selected_only {
        visible_selected_nodes
    } else {
        visible_selected_nodes.extend(visible_other_nodes);
        visible_selected_nodes
    };

    let skin_solver = scene
        .character_rig
        .as_ref()
        .and_then(|r| tessel_core::AutoSkinSolver::from_rig(r, 1.0));
    let skin_mats = skin_solver
        .as_ref()
        .zip(scene.character_rig.as_ref())
        .map(|(solver, rig)| solver.skin_matrices(rig));
    let rig_pose_mats = scene
        .character_rig
        .as_ref()
        .filter(|r| !r.node_parent_overrides.is_empty())
        .map(|r| (r.world_pose_matrices(), r.world_rest_matrices()));

    let mut emitted_segments = 0usize;
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();

    for node_id in ordered_nodes {
        if emitted_segments >= MAX_LOWPOLY_WIREFRAME_SEGMENTS {
            break;
        }
        let Some(mesh) = scene.lowpoly_meshes.get(&node_id) else {
            continue;
        };
        let base_node_mat = scene.node_world_matrix(node_id);
        let parent_override = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.node_parent_overrides.get(&node_id).copied());
        let node_mat = match (parent_override, &rig_pose_mats) {
            (Some(ps_key), Some((world_mats, rest_mats))) => {
                tessel_core::CharacterRig::compute_node_override_matrix(
                    ps_key,
                    base_node_mat,
                    world_mats,
                    rest_mats,
                )
            }
            _ => base_node_mat,
        };
        let skip_skin = parent_override.is_some()
            || !scene
                .character_rig
                .as_ref()
                .is_some_and(|r| r.should_skin_node_in_scene(scene, node_id));
        let rest_node_mat = scene.node_rest_world_matrix(node_id);

        let mut world_verts: Vec<Vec3> = Vec::with_capacity(mesh.vertices.len());
        for (vi, &v) in mesh.vertices.iter().enumerate() {
            let mut lv = v;
            for morph in &mesh.morphs {
                let w = scene
                    .effective_morph_weight(node_id, &morph.name)
                    .unwrap_or(morph.default_weight);
                if w.abs() > 1e-5 {
                    if let Some(&delta) = morph.deltas.get(&vi) {
                        lv += delta * w;
                    }
                }
            }
            let mut wp = node_mat.transform_point3(lv);
            if !skip_skin {
                if let (Some(solver), Some(mats)) = (&skin_solver, &skin_mats) {
                    let w = mesh.skin_weights.get(&vi).copied().unwrap_or_else(|| {
                        let rest_wp = rest_node_mat.transform_point3(v);
                        solver.weights_for_vertex(Some(node_id), rest_wp)
                    });
                    let (sp, _) = solver.deform_point_normal(mats, w, wp, Vec3::Y);
                    wp = sp;
                }
            }
            world_verts.push(wp);
        }

        seen_edges.clear();
        let is_active_edit_node = scene.edit_mode_mesh_node() == Some(node_id);
        let effective_wire_color = if is_active_edit_node {
            [0.64, 0.72, 0.84, 0.62]
        } else {
            wire_color
        };

        if is_active_edit_node {
            append_edit_mode_sub_element_overlays(
                scene,
                node_id,
                mesh,
                &world_verts,
                lines,
                &mut seen_edges,
                &mut emitted_segments,
                amber,
            );
            for face in &mesh.faces {
                if emitted_segments >= MAX_LOWPOLY_WIREFRAME_SEGMENTS {
                    break;
                }
                let n = face.vertices.len();
                for i in 0..n {
                    if emitted_segments >= MAX_LOWPOLY_WIREFRAME_SEGMENTS {
                        break;
                    }
                    let va = face.vertices[i];
                    let vb = face.vertices[(i + 1) % n];
                    let edge = (va.min(vb), va.max(vb));
                    if !seen_edges.insert(edge) {
                        continue;
                    }
                    if let (Some(&pa), Some(&pb)) = (world_verts.get(va), world_verts.get(vb)) {
                        push_line(lines, pa, pb, effective_wire_color);
                        emitted_segments += 1;
                    }
                }
            }
            continue;
        }

        let selected_face_idx = if scene.selected_node == Some(node_id) {
            scene.selected_face.map(|f| f.0)
        } else {
            None
        };

        // Emit selected face edges first in amber so active face highlight is never clipped by budget.
        if let Some(sel_fi) = selected_face_idx {
            if let Some(face) = mesh.faces.get(sel_fi) {
                let n = face.vertices.len();
                for i in 0..n {
                    if emitted_segments >= MAX_LOWPOLY_WIREFRAME_SEGMENTS {
                        break;
                    }
                    let va = face.vertices[i];
                    let vb = face.vertices[(i + 1) % n];
                    let edge = (va.min(vb), va.max(vb));
                    if !seen_edges.insert(edge) {
                        continue;
                    }
                    if let (Some(&pa), Some(&pb)) = (world_verts.get(va), world_verts.get(vb)) {
                        push_line(lines, pa, pb, amber);
                        emitted_segments += 1;
                    }
                }
            }
        }

        for (fi, face) in mesh.faces.iter().enumerate() {
            if emitted_segments >= MAX_LOWPOLY_WIREFRAME_SEGMENTS {
                break;
            }
            if selected_face_idx == Some(fi) {
                continue;
            }
            let n = face.vertices.len();
            for i in 0..n {
                if emitted_segments >= MAX_LOWPOLY_WIREFRAME_SEGMENTS {
                    break;
                }
                let va = face.vertices[i];
                let vb = face.vertices[(i + 1) % n];
                let edge = (va.min(vb), va.max(vb));
                if !seen_edges.insert(edge) {
                    continue;
                }
                if let (Some(&pa), Some(&pb)) = (world_verts.get(va), world_verts.get(vb)) {
                    push_line(lines, pa, pb, effective_wire_color);
                    emitted_segments += 1;
                }
            }
        }
    }
}

fn push_vertex_cross(out: &mut Vec<OverlayVertex>, pos: Vec3, radius: f32, color: [f32; 4]) {
    if !pos.is_finite() || !radius.is_finite() || radius <= 1e-5 {
        return;
    }
    push_line(out, pos - Vec3::X * radius, pos + Vec3::X * radius, color);
    push_line(out, pos - Vec3::Y * radius, pos + Vec3::Y * radius, color);
    push_line(out, pos - Vec3::Z * radius, pos + Vec3::Z * radius, color);
}

fn push_vertex_octahedron(out: &mut Vec<OverlayVertex>, pos: Vec3, radius: f32, color: [f32; 4]) {
    if !pos.is_finite() || !radius.is_finite() || radius <= 1e-5 {
        return;
    }
    let px = pos + Vec3::X * radius;
    let nx = pos - Vec3::X * radius;
    let py = pos + Vec3::Y * radius;
    let ny = pos - Vec3::Y * radius;
    let pz = pos + Vec3::Z * radius;
    let nz = pos - Vec3::Z * radius;
    for tip in [py, ny] {
        for ring in [px, nx, pz, nz] {
            push_line(out, tip, ring, color);
        }
    }
    push_line(out, px, pz, color);
    push_line(out, pz, nx, color);
    push_line(out, nx, nz, color);
    push_line(out, nz, px, color);
}

#[allow(clippy::too_many_arguments)]
fn append_edit_mode_sub_element_overlays(
    scene: &SceneState,
    node_id: NodeId,
    mesh: &tessel_core::PolyMesh,
    world_verts: &[Vec3],
    lines: &mut Vec<OverlayVertex>,
    seen_edges: &mut HashSet<(usize, usize)>,
    emitted_segments: &mut usize,
    amber: [f32; 4],
) {
    let mut wmin = Vec3::splat(f32::INFINITY);
    let mut wmax = Vec3::splat(f32::NEG_INFINITY);
    for &p in world_verts {
        if p.is_finite() {
            wmin = wmin.min(p);
            wmax = wmax.max(p);
        }
    }
    let diag = if wmin.is_finite() && wmax.is_finite() {
        (wmax - wmin).length().max(0.1)
    } else {
        1.0
    };
    let vtx_radius = (diag * 0.015).clamp(0.012, 0.065);
    let selected_amber = [1.0, 0.62, 0.16, 1.0];
    let selected_core = [1.0, 0.94, 0.58, 1.0];
    let mirror_cyan = [0.32, 0.86, 0.98, 0.88];
    let unselected_vtx = [0.76, 0.82, 0.92, 0.78];

    match scene.mesh_sub_element_mode {
        SubElementMode::Vertex => {
            let mut selected_set = HashSet::new();
            for &vid in &scene.mesh_selection.vertices {
                if let Some(&pos) = world_verts.get(vid.0) {
                    selected_set.insert(vid.0);
                    push_vertex_octahedron(lines, pos, vtx_radius * 1.45, selected_amber);
                    push_vertex_cross(lines, pos, vtx_radius * 0.85, selected_core);
                }
            }
            if scene.lowpoly_mirror_x {
                let mut mirror_drawn = HashSet::new();
                for &vid in &scene.mesh_selection.vertices {
                    if let Some(mi) = tessel_core::find_mirror_x_vertex(mesh, vid.0) {
                        if !selected_set.contains(&mi) && mirror_drawn.insert(mi) {
                            if let Some(&pos) = world_verts.get(mi) {
                                push_vertex_octahedron(lines, pos, vtx_radius * 1.2, mirror_cyan);
                            }
                        }
                    }
                }
            }
            let total_verts = world_verts.len();
            let stride = (total_verts / MAX_EDIT_VERTEX_MARKERS).max(1);
            let mut drawn = 0usize;
            for (vi, &pos) in world_verts.iter().enumerate().step_by(stride) {
                if drawn >= MAX_EDIT_VERTEX_MARKERS {
                    break;
                }
                if selected_set.contains(&vi) {
                    continue;
                }
                push_vertex_cross(lines, pos, vtx_radius * 0.75, unselected_vtx);
                drawn += 1;
            }
        }
        SubElementMode::Edge => {
            let mut selected_edge_set: HashSet<EdgeId> = HashSet::new();
            for edge in scene.mesh_selection.resolved_edges(mesh) {
                let key = (edge.0, edge.1);
                selected_edge_set.insert(edge);
                if let (Some(&pa), Some(&pb)) = (world_verts.get(edge.0), world_verts.get(edge.1)) {
                    seen_edges.insert(key);
                    push_line(lines, pa, pb, selected_amber);
                    *emitted_segments += 1;
                    push_vertex_cross(lines, pa, vtx_radius * 0.9, selected_core);
                    push_vertex_cross(lines, pb, vtx_radius * 0.9, selected_core);
                }
            }
            if scene.lowpoly_mirror_x {
                for edge in scene.mesh_selection.resolved_edges(mesh) {
                    if let (Some(ma), Some(mb)) = (
                        tessel_core::find_mirror_x_vertex(mesh, edge.0),
                        tessel_core::find_mirror_x_vertex(mesh, edge.1),
                    ) {
                        if ma != mb {
                            let mirror_e = EdgeId::new(ma, mb);
                            if !selected_edge_set.contains(&mirror_e) {
                                let key = (mirror_e.0, mirror_e.1);
                                if seen_edges.insert(key) {
                                    if let (Some(&pa), Some(&pb)) =
                                        (world_verts.get(mirror_e.0), world_verts.get(mirror_e.1))
                                    {
                                        push_line(lines, pa, pb, mirror_cyan);
                                        *emitted_segments += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        SubElementMode::Face => {
            let selected_faces = scene.mesh_selection.resolved_faces(mesh);
            let selected_face_set: HashSet<usize> = selected_faces.iter().map(|f| f.0).collect();
            let normal_len = (diag * 0.10).clamp(0.08, 0.35);

            for &fid in &selected_faces {
                let Some(face) = mesh.faces.get(fid.0) else {
                    continue;
                };
                let n = face.vertices.len();
                if n < 3 {
                    continue;
                }
                let mut centroid = Vec3::ZERO;
                let mut valid_pts: Vec<Vec3> = Vec::with_capacity(n);
                for &vi in &face.vertices {
                    if let Some(&p) = world_verts.get(vi) {
                        centroid += p;
                        valid_pts.push(p);
                    }
                }
                if valid_pts.len() != n {
                    continue;
                }
                centroid /= n as f32;
                let inset_col = [
                    amber[0],
                    amber[1],
                    amber[2],
                    (amber[3] * 0.72).clamp(0.25, 0.85),
                ];

                for i in 0..n {
                    let va = face.vertices[i];
                    let vb = face.vertices[(i + 1) % n];
                    let edge = (va.min(vb), va.max(vb));
                    if seen_edges.insert(edge) {
                        push_line(lines, valid_pts[i], valid_pts[(i + 1) % n], selected_amber);
                        *emitted_segments += 1;
                    }
                    // Inner inset loop gives unmistakable multi-face highlight against shaded surfaces.
                    let ia = valid_pts[i].lerp(centroid, 0.10);
                    let ib = valid_pts[(i + 1) % n].lerp(centroid, 0.10);
                    push_line(lines, ia, ib, inset_col);
                }
                let face_nrm = (valid_pts[1] - valid_pts[0])
                    .cross(valid_pts[2] - valid_pts[0])
                    .normalize_or_zero();
                if face_nrm.length_squared() > 1e-6 {
                    push_line(
                        lines,
                        centroid,
                        centroid + face_nrm * normal_len,
                        selected_core,
                    );
                }
            }

            if scene.lowpoly_mirror_x {
                let mut mirror_drawn = HashSet::new();
                for &fid in &selected_faces {
                    if let Some(mfid) = tessel_core::find_mirror_x_face(mesh, fid) {
                        if !selected_face_set.contains(&mfid.0) && mirror_drawn.insert(mfid.0) {
                            if let Some(face) = mesh.faces.get(mfid.0) {
                                let n = face.vertices.len();
                                for i in 0..n {
                                    let va = face.vertices[i];
                                    let vb = face.vertices[(i + 1) % n];
                                    let edge = (va.min(vb), va.max(vb));
                                    if seen_edges.insert(edge) {
                                        if let (Some(&pa), Some(&pb)) =
                                            (world_verts.get(va), world_verts.get(vb))
                                        {
                                            push_line(lines, pa, pb, mirror_cyan);
                                            *emitted_segments += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Proportional Editing falloff radius preview rings in 3D space.
    if scene.proportional_edit_enabled {
        if let Some(origin) = scene.active_edit_gizmo_origin() {
            let world_mat = scene.node_world_matrix(node_id);
            let max_scale = world_mat
                .x_axis
                .truncate()
                .length()
                .max(world_mat.y_axis.truncate().length())
                .max(world_mat.z_axis.truncate().length())
                .max(1e-3);
            let world_radius =
                (scene.proportional_edit_radius.clamp(0.05, 50.0) * max_scale).clamp(0.05, 500.0);
            let ring_col = [0.95, 0.72, 0.25, 0.42];
            push_circle_ring(lines, origin, Vec3::X, Vec3::Z, world_radius, 24, ring_col);
            push_circle_ring(lines, origin, Vec3::X, Vec3::Y, world_radius, 24, ring_col);
            push_circle_ring(lines, origin, Vec3::Y, Vec3::Z, world_radius, 24, ring_col);
        }
    }
}

fn push_circle_ring(
    lines: &mut Vec<OverlayVertex>,
    center: Vec3,
    axis_u: Vec3,
    axis_v: Vec3,
    radius: f32,
    segments: usize,
    color: [f32; 4],
) {
    if !center.is_finite() || !radius.is_finite() || radius <= 1e-4 || segments < 3 {
        return;
    }
    let step = std::f32::consts::TAU / segments as f32;
    let mut prev = center + axis_u * radius;
    for i in 1..=segments {
        let angle = step * i as f32;
        let next = center + (axis_u * angle.cos() + axis_v * angle.sin()) * radius;
        push_line(lines, prev, next, color);
        prev = next;
    }
}

fn push_scene_light_gizmo(
    lines: &mut Vec<OverlayVertex>,
    world_mat: glam::Mat4,
    light: &tessel_core::SceneLight,
    is_selected: bool,
) {
    let pos = world_mat.transform_point3(Vec3::ZERO);
    if !pos.is_finite() {
        return;
    }
    let alpha = if !light.enabled {
        0.35
    } else if is_selected {
        1.0
    } else {
        0.85
    };
    let col = if is_selected {
        [
            (light.color[0] * 0.65 + 0.35).clamp(0.0, 1.0),
            (light.color[1] * 0.65 + 0.35).clamp(0.0, 1.0),
            (light.color[2] * 0.65 + 0.35).clamp(0.0, 1.0),
            alpha,
        ]
    } else {
        [
            light.color[0].clamp(0.15, 1.0),
            light.color[1].clamp(0.15, 1.0),
            light.color[2].clamp(0.15, 1.0),
            alpha,
        ]
    };

    let r = if is_selected { 0.18 } else { 0.12 };
    let pts = [
        pos + Vec3::X * r,
        pos - Vec3::X * r,
        pos + Vec3::Y * r,
        pos - Vec3::Y * r,
        pos + Vec3::Z * r,
        pos - Vec3::Z * r,
    ];
    for &tip in &[pts[2], pts[3]] {
        for &ring in &[pts[0], pts[1], pts[4], pts[5]] {
            push_line(lines, tip, ring, col);
        }
    }
    push_line(lines, pts[0], pts[4], col);
    push_line(lines, pts[4], pts[1], col);
    push_line(lines, pts[1], pts[5], col);
    push_line(lines, pts[5], pts[0], col);

    match light.kind {
        tessel_core::SceneLightKind::Point => {
            let ray_in = r * 1.25;
            let ray_out = r * 2.05;
            for axis in [
                Vec3::X,
                Vec3::NEG_X,
                Vec3::Y,
                Vec3::NEG_Y,
                Vec3::Z,
                Vec3::NEG_Z,
            ] {
                push_line(lines, pos + axis * ray_in, pos + axis * ray_out, col);
            }
            if is_selected {
                let preview_r = light.range.clamp(0.35, 8.0);
                let ring_col = [col[0], col[1], col[2], (alpha * 0.40).clamp(0.15, 0.55)];
                push_circle_ring(lines, pos, Vec3::X, Vec3::Z, preview_r, 16, ring_col);
            }
        }
        tessel_core::SceneLightKind::Spot => {
            let dir = tessel_core::light_direction_from_world_matrix(world_mat);
            let ref_up = if dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
            let right = ref_up.cross(dir).normalize_or_zero();
            let up = dir.cross(right).normalize_or_zero();
            let arrow_len = if is_selected { 0.85 } else { 0.55 };
            let tip = pos + dir * arrow_len;
            push_line(lines, pos, tip, col);
            let head = arrow_len * 0.16;
            push_line(lines, tip, tip - dir * head + right * (head * 0.55), col);
            push_line(lines, tip, tip - dir * head - right * (head * 0.55), col);

            let cone_len = arrow_len * 0.85;
            let outer_rad = cone_len * light.outer_cone_deg.clamp(1.0, 75.0).to_radians().tan();
            let center = pos + dir * cone_len;
            for radial in [right, up, -right, -up] {
                push_line(lines, pos, center + radial * outer_rad, col);
            }
            push_circle_ring(lines, center, right, up, outer_rad, 12, col);
            if is_selected && light.inner_cone_deg > 0.5 {
                let inner_rad = cone_len
                    * light
                        .inner_cone_deg
                        .min(light.outer_cone_deg)
                        .clamp(0.5, 74.0)
                        .to_radians()
                        .tan();
                let inner_col = [col[0], col[1], col[2], (alpha * 0.60).clamp(0.20, 0.75)];
                push_circle_ring(lines, center, right, up, inner_rad, 12, inner_col);
            }
        }
        tessel_core::SceneLightKind::Rim => {
            let dir = tessel_core::light_direction_from_world_matrix(world_mat);
            let ref_up = if dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
            let right = ref_up.cross(dir).normalize_or_zero();
            let up = dir.cross(right).normalize_or_zero();
            let arrow_len = if is_selected { 0.80 } else { 0.52 };
            let tip = pos + dir * arrow_len;
            push_line(lines, pos, tip, col);
            let head = arrow_len * 0.16;
            push_line(lines, tip, tip - dir * head + right * (head * 0.55), col);
            push_line(lines, tip, tip - dir * head - right * (head * 0.55), col);

            // Twin grazing-rim crescent arcs flanking the emitter plane.
            let arc_r = if is_selected { 0.34 } else { 0.24 };
            let back = pos - dir * (r * 0.5);
            for sign in [-1.0_f32, 1.0_f32] {
                let a0 = back + right * (sign * arc_r) + up * (arc_r * 0.65);
                let a1 = back + right * (sign * arc_r * 1.18);
                let a2 = back + right * (sign * arc_r) - up * (arc_r * 0.65);
                push_line(lines, a0, a1, col);
                push_line(lines, a1, a2, col);
                push_line(lines, a1, a1 + dir * (arrow_len * 0.45), col);
            }
        }
    }
}

fn push_decal_gizmo(
    lines: &mut Vec<OverlayVertex>,
    world_mat: glam::Mat4,
    decal: &tessel_core::DecalNode,
    is_selected: bool,
) {
    let ext = Vec3::from_array(decal.box_extents).max(Vec3::splat(0.01));
    let col = if is_selected {
        [0.95, 0.72, 0.25, 0.95]
    } else if !decal.enabled {
        [0.45, 0.50, 0.58, 0.30]
    } else {
        [0.35, 0.85, 0.72, 0.55]
    };
    let corners = [
        world_mat.transform_point3(Vec3::new(-ext.x, -ext.y, -ext.z)),
        world_mat.transform_point3(Vec3::new(ext.x, -ext.y, -ext.z)),
        world_mat.transform_point3(Vec3::new(ext.x, ext.y, -ext.z)),
        world_mat.transform_point3(Vec3::new(-ext.x, ext.y, -ext.z)),
        world_mat.transform_point3(Vec3::new(-ext.x, -ext.y, ext.z)),
        world_mat.transform_point3(Vec3::new(ext.x, -ext.y, ext.z)),
        world_mat.transform_point3(Vec3::new(ext.x, ext.y, ext.z)),
        world_mat.transform_point3(Vec3::new(-ext.x, ext.y, ext.z)),
    ];
    if !corners.iter().all(|c| c.is_finite()) {
        return;
    }
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in EDGES {
        push_line(lines, corners[a], corners[b], col);
    }

    // Projection depth axis (-Z into surface) & outward normal arrow (+Z).
    let front_center = world_mat.transform_point3(Vec3::new(0.0, 0.0, ext.z));
    let back_center = world_mat.transform_point3(Vec3::new(0.0, 0.0, -ext.z));
    push_line(lines, front_center, back_center, col);

    let normal_stem = if is_selected { 0.35 } else { 0.22 };
    let normal_tip = world_mat.transform_point3(Vec3::new(0.0, 0.0, ext.z + normal_stem));
    let normal_col = if is_selected {
        [0.40, 0.90, 1.0, 1.0]
    } else {
        col
    };
    push_line(lines, front_center, normal_tip, normal_col);
    let head = normal_stem * 0.30;
    let wing_a =
        world_mat.transform_point3(Vec3::new(head * 0.55, 0.0, ext.z + normal_stem - head));
    let wing_b =
        world_mat.transform_point3(Vec3::new(-head * 0.55, 0.0, ext.z + normal_stem - head));
    push_line(lines, normal_tip, wing_a, normal_col);
    push_line(lines, normal_tip, wing_b, normal_col);

    if is_selected {
        let tick = 0.07;
        // +X Width handle crosshair (red)
        let hx = world_mat.transform_point3(Vec3::new(ext.x, 0.0, 0.0));
        let hx_u = world_mat.transform_vector3(Vec3::Y).normalize_or_zero() * tick;
        let hx_v = world_mat.transform_vector3(Vec3::Z).normalize_or_zero() * tick;
        push_line(lines, hx - hx_u, hx + hx_u, [0.95, 0.30, 0.30, 1.0]);
        push_line(lines, hx - hx_v, hx + hx_v, [0.95, 0.30, 0.30, 1.0]);
        // +Y Height handle crosshair (green)
        let hy = world_mat.transform_point3(Vec3::new(0.0, ext.y, 0.0));
        let hy_u = world_mat.transform_vector3(Vec3::X).normalize_or_zero() * tick;
        let hy_v = world_mat.transform_vector3(Vec3::Z).normalize_or_zero() * tick;
        push_line(lines, hy - hy_u, hy + hy_u, [0.30, 0.92, 0.42, 1.0]);
        push_line(lines, hy - hy_v, hy + hy_v, [0.30, 0.92, 0.42, 1.0]);
        // -Z Depth handle crosshair (cyan)
        let hz_u = world_mat.transform_vector3(Vec3::X).normalize_or_zero() * tick;
        let hz_v = world_mat.transform_vector3(Vec3::Y).normalize_or_zero() * tick;
        push_line(
            lines,
            back_center - hz_u,
            back_center + hz_u,
            [0.32, 0.78, 1.0, 1.0],
        );
        push_line(
            lines,
            back_center - hz_v,
            back_center + hz_v,
            [0.32, 0.78, 1.0, 1.0],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tessel_core::{Command, FaceId, HistoryStack, PaletteIndex, PolyMesh, PrimitiveKind};

    #[test]
    fn lowpoly_wireframe_deduplicates_shared_edges_and_highlights_selected_face() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Poly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "BoxA".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let box_id = scene.selected_node.unwrap();
        scene.select_face_ui(Some(FaceId(0)));

        let mut lines = Vec::new();
        let amber = [1.0, 0.5, 0.0, 1.0];
        let wire = [0.8, 0.8, 0.8, 0.5];
        append_lowpoly_wireframe_lines(&scene, &mut lines, amber, wire);

        // A cube has 6 quad faces (24 half-edges) -> 12 unique undirected edges = 24 vertices.
        assert_eq!(lines.len(), 24, "12 unique cube edges = 24 line vertices");
        let amber_verts = lines.iter().filter(|v| v.color == amber).count();
        assert_eq!(
            amber_verts, 8,
            "selected quad face has 4 edges = 8 amber vertices"
        );
        let _ = box_id;
    }

    #[test]
    fn lowpoly_wireframe_dense_scene_uses_selected_subtree_only_and_caps_segment_budget() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Poly))
            .unwrap();

        // Create a small selected cube (6 faces) and a dense background mesh (> 512 faces).
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "SelectedHero".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let hero_id = scene.selected_node.unwrap();

        let dense_id = scene.allocate_node_id();
        scene.nodes.insert(
            dense_id,
            tessel_core::SceneNode {
                id: dense_id,
                name: "DenseBackdrop".into(),
                kind: tessel_core::NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: tessel_core::Transform::default(),
            },
        );
        let mut dense_mesh = PolyMesh::new();
        for i in 0..700 {
            let x = i as f32 * 0.1;
            let base = dense_mesh.vertices.len();
            dense_mesh.vertices.push(glam::Vec3::new(x, 0.0, 0.0));
            dense_mesh
                .vertices
                .push(glam::Vec3::new(x + 0.05, 0.0, 0.0));
            dense_mesh.vertices.push(glam::Vec3::new(x, 0.05, 0.0));
            dense_mesh.faces.push(tessel_core::Face::new(
                vec![base, base + 1, base + 2],
                PaletteIndex::DEFAULT_ACTIVE,
            ));
        }
        scene.lowpoly_meshes.insert(dense_id, Arc::new(dense_mesh));
        scene.selected_node = Some(hero_id);

        let mut lines = Vec::new();
        append_lowpoly_wireframe_lines(
            &scene,
            &mut lines,
            [1.0, 0.5, 0.0, 1.0],
            [0.8, 0.8, 0.8, 0.5],
        );
        // Only SelectedHero (12 unique edges = 24 vertices) must be emitted, skipping DenseBackdrop.
        assert_eq!(lines.len(), 24);

        // When nothing is selected, total segments must still be bounded by MAX_LOWPOLY_WIREFRAME_SEGMENTS.
        scene.selected_node = None;
        let huge_id = scene.allocate_node_id();
        scene.nodes.insert(
            huge_id,
            tessel_core::SceneNode {
                id: huge_id,
                name: "HugeUnselected".into(),
                kind: tessel_core::NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: tessel_core::Transform::default(),
            },
        );
        let mut huge_mesh = PolyMesh::new();
        for i in 0..5_000 {
            let x = i as f32 * 0.1;
            let base = huge_mesh.vertices.len();
            huge_mesh.vertices.push(glam::Vec3::new(x, 1.0, 0.0));
            huge_mesh.vertices.push(glam::Vec3::new(x + 0.05, 1.0, 0.0));
            huge_mesh.vertices.push(glam::Vec3::new(x, 1.05, 0.0));
            huge_mesh.faces.push(tessel_core::Face::new(
                vec![base, base + 1, base + 2],
                PaletteIndex::DEFAULT_ACTIVE,
            ));
        }
        scene.lowpoly_meshes.insert(huge_id, Arc::new(huge_mesh));

        let mut budgeted_lines = Vec::new();
        append_lowpoly_wireframe_lines(
            &scene,
            &mut budgeted_lines,
            [1.0, 0.5, 0.0, 1.0],
            [0.8, 0.8, 0.8, 0.5],
        );
        assert_eq!(budgeted_lines.len(), MAX_LOWPOLY_WIREFRAME_SEGMENTS * 2);
    }

    #[test]
    fn ux1_push_move_gizmo_emits_axis_arrows_and_planar_squares() {
        let mut lines = Vec::new();
        push_move_gizmo(&mut lines, Vec3::ZERO, Some(GizmoAxis::XZ), GIZMO_AXIS_LEN);
        // 3 axes * (1 shaft + 4 arrowhead fins) = 15 segments (30 verts)
        // 3 planes * (4 border + 2 diagonal hatch) = 18 segments (36 verts)
        assert_eq!(lines.len(), 66);
        let highlight = [1.0, 0.92, 0.40, 1.0];
        assert!(lines.iter().any(|v| v.color == highlight));
    }

    #[test]
    fn ux2_push_scene_light_gizmo_emits_distinct_point_spot_and_rim_wireframes() {
        let mat = glam::Mat4::from_translation(Vec3::new(1.0, 2.0, 0.0));

        let mut point_unsel = Vec::new();
        let point = tessel_core::SceneLight::default_for_kind(tessel_core::SceneLightKind::Point);
        push_scene_light_gizmo(&mut point_unsel, mat, &point, false);
        // Octahedron (12 segs) + 6 star rays = 18 segs = 36 verts
        assert_eq!(point_unsel.len(), 36);

        let mut point_sel = Vec::new();
        push_scene_light_gizmo(&mut point_sel, mat, &point, true);
        // Selected point adds a 16-segment range ring (+32 verts)
        assert_eq!(point_sel.len(), 68);

        let mut spot_sel = Vec::new();
        let spot = tessel_core::SceneLight::default_for_kind(tessel_core::SceneLightKind::Spot);
        push_scene_light_gizmo(&mut spot_sel, mat, &spot, true);
        // Octahedron (12) + arrow (1) + arrowhead (2) + 4 cone ribs + 12 outer ring + 12 inner ring = 43 segs = 86 verts
        assert_eq!(spot_sel.len(), 86);

        let mut rim_unsel = Vec::new();
        let rim = tessel_core::SceneLight::default_for_kind(tessel_core::SceneLightKind::Rim);
        push_scene_light_gizmo(&mut rim_unsel, mat, &rim, false);
        // Octahedron (12) + arrow (1) + arrowhead (2) + 6 grazing arc segments = 21 segs = 42 verts
        assert_eq!(rim_unsel.len(), 42);
    }

    #[test]
    fn ux2_push_decal_gizmo_emits_projection_box_normal_arrow_and_selected_handles() {
        let mat = glam::Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0));
        let decal = tessel_core::DecalNode::default();

        let mut unsel = Vec::new();
        push_decal_gizmo(&mut unsel, mat, &decal, false);
        // 12 box edges + 1 projection ray + 1 outward normal stem + 2 normal arrowhead fins = 16 segs = 32 verts
        assert_eq!(unsel.len(), 32);

        let mut sel = Vec::new();
        push_decal_gizmo(&mut sel, mat, &decal, true);
        // Selected adds 3 color-coded extent handle crosshairs (+6 segs = +12 verts)
        assert_eq!(sel.len(), 44);
    }

    #[test]
    fn ux3_edit_mode_emits_vertex_edge_and_face_highlights_mirror_x_and_proportional_rings() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Poly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "EditCube".into(),
                    kind: PrimitiveKind::Cube,
                    size: 2.0,
                    material: PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let amber = [0.90, 0.54, 0.24, 0.95];
        let wire = [0.85, 0.76, 0.70, 0.45];
        let sel_amber = [1.0, 0.62, 0.16, 1.0];
        let mirror_cyan = [0.32, 0.86, 0.98, 0.88];

        assert!(scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Edit));
        scene.lowpoly_mirror_x = true;
        scene.proportional_edit_enabled = true;
        scene.proportional_edit_radius = 1.0;

        // 1. Vertex mode highlights selected vertex, mirror twin, unselected vertices, and proportional rings.
        scene.set_sub_element_mode(SubElementMode::Vertex);
        scene.select_vertex_ui(tessel_core::VertexId(0), false);
        let mut vtx_lines = Vec::new();
        append_lowpoly_wireframe_lines(&scene, &mut vtx_lines, amber, wire);
        assert!(vtx_lines.iter().any(|v| v.color == sel_amber));
        assert!(vtx_lines.iter().any(|v| v.color == mirror_cyan));
        assert!(
            vtx_lines
                .iter()
                .any(|v| v.color == [0.95, 0.72, 0.25, 0.42]),
            "proportional falloff rings must be emitted"
        );

        // 2. Edge mode highlights selected edge and mirrored edge.
        scene.set_sub_element_mode(SubElementMode::Edge);
        let nid = scene.selected_node.unwrap();
        let first_edge = tessel_core::mesh_unique_edges(&scene.lowpoly_meshes[&nid])[0];
        scene.select_edge_ui(first_edge, false);
        let mut edge_lines = Vec::new();
        append_lowpoly_wireframe_lines(&scene, &mut edge_lines, amber, wire);
        assert!(edge_lines.iter().any(|v| v.color == sel_amber));

        // 3. Face mode highlights multi-selected faces with inner inset & normal tick.
        scene.set_sub_element_mode(SubElementMode::Face);
        scene.select_face_multi_ui(FaceId(0), false);
        scene.select_face_multi_ui(FaceId(1), true);
        let mut face_lines = Vec::new();
        append_lowpoly_wireframe_lines(&scene, &mut face_lines, amber, wire);
        assert!(face_lines.iter().any(|v| v.color == sel_amber));
        assert!(
            face_lines.len() > 24,
            "inset + normal + proportional rings expand segment count"
        );
    }

    #[test]
    fn arp3_light_gizmos_toggle_gates_scene_light_wireframes() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::AddLightNode {
                    name: "KeyPoint".into(),
                    light: tessel_core::SceneLight::default_for_kind(
                        tessel_core::SceneLightKind::Point,
                    ),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
        let mut enabled_lines = Vec::new();
        append_scene_light_gizmos(&scene, true, &mut enabled_lines);
        assert!(
            !enabled_lines.is_empty(),
            "light gizmos must emit wireframe vertices when show_light_gizmos is true"
        );

        let mut disabled_lines = Vec::new();
        append_scene_light_gizmos(&scene, false, &mut disabled_lines);
        assert!(
            disabled_lines.is_empty(),
            "light gizmos must emit 0 wireframe vertices when show_light_gizmos is false"
        );
    }

    #[test]
    fn arp3_poly_face_normal_handle_emits_extrude_and_inset_wireframes() {
        let mut extrude_lines = Vec::new();
        push_poly_face_normal_handle(
            &mut extrude_lines,
            PolyFaceHandleOverlay {
                origin: [0.0, 1.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                is_inset: false,
                active: false,
            },
            GIZMO_AXIS_LEN,
        );
        // 2 base cross + 1 shaft + 4 arrowhead fins + 4 collar edges = 11 segments = 22 verts
        assert_eq!(extrude_lines.len(), 22);

        let mut inset_lines = Vec::new();
        push_poly_face_normal_handle(
            &mut inset_lines,
            PolyFaceHandleOverlay {
                origin: [0.0, 1.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                is_inset: true,
                active: true,
            },
            GIZMO_AXIS_LEN,
        );
        // 2 base cross + 1 stem + 4 diamond edges + 4 inward ticks = 11 segments = 22 verts
        assert_eq!(inset_lines.len(), 22);
        assert!(inset_lines
            .iter()
            .any(|v| v.color == [1.0, 0.92, 0.40, 1.0]));

        // Degenerate zero normal is safely ignored without NaN.
        let mut zero_lines = Vec::new();
        push_poly_face_normal_handle(
            &mut zero_lines,
            PolyFaceHandleOverlay {
                origin: [0.0, 0.0, 0.0],
                normal: [0.0, 0.0, 0.0],
                is_inset: false,
                active: false,
            },
            GIZMO_AXIS_LEN,
        );
        assert!(zero_lines.is_empty());
    }

    #[test]
    fn dp1_vx03_transformed_wire_box_applies_world_matrix() {
        let mut lines = Vec::new();
        let mat = glam::Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            glam::Quat::IDENTITY,
            Vec3::new(10.0, 5.0, -3.0),
        );
        push_transformed_wire_box(
            &mut lines,
            mat,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 1.0, 1.0),
            [1.0, 0.5, 0.2, 1.0],
        );
        assert_eq!(lines.len(), 24);
        let min_x = lines
            .iter()
            .map(|v| v.position[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = lines
            .iter()
            .map(|v| v.position[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = lines
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = lines
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_z = lines
            .iter()
            .map(|v| v.position[2])
            .fold(f32::INFINITY, f32::min);
        let max_z = lines
            .iter()
            .map(|v| v.position[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((min_x - 10.0).abs() < 1e-4 && (max_x - 12.0).abs() < 1e-4);
        assert!((min_y - 5.0).abs() < 1e-4 && (max_y - 7.0).abs() < 1e-4);
        assert!((min_z - (-3.0)).abs() < 1e-4 && (max_z - (-1.0)).abs() < 1e-4);
    }
}
