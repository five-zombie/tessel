use tessel_core::{CullingFrameResult, FrustumPlanes, ViewportShadingMode};

use crate::arena::DrawIndexedIndirectArgs;

use super::{culling_allows_visible, frustum_allows_aabb, MeshPass};

#[derive(Clone, Copy)]
enum DoubleSidedFilter {
    SingleSidedOnly,
    DoubleSidedOnly,
    All,
}

impl DoubleSidedFilter {
    fn matches(self, double_sided: bool) -> bool {
        match self {
            Self::SingleSidedOnly => !double_sided,
            Self::DoubleSidedOnly => double_sided,
            Self::All => true,
        }
    }
}

struct PrepassBucket<'a, 'b> {
    pipeline: &'a wgpu::RenderPipeline,
    prepass_bg: &'a wgpu::BindGroup,
    culling: Option<&'b CullingFrameResult>,
    frustum: Option<&'b FrustumPlanes>,
    double_sided: bool,
    cutout_path: bool,
    prebind: bool,
}

struct OpaqueBucket<'a, 'b> {
    pipeline: &'a wgpu::RenderPipeline,
    shadow_bg: &'a wgpu::BindGroup,
    culling: Option<&'b CullingFrameResult>,
    frustum: Option<&'b FrustumPlanes>,
    ds_filter: DoubleSidedFilter,
    prebind: bool,
    count_frustum_culled: bool,
}

