use std::collections::{BTreeMap, HashSet};

use tessel_core::{
    AppMode, ChunkCoord, NodeId, PixelDirtyQuery, SceneState, ViewportShadingMode, VoxelCoord,
    PIXEL_TILE_SIZE,
};

use crate::arena::GroupArenaKey;
use crate::camera::GizmoAxis;
use crate::mesh_pass::CustomMeshUpload;
use crate::shadow_pass::ShadowUniform;
use crate::vertex::{GpuModelMatrix, InstanceRaw};

use super::cache::{
    hash_camera_3d, hash_edit_overlay_state, hash_onion_settings, hash_palette_rgba,
    hash_palette_transmission, hash_rig_skin_config, PixelUploadState,
};
use super::{SyncBudgetReport, ViewportRenderer};

pub(super) struct ArenaVoxelEntry {
    pub(super) node_id: NodeId,
    pub(super) chunks: Vec<ChunkCoord>,
    pub(super) node_mat: glam::Mat4,
    pub(super) is_static_batchable: bool,
    pub(super) instance_start: u32,
    pub(super) instance_count: u32,
    pub(super) double_sided: bool,
    pub(super) cast_shadow: bool,
    pub(super) clay_tint: [u8; 4],
    pub(super) structural_flags: u32,
}

pub(super) struct ArenaLowPolyEntry {
    pub(super) leader_node_id: NodeId,
    pub(super) node_mat: glam::Mat4,
    pub(super) is_static_batchable: bool,
    pub(super) instance_start: u32,
    pub(super) instance_count: u32,
    pub(super) double_sided: bool,
    pub(super) material_double_sided: bool,
    pub(super) cast_shadow: bool,
    pub(super) clay_tint: [u8; 4],
    pub(super) structural_flags: u32,
}

#[derive(Default)]
pub(super) struct GroupArenaPlan {
    pub(super) voxel_nodes: Vec<ArenaVoxelEntry>,
    pub(super) palette_meshes: Vec<ArenaLowPolyEntry>,
}

pub(super) type RigPoseMatPair = (
    BTreeMap<tessel_core::BoneId, glam::Mat4>,
    BTreeMap<tessel_core::BoneId, glam::Mat4>,
);

pub(super) struct RigSkinEntry {
    pub(super) solver: tessel_core::AutoSkinSolver,
    pub(super) bone_offset: u16,
    pub(super) config_hash: u64,
}

pub(super) struct Sync3DFrameState<'a> {
    pub(super) scene: &'a SceneState,
    pub(super) rig_skins: BTreeMap<Option<&'a str>, RigSkinEntry>,
    pub(super) skin_mats: Vec<glam::Mat4>,
    pub(super) palette_trans_hash: u64,
    pub(super) need_outline_normals: bool,
    pub(super) identity_instance_start: u32,
    pub(super) rig_pose_mats: BTreeMap<Option<&'a str>, RigPoseMatPair>,
    pub(super) cached_world_table: Option<&'a tessel_core::WorldMatrixTable>,
    pub(super) live_skin_ids: HashSet<u64>,
    pub(super) arena_plans: BTreeMap<GroupArenaKey, GroupArenaPlan>,
    pub(super) group_world_bounds: BTreeMap<GroupArenaKey, ([f32; 3], [f32; 3])>,
    pub(super) custom_items: Vec<CustomMeshUpload<'a>>,
    pub(super) scene_bounds: ([f32; 3], [f32; 3]),
    pub(super) static_batch_count: usize,
    pub(super) static_batched_mesh_count: usize,
}

