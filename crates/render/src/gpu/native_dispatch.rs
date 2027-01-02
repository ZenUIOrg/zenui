//! `GpuRenderer` 侧的原生 Tier-0 SDF + Tier-1 `SparseStrips`/隔离层调度入口（`#![forbid(unsafe_code)]`）。
//!
//! 从 [`super::native_vector_engine`] 拆分出 `impl GpuRenderer` 调度编排逻辑，统一承接全帧与零 `scratch`
//! 局部裁剪路径，使底层执行引擎与高层渲染器编排各自聚焦且远低于生产文件行数上限。

use std::collections::HashMap;

use zenui_gpu::{
    BindSlotLayoutId, ColorAttachment, CommandRecorder, LoadOp, RectU32, RenderPassDescriptor,
    RenderPipelineId, StoreOp, TargetOpacityClass, TextureFormat, TextureId, TextureViewId,
};

use super::native_paint_sink::NativeGpuPaintSink;
use super::native_vector_engine::{NativeVectorEngine, collect_external_textures};
use super::sdf_pipeline;
use super::{GpuRenderer, RenderError, RenderPalette};
use crate::paint::PaintFrame;
use crate::scene::EffectId;

impl GpuRenderer {
    pub(super) fn ensure_native_vector_engine(
        &mut self,
        gpu_fmt: TextureFormat,
    ) -> (RenderPipelineId, BindSlotLayoutId) {
        let (vp_bgl, atlas_bgl, image_bgl, sprite_pipe) = {
            let sdf = self
                .sdf_pipelines
                .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
            (
                sdf.viewport_bg_layout(),
                sdf.atlas_bgl(),
                sdf.image_bgl(),
                sdf.ensure_sprite_pipeline(),
            )
        };
        let needs_new = self
            .native_vector
            .as_ref()
            .is_none_or(|n| n.format() != gpu_fmt);
        if needs_new {
            self.native_vector = Some(NativeVectorEngine::new(
                &self.backend,
                gpu_fmt,
                vp_bgl,
                image_bgl,
            ));
        }
        (sprite_pipe, atlas_bgl)
    }