impl MeshPass {
    fn collect_visible_arena_cmds(
        &self,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
        ds_filter: DoubleSidedFilter,
        count_frustum_culled: bool,
    ) -> (std::cell::RefMut<'_, Vec<DrawIndexedIndirectArgs>>, u64) {
        let mut cmds = self.indirect_cmd_scratch.borrow_mut();
        cmds.clear();
        let mut frustum_culled = 0u64;
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            if !frustum_allows_aabb(frustum, arena.world_aabb()) {
                if count_frustum_culled && arena.has_draws() {
                    frustum_culled += 1;
                }
                continue;
            }
            let base_v = arena.vertex_offset() as i32;
            let base_i = arena.index_offset();
            for d in arena.sub_draws() {
                if !ds_filter.matches(d.double_sided) || d.index_count == 0 || d.instance_count == 0
                {
                    continue;
                }
                cmds.push(DrawIndexedIndirectArgs {
                    index_count: d.index_count,
                    instance_count: d.instance_count,
                    first_index: base_i + d.index_start,
                    base_vertex: base_v,
                    first_instance: d.instance_start,
                });
            }
        }
        (cmds, frustum_culled)
    }

    fn draw_prepass_bucket<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        bucket: PrepassBucket<'a, '_>,
    ) {
        let pal_dissolve = self.palette_has_dissolve.get();
        let arena_eligible = if bucket.cutout_path {
            pal_dissolve
        } else {
            !pal_dissolve
        };
        let ds_filter = if bucket.double_sided {
            DoubleSidedFilter::DoubleSidedOnly
        } else {
            DoubleSidedFilter::SingleSidedOnly
        };
        let mut bound = bucket.prebind;
        if bound {
            pass.set_pipeline(bucket.pipeline);
            pass.set_bind_group(0, bucket.prepass_bg, &[]);
            pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
            pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        }

        if arena_eligible {
            let buffers = if bucket.cutout_path {
                self.group_arenas.studio_buffers()
            } else {
                self.group_arenas.structural_buffers()
            };
            if let Some((vb, ib)) = buffers {
                let (cmds, _) = self.collect_visible_arena_cmds(
                    bucket.culling,
                    bucket.frustum,
                    ds_filter,
                    false,
                );
                if !cmds.is_empty() {
                    if !bound {
                        pass.set_pipeline(bucket.pipeline);
                        pass.set_bind_group(0, bucket.prepass_bg, &[]);
                        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                        bound = true;
                    }
                    if bucket.cutout_path {
                        pass.set_bind_group(2, &self.bind_group, &[]);
                    }
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                }
            }
        }

        for draw in &self.textured_draws {
            let is_cutout = draw.has_alpha_mask || draw.has_dissolve;
            if draw.is_glass
                || draw.alpha_blend
                || draw.double_sided != bucket.double_sided
                || is_cutout != bucket.cutout_path
                || draw.instance_count == 0
                || !culling_allows_visible(bucket.culling, &draw.arena_key)
                || !frustum_allows_aabb(bucket.frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound {
                pass.set_pipeline(bucket.pipeline);
                pass.set_bind_group(0, bucket.prepass_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound = true;
            }
            if bucket.cutout_path {
                pass.set_bind_group(2, &draw.bind_group, &[]);
                pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            } else {
                pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            }
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }
    }

    /// Draws all opaque 3D geometry (excluding glass & alpha-blend draws) into a caller-supplied
    /// depth+normal prepass pipeline (used by `SsaoPass`, `C1c`, `AR3.2`), routing alpha-mask &
    /// dissolve draws through the cutout prepass pipeline so foliage/dissolve edges produce exact AO.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_opaque_structural_prepass<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline_culled: &'a wgpu::RenderPipeline,
        pipeline_double_sided: &'a wgpu::RenderPipeline,
        pipeline_cutout: &'a wgpu::RenderPipeline,
        pipeline_cutout_double_sided: &'a wgpu::RenderPipeline,
        prepass_bg: &'a wgpu::BindGroup,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        self.draw_prepass_bucket(
            queue,
            pass,
            PrepassBucket {
                pipeline: pipeline_culled,
                prepass_bg,
                culling,
                frustum,
                double_sided: false,
                cutout_path: false,
                prebind: true,
            },
        );
        self.draw_prepass_bucket(
            queue,
            pass,
            PrepassBucket {
                pipeline: pipeline_double_sided,
                prepass_bg,
                culling,
                frustum,
                double_sided: true,
                cutout_path: false,
                prebind: false,
            },
        );
        self.draw_prepass_bucket(
            queue,
            pass,
            PrepassBucket {
                pipeline: pipeline_cutout,
                prepass_bg,
                culling,
                frustum,
                double_sided: false,
                cutout_path: true,
                prebind: false,
            },
        );
        self.draw_prepass_bucket(
            queue,
            pass,
            PrepassBucket {
                pipeline: pipeline_cutout_double_sided,
                prepass_bg,
                culling,
                frustum,
                double_sided: true,
                cutout_path: true,
                prebind: false,
            },
        );
    }

    /// Pass 2 (`.tesselstudio` Structural Clay Mode, `A6`): draws all geometry using the lightweight
    /// zero-texture `structural_clay.wgsl` pipeline and 24-byte `StructuralVertex` buffers.
    pub fn draw_structural_clay<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
    ) {
        self.draw_structural_clay_culled(queue, pass, None, None);
    }

    fn draw_clay_bucket<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline: &'a wgpu::RenderPipeline,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
        double_sided: bool,
    ) -> (u64, u64, u64) {
        let mut draw_calls = 0u64;
        let mut instances_drawn = 0u64;
        let mut frustum_culled = 0u64;
        let mut bound = !double_sided;
        if bound {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.clay_bg, &[]);
            pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
            pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        }

        let ds_filter = if double_sided {
            DoubleSidedFilter::DoubleSidedOnly
        } else {
            DoubleSidedFilter::SingleSidedOnly
        };
        if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
            let (cmds, culled) =
                self.collect_visible_arena_cmds(culling, frustum, ds_filter, !double_sided);
            frustum_culled += culled;
            if !cmds.is_empty() {
                if !bound {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &self.clay_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    bound = true;
                }
                pass.set_vertex_buffer(0, svb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let (dc, inst) = self.indirect_pool.submit_batch(queue, pass, &cmds);
                draw_calls += dc;
                instances_drawn += inst;
            }
        }
        for draw in &self.textured_draws {
            if draw.double_sided != double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.clay_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound = true;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            draw_calls += 1;
            instances_drawn += u64::from(draw.instance_count);
        }
        (draw_calls, instances_drawn, frustum_culled)
    }

    /// Pass 2 Structural Clay Mode with unified per-group culling, per-arena frustum culling, and
    /// indirect multi-draw (`A6`, `MF4c`, `AR3.1`).
    pub fn draw_structural_clay_culled<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        let (dc0, inst0, culled) =
            self.draw_clay_bucket(queue, pass, &self.clay_pipeline, culling, frustum, false);
        let (dc1, inst1, _) = self.draw_clay_bucket(
            queue,
            pass,
            &self.clay_pipeline_double_sided,
            culling,
            frustum,
            true,
        );
        let draw_calls = dc0 + dc1;
        self.arena_frustum_culled_count.set(culled);
        self.last_draw_call_count.set(draw_calls);
        self.last_instanced_count.set(inst0 + inst1);
        self.structural_clay_draw_count.set(
            self.structural_clay_draw_count
                .get()
                .saturating_add(draw_calls),
        );
    }

    /// Pass 2: Draws all opaque and alpha-mask 3D geometry plus NPR inverted-hull outlines.
    pub fn draw_opaque<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
    ) {
        self.draw_opaque_culled(queue, pass, shading_mode, None, None);
    }

    fn draw_studio_opaque_bucket<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        bucket: OpaqueBucket<'a, '_>,
    ) -> (u64, u64, u64) {
        let mut draw_calls = 0u64;
        let mut instances_drawn = 0u64;
        let mut frustum_culled = 0u64;
        let mut bound = bucket.prebind;
        if bound {
            pass.set_pipeline(bucket.pipeline);
            pass.set_bind_group(1, bucket.shadow_bg, &[]);
            pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
            pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        }

        if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
            let (cmds, culled) = self.collect_visible_arena_cmds(
                bucket.culling,
                bucket.frustum,
                bucket.ds_filter,
                bucket.count_frustum_culled,
            );
            frustum_culled += culled;
            if !cmds.is_empty() {
                if !bound {
                    pass.set_pipeline(bucket.pipeline);
                    pass.set_bind_group(1, bucket.shadow_bg, &[]);
                    pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    bound = true;
                }
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let (dc, inst) = self.indirect_pool.submit_batch(queue, pass, &cmds);
                draw_calls += dc;
                instances_drawn += inst;
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || !bucket.ds_filter.matches(draw.double_sided)
                || draw.instance_count == 0
                || !culling_allows_visible(bucket.culling, &draw.arena_key)
                || !frustum_allows_aabb(bucket.frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound {
                pass.set_pipeline(bucket.pipeline);
                pass.set_bind_group(1, bucket.shadow_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound = true;
            }
            pass.set_bind_group(0, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            draw_calls += 1;
            instances_drawn += u64::from(draw.instance_count);
        }
        (draw_calls, instances_drawn, frustum_culled)
    }

    /// Pass 2 Opaque & NPR outline pass with unified per-group culling, per-arena frustum culling,
    /// and indirect multi-draw (`MF4c`, `AR3.1`).
    pub fn draw_opaque_culled<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        let (dc0, inst0, culled) = self.draw_studio_opaque_bucket(
            queue,
            pass,
            OpaqueBucket {
                pipeline: &self.pipeline,
                shadow_bg: &self.shadow_sample_bg,
                culling,
                frustum,
                ds_filter: DoubleSidedFilter::SingleSidedOnly,
                prebind: true,
                count_frustum_culled: true,
            },
        );
        let (dc1, inst1, _) = self.draw_studio_opaque_bucket(
            queue,
            pass,
            OpaqueBucket {
                pipeline: &self.pipeline_double_sided,
                shadow_bg: &self.shadow_sample_bg,
                culling,
                frustum,
                ds_filter: DoubleSidedFilter::DoubleSidedOnly,
                prebind: false,
                count_frustum_culled: false,
            },
        );
        if shading_mode == ViewportShadingMode::NprSumie {
            let _ = self.draw_studio_opaque_bucket(
                queue,
                pass,
                OpaqueBucket {
                    pipeline: &self.outline_pipeline,
                    shadow_bg: &self.shadow_sample_bg,
                    culling,
                    frustum,
                    ds_filter: DoubleSidedFilter::All,
                    prebind: true,
                    count_frustum_culled: false,
                },
            );
        }
        self.arena_frustum_culled_count.set(culled);
        self.last_draw_call_count.set(dc0 + dc1);
        self.last_instanced_count.set(inst0 + inst1);
    }

    /// Renders opaque 3D meshes mirrored across the configured arbitrary reflection plane into
    /// mip 0 of the 1x half-resolution planar reflection target (`C2d`, `AR3.2`).
    pub fn draw_planar_reflection_culled<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        _shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        let _ = self.draw_studio_opaque_bucket(
            queue,
            pass,
            OpaqueBucket {
                pipeline: &self.pipeline_planar_reflection,
                shadow_bg: &self.shadow_sample_refl_pass_bg,
                culling,
                frustum,
                ds_filter: DoubleSidedFilter::All,
                prebind: true,
                count_frustum_culled: false,
            },
        );
    }

    /// Pass 2.5: Draws all refractive glass (voxel & low-poly) and `AlphaMode::Blend` meshes
    /// sorted strictly back-to-front against `camera_pos`.
    pub fn draw_translucent<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
    ) {
        self.draw_translucent_with_draft(pass, shading_mode, camera_pos, false);
    }

    /// Pass 2.5 with Draft Mode support: when `draft_mode` is `true`, skips heavy screen-space
    /// refraction shader (`glass_pipeline`) and renders translucent surfaces with `blend_pipeline` (`A3`).
    pub fn draw_translucent_with_draft<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
        draft_mode: bool,
    ) {
        self.draw_translucent_culled(pass, shading_mode, camera_pos, draft_mode, None);
    }

    /// Pass 2.5 Translucent & Glass pass with unified per-group culling (`A3`, `MF4c`).
    pub fn draw_translucent_culled<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
        draft_mode: bool,
        culling: Option<&CullingFrameResult>,
    ) {
        self.draw_translucent_range_culled(
            pass,
            shading_mode,
            camera_pos,
            draft_mode,
            culling,
            None,
        );
    }

    /// Pass 2.5 Translucent & Glass slice draw for multi-layer iterative glass-behind-glass (`#35`).
    pub fn draw_translucent_range_culled<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
        draft_mode: bool,
        culling: Option<&CullingFrameResult>,
        layer_range: Option<std::ops::Range<usize>>,
    ) {
        let mut scratch = self.translucent_sort_scratch.borrow_mut();
        scratch.clear();
        for (i, d) in self.textured_draws.iter().enumerate() {
            if (d.is_glass || d.alpha_blend)
                && d.instance_count > 0
                && culling_allows_visible(culling, &d.arena_key)
            {
                let c = glam::Vec3::from_array(d.centroid);
                scratch.push((i, c.distance_squared(camera_pos)));
            }
        }
        if scratch.is_empty() {
            return;
        }
        scratch.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        let slice = match layer_range {
            Some(r) => {
                let start = r.start.min(scratch.len());
                let end = r.end.min(scratch.len());
                if start >= end {
                    return;
                }
                &scratch[start..end]
            }
            None => &scratch[..],
        };
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        let mut extra_calls = 0u64;
        let mut extra_instances = 0u64;
        for &(draw_idx, _) in slice.iter() {
            let draw = &self.textured_draws[draw_idx];
            if !draft_mode && draw.is_glass && shading_mode == ViewportShadingMode::Pbr {
                pass.set_pipeline(&self.glass_pipeline);
                pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                pass.set_bind_group(3, &self.glass_opaque_bg, &[]);
            } else {
                pass.set_pipeline(&self.blend_pipeline);
                pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
            }
            pass.set_bind_group(0, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            extra_calls += 1;
            extra_instances += u64::from(draw.instance_count);
        }
        self.last_draw_call_count
            .set(self.last_draw_call_count.get().saturating_add(extra_calls));
        self.last_instanced_count.set(
            self.last_instanced_count
                .get()
                .saturating_add(extra_instances),
        );
    }
}