impl<'a> Sync3DFrameState<'a> {
    pub(super) fn is_visible(&self, node_id: NodeId) -> bool {
        if !self.scene.is_node_payload_loaded(node_id)
            || !self.scene.is_node_visible_under_solo(node_id)
        {
            return false;
        }
        if let Some(sc_vis) = self.scene.effective_scenario_visibility_for_node(node_id) {
            if !sc_vis {
                return false;
            }
        }
        let mut curr = Some(node_id);
        let mut visited = 0usize;
        while let Some(nid) = curr {
            if visited >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
                break;
            }
            visited += 1;
            let vis = self
                .scene
                .effective_node_visibility_override(nid)
                .unwrap_or_else(|| {
                    self.scene
                        .nodes
                        .get(&nid)
                        .map(|n| n.visible)
                        .unwrap_or(true)
                });
            if !vis {
                return false;
            }
            curr = self.scene.nodes.get(&nid).and_then(|n| n.parent);
        }
        true
    }

    pub(super) fn effective_node_world(&self, node_id: NodeId) -> (glam::Mat4, bool) {
        if let Some(table) = &self.cached_world_table {
            return (table.matrix_or_identity(node_id), false);
        }
        let Some((rig_key, rig)) = self.scene.rig_for_node(node_id) else {
            return (self.scene.node_world_matrix(node_id), false);
        };
        let Some((world_mats, rest_mats)) = self.rig_pose_mats.get(&rig_key) else {
            return (self.scene.node_world_matrix(node_id), false);
        };
        let mut chain = Vec::new();
        let mut curr = Some(node_id);
        while let Some(nid) = curr {
            if chain.len() >= tessel_core::MAX_NODE_HIERARCHY_DEPTH || chain.contains(&nid) {
                break;
            }
            let Some(node) = self.scene.nodes.get(&nid) else {
                break;
            };
            chain.push(nid);
            curr = node.parent;
        }
        let mut mat = glam::Mat4::IDENTITY;
        let mut overridden = false;
        for nid in chain.into_iter().rev() {
            if let Some(&ps_key) = rig.node_parent_overrides.get(&nid) {
                let base_mat = self.scene.node_world_matrix(nid);
                mat = tessel_core::CharacterRig::compute_node_override_matrix(
                    ps_key, base_mat, world_mats, rest_mats,
                );
                overridden = true;
            } else if let Some(node) = self.scene.nodes.get(&nid) {
                let mut tr = node.transform;
                if let Some(delta) = rig.node_transform_overrides.get(&nid) {
                    tr.translation += delta.translation;
                    tr.rotation = tessel_core::safe_quat_normalize(tr.rotation * delta.rotation);
                    tr.scale *= delta.scale;
                }
                mat *= glam::Mat4::from_scale_rotation_translation(
                    tr.scale,
                    tessel_core::safe_quat_normalize(tr.rotation),
                    tr.translation,
                );
            }
        }
        (mat, overridden)
    }

    pub(super) fn node_rig_skin(
        &self,
        node_id: NodeId,
    ) -> Option<(
        Option<&'a str>,
        &'a tessel_core::CharacterRig,
        &RigSkinEntry,
    )> {
        let (rig_key, rig) = self.scene.should_skin_node_with_active_rig(node_id)?;
        let entry = self.rig_skins.get(&rig_key)?;
        Some((rig_key, rig, entry))
    }

    pub(super) fn skin_mats_slice(&self) -> &[glam::Mat4] {
        &self.skin_mats
    }
}