    /// 整帧/局部原生矢量、裁剪与隔离层路径（全帧与零 `scratch` 局部裁剪共用单源实现）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_native_vector_full<R: CommandRecorder>(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        device_max: u32,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        resolved_backdrops: &HashMap<EffectId, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        target_texture: Option<TextureId>,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        clear_rects: Option<&[[u32; 4]]>,
        recorder: &mut R,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<u64, RenderError> {
        let external_textures = collect_external_textures(resolved_filters, resolved_backdrops);
        let gpu_fmt = self.config.gpu_format();
        let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
        let encoded = {
            let native = self.native_vector.as_mut().expect("native vector ready");
            let mut sink = NativeGpuPaintSink::new(
                &mut native.plan,
                &mut self.sdf_atlas,
                &self.images,
                &external_textures,
                self.config.width,
                self.config.height,
                device_max,
            );
            match partial {
                Some(p) => crate::paint::encode_partial(
                    frame,
                    p,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    resolved_backdrops,
                    None,
                    tile_budget,
                    &mut sink,
                )?,
                None => crate::paint::encode(
                    frame,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    resolved_backdrops,
                    None,
                    tile_budget,
                    &mut sink,
                )?,
            }
        };
        *glyph_fallbacks += encoded.glyph_fallbacks;
        let bg_clear = sdf_pipeline::premul_clear_color_for_format(palette.background, gpu_fmt);

        if let Some(rects) = clear_rects {
            if rects.is_empty() {
                return Ok(encoded.ops_encoded);
            }
            let sdf = self
                .sdf_pipelines
                .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
            sdf.ensure_clear_pipeline();
            sdf.upload_viewport_for_size(target_tex_size, palette.background);
            let native = self.native_vector.as_mut().expect("native vector ready");
            self.last_sparse_strips = native.plan.strip_count();
            self.last_isolation_layers = native.plan.layer_count();
            self.last_clip_mask_slots = native.plan.clip_slot_count();

            if native.plan.has_layers() {
                sdf.encode_runs_scissored(
                    recorder,
                    target_view_id,
                    opacity_class,
                    rects,
                    &[],
                    &[],
                    &self.sdf_atlas,
                    &HashMap::new(),
                    None,
                    None,
                );
                native.execute_layered_plan(
                    recorder,
                    target_texture,
                    target_view_id,
                    target_tex_size,
                    opacity_class,
                    None,
                    palette.background,
                    Some(rects),
                    device_max,
                    sprite_pipe,
                    &mut self.sdf_atlas,
                    &mut self.images,
                    &external_textures,
                    atlas_bgl,
                );
            } else {
                let prepass = native.prepare_and_encode_inline_prepass(
                    recorder,
                    &mut self.sdf_atlas,
                    &mut self.images,
                    &external_textures,
                    atlas_bgl,
                    target_tex_size,
                    palette.background,
                    device_max,
                );
                let att = ColorAttachment {
                    view: target_view_id,
                    load_op: LoadOp::Load,
                    store_op: StoreOp::Store,
                };
                recorder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("zenui native vector scissored partial pass"),
                    color_attachments: &[att],
                    depth_stencil_attachment: None,
                    opacity_class,
                });
                for &[x, y, w, h] in rects {
                    if w == 0 || h == 0 {
                        continue;
                    }
                    recorder.set_scissor_rect(RectU32::new(x, y, w, h));
                    sdf.record_clear_in_open_pass(recorder);
                    if let Some(prepared) = prepass.as_ref() {
                        native.record_inline_in_open_pass(
                            recorder,
                            prepared,
                            sprite_pipe,
                            &self.sdf_atlas,
                        );
                    }
                }
                recorder.end_render_pass();
            }
            return Ok(encoded.ops_encoded);
        }

        let native = self.native_vector.as_mut().expect("native vector ready");
        self.last_sparse_strips = native.plan.strip_count();
        self.last_isolation_layers = native.plan.layer_count();
        self.last_clip_mask_slots = native.plan.clip_slot_count();

        if native.plan.has_layers() {
            native.execute_layered_plan(
                recorder,
                target_texture,
                target_view_id,
                target_tex_size,
                opacity_class,
                Some(bg_clear),
                palette.background,
                None,
                device_max,
                sprite_pipe,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
            );
        } else {
            let prepass = native.prepare_and_encode_inline_prepass(
                recorder,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
                target_tex_size,
                palette.background,
                device_max,
            );
            let att = ColorAttachment {
                view: target_view_id,
                load_op: LoadOp::Clear(bg_clear),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui native vector inline pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class,
            });
            if let Some(prepared) = prepass.as_ref() {
                native.record_inline_in_open_pass(recorder, prepared, sprite_pipe, &self.sdf_atlas);
            }
            recorder.end_render_pass();
        }
        Ok(encoded.ops_encoded)
    }

    /// 混合 Tier-0 SDF + 原生 Tier-1 `SparseStrips`/隔离层执行入口（全帧与零 `scratch` 局部裁剪共用）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_native_hybrid_frame<R: CommandRecorder>(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        device_max: u32,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        resolved_backdrops: &HashMap<EffectId, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        plan: &super::sdf_planner::HybridPlan,
        target_texture: Option<TextureId>,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        clear_rects: Option<&[[u32; 4]]>,
        recorder: &mut R,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<u64, RenderError> {
        let external_textures = collect_external_textures(resolved_filters, resolved_backdrops);
        let gpu_fmt = self.config.gpu_format();
        let saved_glyph_fallbacks = *glyph_fallbacks;
        let saved_tile_budget = *tile_budget;
        let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);

        let encoded = {
            let native = self.native_vector.as_mut().expect("native vector ready");
            let mut sink = NativeGpuPaintSink::new(
                &mut native.plan,
                &mut self.sdf_atlas,
                &self.images,
                &external_textures,
                self.config.width,
                self.config.height,
                device_max,
            );
            match partial {
                Some(p) => crate::paint::encode_partial(
                    frame,
                    p,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    resolved_backdrops,
                    Some(&self.sdf_scratch.vello_actions),
                    tile_budget,
                    &mut sink,
                )?,
                None => crate::paint::encode(
                    frame,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    resolved_backdrops,
                    Some(&self.sdf_scratch.vello_actions),
                    tile_budget,
                    &mut sink,
                )?,
            }
        };

        let (has_layers, needs_root_rb) = {
            let native = self.native_vector.as_ref().expect("native vector ready");
            self.last_sparse_strips = native.plan.strip_count();
            self.last_isolation_layers = native.plan.layer_count();
            self.last_clip_mask_slots = native.plan.clip_slot_count();
            (
                native.plan.has_layers(),
                native.plan.needs_root_backdrop_readback(gpu_fmt),
            )
        };
        let has_pre = self.sdf_batches.has_pre();
        let has_post = self.sdf_batches.has_post();

        if needs_root_rb && has_pre && target_texture.is_none() {
            // 仅当外部非可拷贝交换链视图需要在根层回读 `Pre-SDF` 背景时，回退至单离屏根层整帧原生执行。
            *glyph_fallbacks = saved_glyph_fallbacks;
            *tile_budget = saved_tile_budget;
            self.reset_last_sdf_stats();
            self.sdf_opacity.note_idle_frame();
            return self.render_native_vector_full(
                frame,
                scale,
                palette,
                device_max,
                max_filter_dims,
                resolved_filters,
                resolved_backdrops,
                partial,
                target_texture,
                target_view_id,
                target_tex_size,
                opacity_class,
                clear_rects,
                recorder,
                glyph_fallbacks,
                tile_budget,
            );
        }

        *glyph_fallbacks += plan.pure_sdf_glyph_fallbacks + encoded.glyph_fallbacks;

        let need_scissor_clear = clear_rects.is_some();
        let (image_bgs, opacity_gpu) = self.prepare_sdf_gpu_resources(
            gpu_fmt,
            plan.opacity_tex_size,
            target_tex_size,
            palette.background,
            need_scissor_clear,
        );
        let layer_bg = opacity_gpu.map(|(_, bg, _)| bg);
        let slug_bg = self.slug_cache.bind_group();
        let bg_clear = sdf_pipeline::premul_clear_color_for_format(palette.background, gpu_fmt);
        if let Some((op_view, _, _)) = opacity_gpu {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_opacity_pass(
                recorder,
                op_view,
                &self.sdf_batches.opacity_runs,
                &self.sdf_atlas,
                &image_bgs,
                slug_bg,
            );
        }

        if let Some(rects) = clear_rects {
            if rects.is_empty() {
                return Ok(encoded.ops_encoded);
            }
            if !has_layers {
                let native = self.native_vector.as_mut().expect("native vector ready");
                let prepass = native.prepare_and_encode_inline_prepass(
                    recorder,
                    &mut self.sdf_atlas,
                    &mut self.images,
                    &external_textures,
                    atlas_bgl,
                    target_tex_size,
                    palette.background,
                    device_max,
                );
                let att = ColorAttachment {
                    view: target_view_id,
                    load_op: LoadOp::Load,
                    store_op: StoreOp::Store,
                };
                recorder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("zenui unified scissored partial pass"),
                    color_attachments: &[att],
                    depth_stencil_attachment: None,
                    opacity_class,
                });
                let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
                for &[x, y, w, h] in rects {
                    if w == 0 || h == 0 {
                        continue;
                    }
                    recorder.set_scissor_rect(RectU32::new(x, y, w, h));
                    sdf.record_clear_in_open_pass(recorder);
                    if has_pre {
                        sdf.record_runs_into_pass(
                            recorder,
                            sdf.viewport_bg(),
                            0,
                            &self.sdf_batches.pre_runs,
                            &self.sdf_atlas,
                            &image_bgs,
                            slug_bg,
                            layer_bg,
                        );
                    }
                    if let Some(prepared) = prepass.as_ref() {
                        native.record_inline_in_open_pass(
                            recorder,
                            prepared,
                            sprite_pipe,
                            &self.sdf_atlas,
                        );
                    }
                    if has_post {
                        sdf.record_runs_into_pass(
                            recorder,
                            sdf.viewport_bg(),
                            0,
                            &self.sdf_batches.post_runs,
                            &self.sdf_atlas,
                            &image_bgs,
                            slug_bg,
                            layer_bg,
                        );
                    }
                }
                recorder.end_render_pass();
                return Ok(encoded.ops_encoded);
            }

            // 含隔离层的零 `scratch` 局部路径：先在持久目标脏矩形内清屏并绘 `Pre-SDF`，再执行带 `root_scissors`
            // 的隔离层图（深度 ≥ 2 子层不裁剪、深度 1 回贴至持久目标严格按脏矩形求交），最后绘 `Post-SDF`。
            {
                let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
                sdf.encode_runs_scissored(
                    recorder,
                    target_view_id,
                    opacity_class,
                    rects,
                    &self.sdf_batches.pre_runs,
                    &[],
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                    layer_bg,
                );
            }
            let native = self.native_vector.as_mut().expect("native vector ready");
            native.execute_layered_plan(
                recorder,
                target_texture,
                target_view_id,
                target_tex_size,
                opacity_class,
                None,
                palette.background,
                Some(rects),
                device_max,
                sprite_pipe,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
            );
            if has_post {
                let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
                sdf.encode_runs_scissored_no_clear(
                    recorder,
                    target_view_id,
                    opacity_class,
                    rects,
                    &self.sdf_batches.post_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                    layer_bg,
                );
            }
            return Ok(encoded.ops_encoded);
        }

        if !has_layers {
            let native = self.native_vector.as_mut().expect("native vector ready");
            let prepass = native.prepare_and_encode_inline_prepass(
                recorder,
                &mut self.sdf_atlas,
                &mut self.images,
                &external_textures,
                atlas_bgl,
                target_tex_size,
                palette.background,
                device_max,
            );
            let att = ColorAttachment {
                view: target_view_id,
                load_op: LoadOp::Clear(bg_clear),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui unified tier0+tier1 pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class,
            });
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            if has_pre {
                sdf.record_runs_into_pass(
                    recorder,
                    sdf.viewport_bg(),
                    0,
                    &self.sdf_batches.pre_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                    layer_bg,
                );
            }
            if let Some(prepared) = prepass.as_ref() {
                native.record_inline_in_open_pass(recorder, prepared, sprite_pipe, &self.sdf_atlas);
            }
            if has_post {
                sdf.record_runs_into_pass(
                    recorder,
                    sdf.viewport_bg(),
                    0,
                    &self.sdf_batches.post_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                    layer_bg,
                );
            }
            recorder.end_render_pass();
            return Ok(encoded.ops_encoded);
        }

        if has_pre {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_runs(
                recorder,
                target_view_id,
                opacity_class,
                Some(bg_clear),
                &self.sdf_batches.pre_runs,
                &self.sdf_atlas,
                &image_bgs,
                slug_bg,
                layer_bg,
            );
        }
        let native = self.native_vector.as_mut().expect("native vector ready");
        native.execute_layered_plan(
            recorder,
            target_texture,
            target_view_id,
            target_tex_size,
            opacity_class,
            (!has_pre).then_some(bg_clear),
            palette.background,
            None,
            device_max,
            sprite_pipe,
            &mut self.sdf_atlas,
            &mut self.images,
            &external_textures,
            atlas_bgl,
        );
        if has_post {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_runs(
                recorder,
                target_view_id,
                opacity_class,
                None,
                &self.sdf_batches.post_runs,
                &self.sdf_atlas,
                &image_bgs,
                slug_bg,
                layer_bg,
            );
        }
        Ok(encoded.ops_encoded)
    }
}