impl ViewportRenderer {
    pub fn sync_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
    ) {
        self.sync_scene_with_draft(device, queue, scene, hover_voxel, active_gizmo_axis, false);
    }

    /// Synchronizes scene geometry to GPU buffers using the renderer's configured
    /// `gpu_rebuild_budget` (default `<= 32 ref/frame`, `O7`). When `draft_mode` is `true`, forces
    /// 1x MSAA so lightweight offscreen previews skip 4x multisample allocation and resolve overhead.
    pub fn sync_scene_with_draft(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        draft_mode: bool,
    ) {
        let _ = self.sync_scene_with_budget(
            device,
            queue,
            scene,
            hover_voxel,
            active_gizmo_axis,
            draft_mode,
            self.gpu_rebuild_budget,
        );
    }

    /// Synchronizes scene geometry to GPU buffers with an explicit per-frame ref upload budget
    /// (`Some(n)` enforces `<= n` distinct dirty group refs uploaded per frame; `None` uploads all
    /// dirty refs immediately for single-shot offscreen capture) and parallel Rayon meshing (`O7`).
    #[allow(clippy::too_many_arguments)]
    pub fn sync_scene_with_budget(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        draft_mode: bool,
        max_ref_uploads: Option<usize>,
    ) -> SyncBudgetReport {
        self.sync_auxiliary_scene_passes(device, queue, scene);

        let is_pixel_mode = scene.active_mode == AppMode::Pixel && !scene.view_renderer.active;
        let effective_structural_clay =
            scene.studio_render_config.structural_clay_only && !scene.view_renderer.active;
        let requested_msaa = if is_pixel_mode || draft_mode || effective_structural_clay {
            1
        } else {
            scene.npr_look.msaa_samples
        };
        let msaa_changed = if is_pixel_mode {
            false
        } else {
            self.set_sample_count(device, requested_msaa)
        };
        let playback_time_bits = compute_playback_time_bits(scene);
        let shading_needs_outline_changed = (self.last_uploaded_shading_mode
            == ViewportShadingMode::NprSumie)
            != (scene.shading_mode == ViewportShadingMode::NprSumie);
        let view_renderer_changed =
            self.last_uploaded_view_renderer_active != scene.view_renderer.active;
        let dynamic_preview_changed =
            self.last_uploaded_dynamic_preview_gen != self.dynamic_preview_generation;
        let scene_changed = msaa_changed
            || shading_needs_outline_changed
            || view_renderer_changed
            || dynamic_preview_changed
            || self.last_uploaded_scene_uid != scene.scene_uid()
            || self.last_uploaded_revision != scene.revision
            || self.last_playback_time_bits != playback_time_bits
            || scene.dirty_viewport
            || self.pending_gpu_ref_rebuilds > 0;
        let geometry_sync_needed = msaa_changed
            || shading_needs_outline_changed
            || view_renderer_changed
            || dynamic_preview_changed
            || self.last_uploaded_scene_uid != scene.scene_uid()
            || self.last_uploaded_geometry_gen != scene.geometry_gen()
            || self.last_uploaded_transform_gen != scene.transform_gen()
            || self.last_playback_time_bits != playback_time_bits
            || self.pending_gpu_ref_rebuilds > 0;

        if !is_pixel_mode {
            self.sync_overlay_if_needed(
                device,
                queue,
                scene,
                hover_voxel,
                active_gizmo_axis,
                scene_changed,
            );
            self.shrink_pixel_scratches_if_oversized();
        }

        let active_pixel_node = scene.active_pixel_node();
        let pixel_key = (scene.scene_uid(), scene.revision, active_pixel_node);
        let pixel_needs_sync =
            is_pixel_mode && (self.last_pixel_cache_key != Some(pixel_key) || scene.dirty_viewport);
        if !scene_changed && !pixel_needs_sync {
            let report = SyncBudgetReport {
                uploaded_refs: 0,
                pending_refs: self.pending_gpu_ref_rebuilds,
                parallel_meshed_chunks: 0,
                parallel_triangulated_meshes: 0,
            };
            self.last_sync_report = report;
            return report;
        }

        if pixel_needs_sync {
            self.sync_pixel_2d_canvas(device, queue, scene, active_pixel_node);
            self.last_pixel_cache_key = Some(pixel_key);
        }

        if !geometry_sync_needed || is_pixel_mode {
            if !is_pixel_mode && self.pending_gpu_ref_rebuilds == 0 {
                self.last_uploaded_revision = scene.revision;
            }
            let report = SyncBudgetReport {
                uploaded_refs: 0,
                pending_refs: self.pending_gpu_ref_rebuilds,
                parallel_meshed_chunks: 0,
                parallel_triangulated_meshes: 0,
            };
            self.last_sync_report = report;
            return report;
        }

        self.sync_3d_scene(device, queue, scene, playback_time_bits, max_ref_uploads)
    }

    fn sync_auxiliary_scene_passes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
    ) {
        let next_lut_fp = scene
            .color_grading_lut
            .as_ref()
            .map(|lut| lut.fingerprint());
        if next_lut_fp != self.last_lut_fingerprint {
            self.post_process_pass.set_color_grading_lut(
                device,
                queue,
                scene.color_grading_lut.as_deref(),
                &self.hdr_color_view,
                self.ssao_pass.output_view(),
                self.ssao_pass.depth_color_view(),
            );
            self.last_lut_fingerprint = next_lut_fp;
            self.last_rendered_frame_key.set(None);
        }
        if self.decal_pass.sync_scene_textures(device, queue, scene) {
            self.last_rendered_frame_key.set(None);
        }
        if self
            .reference_plane_pass
            .sync_planes(device, queue, &scene.reference_planes)
        {
            self.last_rendered_frame_key.set(None);
        }
    }

    fn sync_overlay_if_needed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        scene_changed: bool,
    ) {
        let hover_changed = self.last_hover_voxel != hover_voxel;
        let gizmo_changed = self.last_gizmo_axis != active_gizmo_axis
            || self.last_gizmo_mode != self.gizmo_mode
            || self.last_show_gizmo != self.show_gizmo
            || self.last_show_light_gizmos != self.show_light_gizmos
            || self.last_gizmo_origin_override != self.gizmo_origin_override
            || self.last_poly_face_handle != self.poly_face_handle;
        let ghost_changed = self.last_placement_ghost != self.placement_ghost;
        let capsule_changed = self.last_walkthrough_capsule != self.walkthrough_capsule;
        let char_overlay_changed = self.last_character_overlay != self.character_overlay;
        let light_angles = (scene.light_azimuth, scene.light_elevation);
        let light_changed = self.last_light_angles != light_angles;
        let edit_overlay_hash = hash_edit_overlay_state(scene);
        let edit_overlay_changed = self.last_edit_overlay_hash != edit_overlay_hash;
        let overlay_camera_hash = hash_camera_3d(&self.overlay_camera);
        let overlay_camera_changed = (self.show_gizmo
            || self.poly_face_handle.is_some()
            || self.character_overlay.ik_target.is_some()
            || self.character_overlay.ik_pole.is_some())
            && self.last_overlay_camera_hash != overlay_camera_hash;

        if !(scene_changed
            || hover_changed
            || gizmo_changed
            || ghost_changed
            || capsule_changed
            || char_overlay_changed
            || light_changed
            || edit_overlay_changed
            || overlay_camera_changed)
        {
            return;
        }
        self.overlay_pass.update_lines(
            device,
            queue,
            scene,
            &self.overlay_camera,
            hover_voxel,
            active_gizmo_axis,
            self.gizmo_mode,
            self.show_gizmo,
            self.show_light_gizmos,
            self.gizmo_origin_override,
            self.placement_ghost,
            self.poly_face_handle,
            self.walkthrough_capsule,
            self.character_overlay,
        );
        self.last_hover_voxel = hover_voxel;
        self.last_gizmo_axis = active_gizmo_axis;
        self.last_gizmo_mode = self.gizmo_mode;
        self.last_show_gizmo = self.show_gizmo;
        self.last_show_light_gizmos = self.show_light_gizmos;
        self.last_gizmo_origin_override = self.gizmo_origin_override;
        self.last_placement_ghost = self.placement_ghost;
        self.last_poly_face_handle = self.poly_face_handle;
        self.last_walkthrough_capsule = self.walkthrough_capsule;
        self.last_character_overlay = self.character_overlay;
        self.last_light_angles = light_angles;
        self.last_edit_overlay_hash = edit_overlay_hash;
        self.last_overlay_camera_hash = overlay_camera_hash;
        self.overlay_generation = self.overlay_generation.saturating_add(1);
    }

    fn shrink_pixel_scratches_if_oversized(&mut self) {
        const SHRINK_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
        for buf in [
            &mut self.scratch_pixel_rgba,
            &mut self.scratch_onion_rgba,
            &mut self.scratch_onion_accum,
        ] {
            if buf.capacity() > SHRINK_THRESHOLD_BYTES {
                buf.clear();
                buf.shrink_to_fit();
            }
        }
    }

    fn sync_pixel_2d_canvas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        active_pixel_node: Option<NodeId>,
    ) {
        const SHRINK_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
        let Some((node_id, canvas)) =
            active_pixel_node.and_then(|id| scene.pixel_canvases.get(&id).map(|c| (id, c)))
        else {
            self.has_active_pixel_canvas = false;
            self.last_pixel_upload_state = None;
            self.last_pixel_dirty_seq = 0;
            self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
            self.shrink_pixel_scratches_if_oversized();
            return;
        };

        let cur_state = PixelUploadState {
            scene_uid: scene.scene_uid(),
            tracker_uid: canvas.dirty_tracker_uid(),
            node_id,
            width: canvas.width,
            height: canvas.height,
            active_frame: canvas.active_frame,
            onion_skin: canvas.onion_skin,
            onion_hash: hash_onion_settings(canvas.onion_skin_settings),
            palette_hash: hash_palette_rgba(&scene.palette),
        };
        let same_canvas_state = self.last_pixel_upload_state == Some(cur_state);
        let dirty_query = if same_canvas_state && self.has_active_pixel_canvas {
            canvas.dirty_since(self.last_pixel_dirty_seq)
        } else {
            PixelDirtyQuery::Full
        };
        let total_area = u64::from(canvas.width) * u64::from(canvas.height);

        match dirty_query {
            PixelDirtyQuery::Clean => {}
            PixelDirtyQuery::Rect(rect) if rect.area().saturating_mul(2) < total_area => {
                let mut upload_ok = true;
                for tile in rect.split_into_tiles(PIXEL_TILE_SIZE) {
                    canvas.composite_viewport_rgba_rect_with_scratches(
                        tile,
                        &scene.palette,
                        &mut self.scratch_pixel_rgba,
                        &mut self.scratch_onion_rgba,
                        &mut self.scratch_onion_accum,
                    );
                    if let Err(err) = self.pixel_pass.upload_canvas_region(
                        queue,
                        tile.x,
                        tile.y,
                        tile.width,
                        tile.height,
                        &self.scratch_pixel_rgba,
                    ) {
                        tracing::warn!(error = %err, "Skipping partial pixel tile GPU upload");
                        upload_ok = false;
                        break;
                    }
                }
                if upload_ok {
                    self.has_active_pixel_canvas = true;
                    self.pixel_partial_upload_count =
                        self.pixel_partial_upload_count.saturating_add(1);
                    self.last_pixel_upload_state = Some(cur_state);
                    self.last_pixel_dirty_seq = canvas.dirty_seq();
                } else {
                    self.has_active_pixel_canvas = false;
                    self.last_pixel_upload_state = None;
                }
                self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
            }
            PixelDirtyQuery::Rect(_) | PixelDirtyQuery::Full => {
                canvas.composite_viewport_rgba_with_scratches(
                    &scene.palette,
                    &mut self.scratch_pixel_rgba,
                    &mut self.scratch_onion_rgba,
                    &mut self.scratch_onion_accum,
                );
                if self.scratch_pixel_rgba.capacity() > SHRINK_THRESHOLD_BYTES
                    && self.scratch_pixel_rgba.len().saturating_mul(4)
                        < self.scratch_pixel_rgba.capacity()
                {
                    self.scratch_pixel_rgba.shrink_to_fit();
                }
                for buf in [&mut self.scratch_onion_rgba, &mut self.scratch_onion_accum] {
                    if !canvas.onion_skin && buf.capacity() > SHRINK_THRESHOLD_BYTES {
                        buf.clear();
                        buf.shrink_to_fit();
                    } else if buf.capacity() > SHRINK_THRESHOLD_BYTES
                        && buf.len().saturating_mul(4) < buf.capacity()
                    {
                        buf.shrink_to_fit();
                    }
                }
                match self.pixel_pass.upload_canvas(
                    device,
                    queue,
                    canvas.width,
                    canvas.height,
                    &self.scratch_pixel_rgba,
                ) {
                    Ok(()) => {
                        self.has_active_pixel_canvas = true;
                        self.pixel_full_upload_count =
                            self.pixel_full_upload_count.saturating_add(1);
                        self.last_pixel_upload_state = Some(cur_state);
                        self.last_pixel_dirty_seq = canvas.dirty_seq();
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "Skipping pixel canvas GPU upload");
                        self.has_active_pixel_canvas = false;
                        self.last_pixel_upload_state = None;
                    }
                }
                self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
            }
        }
    }

    fn sync_3d_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        playback_time_bits: Option<u32>,
        max_ref_uploads: Option<usize>,
    ) -> SyncBudgetReport {
        self.geometry_sync_count = self.geometry_sync_count.saturating_add(1);
        if self.last_uploaded_scene_uid != scene.scene_uid() {
            self.cached_voxel_chunks.clear();
            self.cached_lowpoly_nodes.clear();
            self.cached_pixel_3d_textures.clear();
            self.live_group_world_bounds.clear();
            self.pending_gpu_ref_rebuilds = 0;
            self.mesh_pass.clear_group_arenas();
            self.skinning_pool.retain_ids(&HashSet::new());
        }
        self.last_uploaded_scene_uid = scene.scene_uid();
        self.last_uploaded_shading_mode = scene.shading_mode;
        self.last_uploaded_view_renderer_active = scene.view_renderer.active;
        self.last_playback_time_bits = playback_time_bits;
        self.mesh_pass.upload_palette(queue, &scene.palette);

        let mut rig_skins: BTreeMap<Option<&str>, RigSkinEntry> = BTreeMap::new();
        let mut all_skin_mats: Vec<glam::Mat4> = Vec::new();
        let mut rig_pose_mats: BTreeMap<Option<&str>, RigPoseMatPair> = BTreeMap::new();

        if let Some(rig) = scene.character_rig.as_ref() {
            if let Some(solver) = tessel_core::AutoSkinSolver::from_rig(rig, 1.0) {
                let mats = solver.skin_matrices(rig);
                all_skin_mats.extend_from_slice(&mats);
                rig_skins.insert(
                    None,
                    RigSkinEntry {
                        solver,
                        bone_offset: 0,
                        config_hash: hash_rig_skin_config(Some(rig)),
                    },
                );
            }
            if !rig.node_parent_overrides.is_empty() {
                rig_pose_mats.insert(None, (rig.world_pose_matrices(), rig.world_rest_matrices()));
            }
        }
        for (rig_id, scoped) in &scene.scoped_rigs {
            if let Some(solver) = tessel_core::AutoSkinSolver::from_rig(&scoped.rig, 1.0) {
                if let Ok(bone_offset) = u16::try_from(all_skin_mats.len()) {
                    let mats = solver.skin_matrices(&scoped.rig);
                    if all_skin_mats.len().saturating_add(mats.len()) <= usize::from(u16::MAX) {
                        all_skin_mats.extend_from_slice(&mats);
                        rig_skins.insert(
                            Some(rig_id.as_str()),
                            RigSkinEntry {
                                solver,
                                bone_offset,
                                config_hash: hash_rig_skin_config(Some(&scoped.rig)),
                            },
                        );
                    }
                }
            }
            if !scoped.rig.node_parent_overrides.is_empty() {
                rig_pose_mats.insert(
                    Some(rig_id.as_str()),
                    (
                        scoped.rig.world_pose_matrices(),
                        scoped.rig.world_rest_matrices(),
                    ),
                );
            }
        }
        if !all_skin_mats.is_empty() {
            self.skinning_pool
                .upload_bone_matrices(device, queue, &all_skin_mats);
        }
        let cached_world_table = rig_pose_mats
            .is_empty()
            .then(|| scene.cached_world_matrices());

        self.scratch_model_matrices.clear();
        self.scratch_instances.clear();
        self.scratch_model_matrices.push(GpuModelMatrix::default());
        self.scratch_instances
            .push(InstanceRaw::identity_with_model(0, [1.0, 1.0, 1.0, 1.0]));

        let mut frame = Sync3DFrameState {
            scene,
            rig_skins,
            skin_mats: all_skin_mats,
            palette_trans_hash: hash_palette_transmission(&scene.palette),
            need_outline_normals: scene.shading_mode == ViewportShadingMode::NprSumie,
            identity_instance_start: 0,
            rig_pose_mats,
            cached_world_table,
            live_skin_ids: HashSet::new(),
            arena_plans: BTreeMap::new(),
            group_world_bounds: BTreeMap::new(),
            custom_items: Vec::new(),
            scene_bounds: ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
            static_batch_count: 0,
            static_batched_mesh_count: 0,
        };

        let parallel_meshed_chunks = self.sync_voxel_volumes(device, queue, &mut frame);
        let parallel_triangulated_meshes = self.sync_poly_meshes(device, queue, &mut frame);
        let prepared_pixel_3d = self.prepare_pixel_3d_quads(&mut frame);

        let effective_budget = max_ref_uploads.unwrap_or(usize::MAX);
        let (uploaded_refs, deferred_refs) = self.finalize_arenas_and_uploads(
            device,
            queue,
            frame,
            prepared_pixel_3d,
            effective_budget,
        );

        self.shadow_pass.update_bounds(
            queue,
            &ShadowUniform::from_bounds_with_env(
                self.scene_bounds.0,
                self.scene_bounds.1,
                &scene.environment,
            ),
        );
        self.pending_gpu_ref_rebuilds = deferred_refs;
        if self.pending_gpu_ref_rebuilds == 0 {
            self.last_uploaded_geometry_gen = scene.geometry_gen();
            self.last_uploaded_transform_gen = scene.transform_gen();
            self.last_uploaded_revision = scene.revision;
        }
        self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
        let report = SyncBudgetReport {
            uploaded_refs,
            pending_refs: deferred_refs,
            parallel_meshed_chunks,
            parallel_triangulated_meshes,
        };
        self.last_sync_report = report;
        report
    }
}

fn compute_playback_time_bits(scene: &SceneState) -> Option<u32> {
    let mut acc: Option<u32> = None;
    let mut mix = |bits: u32| {
        acc = Some(match acc {
            None => bits,
            Some(prev) => prev.rotate_left(7) ^ bits,
        });
    };
    if let Some(r) = scene.character_rig.as_ref() {
        mix(r.playback_time.to_bits());
    }
    for sr in scene.scoped_rigs.values() {
        mix(sr.rig.playback_time.to_bits());
    }
    if !scene.master_sequencer.is_empty() {
        mix(scene.master_sequencer.playback_time.to_bits());
    }
    if scene.scene_animation.has_clips() {
        mix(scene.scene_animation.playback_time.to_bits());
    }
    acc
}
