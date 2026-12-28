//! S09 统一 WGSL Render-Graph v2 执行器：多图层 CSS `mask-*` 合成与 CSS `backdrop-filter`
//! 递归 Backdrop Root / 持久化隔离透传表面 / 依赖波次合批（Dependency Wave Batching）。
//!
//! 关键不变量：
//! - `mask` 严格按 W3C 顺序在 `filter` 之后执行，图层按声明逆序（`N-1 -> 0`）从底到顶合成，
//!   同时支持 `alpha`/`luminance`、`add`/`subtract`/`intersect`/`exclude` 与 `none` 透明黑层；
//! - `backdrop-filter` 严格按 W3C Filter Effects 2 Backdrop Root 边界隔离：`<overlay>`、`transform`
//!   与 `isolation: isolate` 透传外层背景，而 `opacity < 1`、`filter`、`backdrop-filter`、`mask`、
//!   `clip-path`、`mix-blend-mode != normal` 建立独立嵌套 Backdrop Root 离屏表面；
//! - 含 `mix-blend-mode` 的非 Backdrop Root 隔离层叠上下文若内部包含穿透 `backdrop-filter`，
//!   则分配独立持久化隔离表面：其内 `mix-blend-mode` 仅与本隔离层累积像素混合（跨波次不丢失），
//!   而其内 `backdrop-filter` 采样「外层背景 + 本隔离层累积像素」的瞬时合成快照，结束时再一次性
//!   `SrcOver` 合成回外层表面。

use std::collections::{HashMap, HashSet};

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::kurbo::{Affine, Rect as KurboRect};
use vello_gpu::{
    ClearSettings, RenderOptions, RenderTarget, TargetInit, TextureBindings, TextureId,
};
use wgpu::TextureView;
use zenui_gpu::{
    Extent3d, Origin3d, RenderDevice, TextureCopyOrigin, TextureFormat, TextureId as GpuTextureId,
    TextureViewId,
};

use crate::gpu::RenderError;
use crate::layout::geometry::Rect;
use crate::paint::{EncodeStats, PaintFrame, ResolvedFilterSlot};
use crate::scene::{ClipId, EffectId};

use super::backdrop_plan::{
    ScopeStep, chunk_has_unisolated_root_blend, collect_scope_steps, plan_backdrop_task,
};
use super::filter_graph::{
    FILTER_ATLAS_TEXTURE_ID_BASE, FilterTask, PackedTask, PoolSizes, ScheduledPass, SpanTreeBounds,
    TexRole, build_span_tree_and_bounds, coalesce_independent_slot_passes,
    execute_filter_graph_into, plan_filter_task, pool_sizes_for, schedule_slot_passes_with_edge,
    shelf_pack_pages, task_needs_scratch_c,
};
use super::filter_pipeline::{AtlasSlot, EdgeMode, FilterPipelines};
use super::mask_pipeline::{MaskCompositeOp, S09PassKind};
use super::wgpu_backend::WgpuDevice;
use super::wgpu_recorder::WgpuVelloBridge;

/// `backdrop-filter` 离屏图集输出页专用 `TextureId` 高位保留段。
const BACKDROP_ATLAS_TEXTURE_ID_BASE: u64 = (1_u64 << 63) | (1_u64 << 62);

/// 波次含根级未隔离 `mix-blend-mode` 时用于乒乓传递底层画面的临时 `TextureId` 高位段。
const BACKDROP_SEED_TEXTURE_ID_BASE: u64 = (1_u64 << 63) | (1_u64 << 61);

/// 对单张离屏图集页中所有带 CSS `mask-*` 的槽位执行自底向上多层蒙版合成，并写入 `LevelOutput`。
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_mask_page(
    device: &WgpuDevice,
    scale: f32,
    frame: &PaintFrame,
    packed_tasks: &[PackedTask],
    content_roles: &[Option<TexRole>],
    atlas_w: u32,
    atlas_h: u32,
    output_page_idx: usize,
    cleared_output: &mut bool,
    vello: &mut vello_gpu::Renderer,
    resources: &mut vello_gpu::Resources,
    pipes: &mut FilterPipelines,
    bindings: &TextureBindings,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;

    let mut max_layers = 0usize;
    for (ti, pt_task) in packed_tasks.iter().enumerate() {
        if content_roles[ti].is_none() {
            continue;
        }
        let span = dl.effect_spans[pt_task.task.span_idx as usize];
        if let Some(mask) = pt.effects.get(span.effect_id).mask.as_deref()
            && let Some(imgs) = mask.layers.images_typed()
        {
            max_layers = max_layers.max(imgs.len());
        }
    }
    if max_layers == 0 {
        return Ok(());
    }

    pipes
        .s09
        .ensure_mask_layer_tex(&mut pipes.bg_cache, atlas_w, atlas_h);
    pipes
        .s09
        .ensure_mask_accum_a(&mut pipes.bg_cache, atlas_w, atlas_h);
    if max_layers > 1 {
        pipes
            .s09
            .ensure_mask_accum_b(&mut pipes.bg_cache, atlas_w, atlas_h);
    }

    let (ml_w, ml_h, ml_view_id) = {
        let t = pipes.s09.mask_layer_tex.as_ref().expect("mask layer tex");
        (t.width, t.height, t.view)
    };
    let accum_a_size = {
        let t = pipes.s09.mask_accum_a.as_ref().expect("mask accum A");
        (t.width, t.height)
    };
    let accum_b_size = if max_layers > 1 {
        let t = pipes.s09.mask_accum_b.as_ref().expect("mask accum B");
        (t.width, t.height)
    } else {
        (1, 1)
    };
    let out_size = {
        let t = &pipes.level_outputs[output_page_idx];
        (t.width, t.height)
    };

    let mut final_accum_is_a: Vec<bool> = vec![true; packed_tasks.len()];

    for step in 0..max_layers {
        let dst_is_a = (step % 2) == 0;
        let dst_accum_size = if dst_is_a { accum_a_size } else { accum_b_size };

        // 1. 将本步所有活跃蒙版任务的对应图层光栅化进单张透明 `mask_layer_tex`。
        super::reset_vello_scene(&mut pipes.offscreen_scene, ml_w as u16, ml_h as u16);
        let mut active_indices: Vec<(usize, usize)> = Vec::new();
        for (ti, pt_task) in packed_tasks.iter().enumerate() {
            if content_roles[ti].is_none() {
                continue;
            }
            let span = dl.effect_spans[pt_task.task.span_idx as usize];
            let eff = pt.effects.get(span.effect_id);
            let Some(mask) = eff.mask.as_deref() else {
                continue;
            };
            let Some(imgs) = mask.layers.images_typed() else {
                continue;
            };
            let n = imgs.len();
            if step >= n {
                continue;
            }
            let layer_idx = n - 1 - step;
            let world = pt
                .transforms
                .world_with_offset(eff.transform_id, eff.local_offset);
            let slot_base =
                Affine::translate((f64::from(pt_task.slot.x0), f64::from(pt_task.slot.y0)))
                    * pt_task.task.slot_base_transform;
            let slot_clip = KurboRect::new(
                f64::from(pt_task.slot.x0),
                f64::from(pt_task.slot.y0),
                f64::from(pt_task.slot.x1()),
                f64::from(pt_task.slot.y1()),
            );
            let mut sink = crate::paint::VelloSceneSink::new(&mut pipes.offscreen_scene);
            crate::paint::encode_mask_layer_offscreen(
                mask,
                layer_idx,
                world,
                scale,
                slot_base,
                slot_clip,
                tile_budget,
                &mut sink,
            );
            active_indices.push((ti, layer_idx));
            final_accum_is_a[ti] = dst_is_a;
        }

        let mut sub_recorder = device.create_command_recorder(Some("zenui mask layer encoder"));
        {
            let mut options = RenderOptions::default();
            options.target_init = TargetInit::Clear(ClearSettings::Viewport {
                color: AlphaColor::TRANSPARENT,
            });
            let ml_raw = device
                .raw_texture_view(ml_view_id)
                .expect("mask layer raw view");
            vello
                .render(
                    &pipes.offscreen_scene,
                    resources,
                    sub_recorder.raw_encoder_mut(),
                    RenderTarget {
                        view: &ml_raw,
                        depth_view: None,
                    },
                    bindings,
                    options,
                )
                .map_err(|error| RenderError::Render {
                    message: error.to_string(),
                })?;
        }

        // 2. Phase A：记录本步 `MaskComposite`（以及最后一步的全部 `ApplyMask`）Uniform。
        pipes.staging.clear();
        let mut comp_offsets: Vec<(usize, u32)> = Vec::with_capacity(active_indices.len());
        for &(ti, layer_idx) in &active_indices {
            let pt_task = &packed_tasks[ti];
            let span = dl.effect_spans[pt_task.task.span_idx as usize];
            let mask = pt
                .effects
                .get(span.effect_id)
                .mask
                .as_deref()
                .expect("checked mask");
            let modes = mask.layers.modes_typed();
            let mode = modes[layer_idx % modes.len()];
            let op = if step == 0 {
                MaskCompositeOp::Set
            } else {
                let comps = mask.layers.composites_typed();
                let css_op = comps[layer_idx % comps.len()];
                MaskCompositeOp::from_css(css_op)
            };
            let u_off = pipes.staging.push_mask_composite(
                pt_task.slot,
                dst_accum_size,
                pt_task.slot,
                mode,
                op,
            );
            comp_offsets.push((ti, u_off));
        }

        let is_final_step = step + 1 == max_layers;
        let mut apply_offsets: Vec<(usize, TexRole, bool, u32)> = Vec::new();
        if is_final_step {
            for (ti, pt_task) in packed_tasks.iter().enumerate() {
                let Some(content_role) = content_roles[ti] else {
                    continue;
                };
                let u_off = pipes.staging.push_apply_mask(
                    pt_task.slot,
                    out_size,
                    pt_task.slot,
                    pt_task.slot,
                );
                apply_offsets.push((ti, content_role, final_accum_is_a[ti], u_off));
            }
        }

        // 3. Phase B：上传本步 Uniform。
        pipes.upload_staged_uniforms();

        // 4. Phase C：合并单次 `RenderPass` 录制全部 `MaskComposite` 与末步 `ApplyMask`（复用 `bg_cache`）。
        {
            let ml_tex = pipes.s09.mask_layer_tex.as_ref().expect("mask layer tex");
            let src_accum_tex = if dst_is_a {
                pipes.s09.mask_accum_b.as_ref().unwrap_or(ml_tex)
            } else {
                pipes.s09.mask_accum_a.as_ref().expect("mask accum A")
            };
            let comp_key = pipes
                .bg_cache
                .ensure_tex2(pipes.tex2_bgl, ml_tex, src_accum_tex);
            let dst_accum_view = if dst_is_a {
                pipes.s09.mask_accum_a.as_ref().expect("mask accum A").view
            } else {
                pipes.s09.mask_accum_b.as_ref().expect("mask accum B").view
            };
            let comp_bg = pipes.bg_cache.get_tex2(comp_key);
            pipes.s09.encode_pass_batch(
                &mut sub_recorder,
                dst_accum_view,
                false,
                comp_offsets
                    .iter()
                    .map(|&(_, u_off)| (S09PassKind::MaskComposite, comp_bg, u_off)),
            );
        }

        if is_final_step && !apply_offsets.is_empty() {
            let mut apply_keys: Vec<((u64, u64), u32)> = Vec::with_capacity(apply_offsets.len());
            for &(_, content_role, mask_is_a, u_off) in &apply_offsets {
                let content_tex = match content_role {
                    TexRole::ScratchA => pipes.scratch_a.as_ref().expect("scratch A"),
                    TexRole::ScratchB => pipes.scratch_b.as_ref().expect("scratch B"),
                    TexRole::ScratchC => pipes.scratch_c.as_ref().expect("scratch C"),
                    TexRole::LevelOutput => &pipes.level_outputs[output_page_idx],
                };
                let mask_tex = if mask_is_a {
                    pipes.s09.mask_accum_a.as_ref().expect("mask accum A")
                } else {
                    pipes.s09.mask_accum_b.as_ref().expect("mask accum B")
                };
                let key = pipes
                    .bg_cache
                    .ensure_tex2(pipes.tex2_bgl, content_tex, mask_tex);
                apply_keys.push((key, u_off));
            }
            let out_view = pipes.level_outputs[output_page_idx].view;
            let clear_dst = !*cleared_output;
            if clear_dst {
                *cleared_output = true;
            }
            pipes.s09.encode_pass_batch(
                &mut sub_recorder,
                out_view,
                clear_dst,
                apply_keys.iter().map(|&(key, u_off)| {
                    (S09PassKind::ApplyMask, pipes.bg_cache.get_tex2(key), u_off)
                }),
            );
        }

        let cmd = device.finish_recorder(sub_recorder);
        device.submit(cmd).map_err(|error| RenderError::Render {
            message: error.to_string(),
        })?;
    }

    Ok(())
}

/// 当帧内存在至少一个活跃 `backdrop-filter` 时，运行统一 WGSL Render-Graph v2（递归 Backdrop Root
/// + 隔离透传表面 + 依赖波次合批 + 离屏滤镜/蒙版 + 最终 1:1 拷屏到调用方 `target`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn render_frame_with_backdrops(
    device: &WgpuDevice,
    format: TextureFormat,
    viewport_phys: (u16, u16),
    max_filter_dims: (u32, u32),
    scale: f32,
    frame: &PaintFrame,
    target_view_id: TextureViewId,
    target_tex_id: Option<GpuTextureId>,
    raw_target: &TextureView,
    depth_view: Option<&TextureView>,
    recorder: &mut impl WgpuVelloBridge,
    vello: &mut vello_gpu::Renderer,
    resources: &mut vello_gpu::Resources,
    pipelines: &mut Option<FilterPipelines>,
    bindings: &mut TextureBindings,
    tile_budget: &mut usize,
) -> Result<EncodeStats, RenderError> {
    let max_dim = device
        .capabilities()
        .max_texture_dimension_2d
        .min(u32::from(u16::MAX))
        .min(max_filter_dims.0.max(max_filter_dims.1))
        .max(64);
    let tree = build_span_tree_and_bounds(frame);
    let pipes = pipelines.get_or_insert_with(|| FilterPipelines::new(device, format));
    pipes.note_active_frame();

    let mut ctx = BackdropGraphCtx {
        device,
        format,
        viewport_phys,
        max_filter_dims,
        max_dim,
        scale,
        frame,
        tree: &tree,
        vello,
        resources,
        pipelines,
        bindings,
        resolved_filters: HashMap::new(),
        resolved_backdrops: HashMap::new(),
        output_page_idx: 0,
        backdrop_page_idx: 0,
        max_surfaces_used: 0,
        glyph_fallbacks: 0,
        tile_budget,
    };

    let root_steps = collect_scope_steps(frame, &tree.child_spans, 0);
    if root_steps.is_empty() {
        // 所有 `backdrop-filter` 均位于嵌套 Backdrop Root 内：先解析全部根下离屏槽位，再直绘调用方 `target`（零额外全屏表面）。
        let root_span = frame.display_list.effect_spans[0];
        ctx.resolve_offscreen_spans_in_range(0, root_span.item_start, root_span.item_end, 0)?;

        let root_scene = &mut ctx.pipelines.as_mut().expect("pipelines").offscreen_scene;
        super::reset_vello_scene(root_scene, viewport_phys.0, viewport_phys.1);
        let encoded = {
            let mut sink = crate::paint::VelloPaintSink::new(root_scene, ctx.resources);
            crate::paint::encode(
                frame,
                scale,
                frame.palette,
                max_filter_dims,
                &ctx.resolved_filters,
                &ctx.resolved_backdrops,
                None,
                ctx.tile_budget,
                &mut sink,
            )?
        };
        ctx.glyph_fallbacks += encoded.glyph_fallbacks;

        let mut options = RenderOptions::default();
        options.target_init = TargetInit::Clear(ClearSettings::Viewport {
            color: crate::paint::color(frame.palette.background),
        });
        ctx.vello
            .render(
                root_scene,
                ctx.resources,
                recorder.raw_encoder_mut(),
                RenderTarget {
                    view: raw_target,
                    depth_view,
                },
                ctx.bindings,
                options,
            )
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })?;

        let out_pages = ctx.output_page_idx;
        let bd_pages = ctx.backdrop_page_idx;
        let max_surfs = ctx.max_surfaces_used;
        let gf = ctx.glyph_fallbacks;
        if let Some(pipes) = ctx.pipelines.as_mut() {
            pipes.note_used_level_outputs(out_pages);
            pipes
                .s09
                .note_used_backdrop_resources(&mut pipes.bg_cache, max_surfs, bd_pages);
        }
        return Ok(EncodeStats {
            glyph_fallbacks: gf,
            ops_encoded: encoded.ops_encoded,
        });
    }

    let (ops_encoded, final_surf_idx) = ctx.render_backdrop_scope(
        0,
        0,
        u32::from(viewport_phys.0),
        u32::from(viewport_phys.1),
        Affine::IDENTITY,
        crate::paint::color(frame.palette.background),
        None,
        None,
        None,
        None,
    )?;

    let out_pages = ctx.output_page_idx;
    let bd_pages = ctx.backdrop_page_idx;
    let max_surfs = ctx.max_surfaces_used;
    let gf = ctx.glyph_fallbacks;
    let pipes = ctx.pipelines.as_mut().expect("pipelines initialized");
    let dst_tex = raw_target.texture();
    let src_tex_id = pipes.s09.backdrop_surfaces[final_surf_idx].texture;
    let src_raw = device
        .raw_texture(src_tex_id)
        .expect("backdrop final surface raw texture");
    let can_direct_copy = dst_tex.usage().contains(wgpu::TextureUsages::COPY_DST)
        && src_raw.format() == dst_tex.format();
    if can_direct_copy {
        if let Some(dst_id) = target_tex_id {
            recorder.copy_texture_region(
                TextureCopyOrigin {
                    texture: src_tex_id,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                TextureCopyOrigin {
                    texture: dst_id,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                Extent3d::d2(u32::from(viewport_phys.0), u32::from(viewport_phys.1)),
            );
        } else {
            recorder.raw_encoder_mut().copy_texture_to_texture(
                src_raw.as_image_copy(),
                dst_tex.as_image_copy(),
                wgpu::Extent3d {
                    width: u32::from(viewport_phys.0),
                    height: u32::from(viewport_phys.1),
                    depth_or_array_layers: 1,
                },
            );
        }
    } else {
        let src_id = pipes
            .bg_cache
            .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[final_surf_idx]);
        let src_bg = pipes.bg_cache.get_tex1(src_id);
        pipes.s09.encode_final_blit(
            recorder,
            target_view_id,
            src_bg,
            u32::from(viewport_phys.0),
            u32::from(viewport_phys.1),
            (dst_tex.width(), dst_tex.height()),
        );
    }
    pipes.note_used_level_outputs(out_pages);
    pipes
        .s09
        .note_used_backdrop_resources(&mut pipes.bg_cache, max_surfs, bd_pages);

    Ok(EncodeStats {
        glyph_fallbacks: gf,
        ops_encoded,
    })
}

struct BackdropGraphCtx<'a> {
    device: &'a WgpuDevice,
    format: TextureFormat,
    viewport_phys: (u16, u16),
    max_filter_dims: (u32, u32),
    max_dim: u32,
    scale: f32,
    frame: &'a PaintFrame,
    tree: &'a SpanTreeBounds,
    vello: &'a mut vello_gpu::Renderer,
    resources: &'a mut vello_gpu::Resources,
    pipelines: &'a mut Option<FilterPipelines>,
    bindings: &'a mut TextureBindings,
    resolved_filters: HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: HashMap<EffectId, ResolvedFilterSlot>,
    output_page_idx: usize,
    backdrop_page_idx: usize,
    max_surfaces_used: usize,
    glyph_fallbacks: u64,
    tile_budget: &'a mut usize,
}

impl BackdropGraphCtx<'_> {
    /// 渲染单个 Backdrop 作用域（视口根 `0`、嵌套 Backdrop Root，或含 `mix-blend-mode` 的
    /// 隔离透传层叠上下文），返回 `(ops_encoded, final_backdrop_surface_idx)`。
    #[allow(clippy::too_many_arguments)]
    fn render_backdrop_scope(
        &mut self,
        root_span_idx: u32,
        depth: usize,
        surface_w: u32,
        surface_h: u32,
        root_base_transform: Affine,
        clear_color: AlphaColor<Srgb>,
        outer_backdrop_surf: Option<usize>,
        offscreen_root_clip_ignore: Option<ClipId>,
        baked_effect_id: Option<EffectId>,
        offscreen_slot_clip: Option<KurboRect>,
    ) -> Result<(u64, usize), RenderError> {
        let dl = &self.frame.display_list;
        let root_span = dl.effect_spans[root_span_idx as usize];
        let steps = collect_scope_steps(self.frame, &self.tree.child_spans, root_span_idx);

        // 每层递归预留 3 张池化表面：`surf_a`、`surf_b`（根级混合乒乓）与 `snap_surf`（透传快照合成）。
        let surf_a = depth * 3;
        let surf_b = depth * 3 + 1;
        let snap_surf = depth * 3 + 2;
        {
            let pipes = self.pipelines.as_mut().expect("pipelines");
            pipes
                .s09
                .ensure_backdrop_surface(&mut pipes.bg_cache, surf_a, surface_w, surface_h);
        }
        self.max_surfaces_used = self.max_surfaces_used.max(surf_a + 1);
        let mut cur_surf = surf_a;
        let mut total_ops = 0_u64;
        let mut cursor = root_span.item_start;
        let mut is_first = true;

        for step in &steps {
            match step {
                ScopeStep::Wave(wave) => {
                    total_ops += self.flush_scope_chunk(
                        root_span_idx,
                        depth,
                        cursor,
                        wave.start_item,
                        is_first,
                        surface_w,
                        surface_h,
                        root_base_transform,
                        clear_color,
                        offscreen_root_clip_ignore,
                        baked_effect_id,
                        offscreen_slot_clip,
                        surf_a,
                        surf_b,
                        &mut cur_surf,
                    )?;
                    is_first = false;
                    cursor = wave.start_item;

                    let snapshot_surf = self.build_backdrop_snapshot(
                        cur_surf,
                        outer_backdrop_surf,
                        snap_surf,
                        surface_w,
                        surface_h,
                    )?;
                    self.execute_backdrop_wave(
                        &wave.span_indices,
                        snapshot_surf,
                        surface_w,
                        surface_h,
                        root_base_transform,
                    )?;
                }
                ScopeStep::Passthrough(p_span_idx) => {
                    let p_span = dl.effect_spans[*p_span_idx as usize];
                    total_ops += self.flush_scope_chunk(
                        root_span_idx,
                        depth,
                        cursor,
                        p_span.item_start,
                        is_first,
                        surface_w,
                        surface_h,
                        root_base_transform,
                        clear_color,
                        offscreen_root_clip_ignore,
                        baked_effect_id,
                        offscreen_slot_clip,
                        surf_a,
                        surf_b,
                        &mut cur_surf,
                    )?;
                    is_first = false;

                    let snapshot_surf = self.build_backdrop_snapshot(
                        cur_surf,
                        outer_backdrop_surf,
                        snap_surf,
                        surface_w,
                        surface_h,
                    )?;
                    let (p_ops, p_surf) = self.render_backdrop_scope(
                        *p_span_idx,
                        depth + 1,
                        surface_w,
                        surface_h,
                        root_base_transform,
                        AlphaColor::TRANSPARENT,
                        Some(snapshot_surf),
                        offscreen_root_clip_ignore,
                        baked_effect_id,
                        offscreen_slot_clip,
                    )?;
                    total_ops += p_ops;

                    // 将已独立隔离合成完成的 `p_surf` 一次性预乘 `SrcOver` 回贴到当前作用域表面。
                    self.composite_surface_src_over(p_surf, cur_surf, surface_w, surface_h)?;
                    cursor = p_span.item_end;
                }
            }
        }

        total_ops += self.flush_scope_chunk(
            root_span_idx,
            depth,
            cursor,
            root_span.item_end,
            is_first,
            surface_w,
            surface_h,
            root_base_transform,
            clear_color,
            offscreen_root_clip_ignore,
            baked_effect_id,
            offscreen_slot_clip,
            surf_a,
            surf_b,
            &mut cur_surf,
        )?;

        Ok((total_ops, cur_surf))
    }

    /// 将当前作用域区间 `[chunk_start, chunk_end)` 解析离屏子槽位并提交至 `cur_surf`（或混合乒乓表面）。
    #[allow(clippy::too_many_arguments)]
    fn flush_scope_chunk(
        &mut self,
        root_span_idx: u32,
        depth: usize,
        chunk_start: u32,
        chunk_end: u32,
        is_first: bool,
        surface_w: u32,
        surface_h: u32,
        root_base_transform: Affine,
        clear_color: AlphaColor<Srgb>,
        offscreen_root_clip_ignore: Option<ClipId>,
        baked_effect_id: Option<EffectId>,
        offscreen_slot_clip: Option<KurboRect>,
        surf_a: usize,
        surf_b: usize,
        cur_surf: &mut usize,
    ) -> Result<u64, RenderError> {
        if !is_first && chunk_start >= chunk_end {
            return Ok(0);
        }

        // 1. 先解析落在本 chunk 内的全部离屏子槽位（嵌套 Backdrop Root 优先，其次常规 `filter`/`mask`）。
        self.resolve_offscreen_spans_in_range(root_span_idx, chunk_start, chunk_end, depth)?;

        // 2. 将本 chunk 编码到当前（或乒乓）表面并立即提交。
        let needs_blend_pingpong = !is_first
            && chunk_has_unisolated_root_blend(
                self.frame,
                &self.tree.child_spans,
                root_span_idx,
                chunk_start,
                chunk_end,
            );
        let target_surf = if needs_blend_pingpong {
            let other = if *cur_surf == surf_a { surf_b } else { surf_a };
            let pipes = self.pipelines.as_mut().expect("pipelines");
            pipes
                .s09
                .ensure_backdrop_surface(&mut pipes.bg_cache, other, surface_w, surface_h);
            self.max_surfaces_used = self.max_surfaces_used.max(other + 1);
            other
        } else {
            *cur_surf
        };

        let (tex_w, tex_h) = {
            let pipes = self.pipelines.as_ref().expect("pipelines");
            let t = &pipes.s09.backdrop_surfaces[target_surf];
            (t.width, t.height)
        };

        let seed_tex_id = TextureId(BACKDROP_SEED_TEXTURE_ID_BASE | (depth as u64));
        let seed_info = if needs_blend_pingpong {
            let pipes = self.pipelines.as_ref().expect("pipelines");
            let cur_raw = self
                .device
                .raw_texture_view(pipes.s09.backdrop_surfaces[*cur_surf].view)
                .expect("backdrop seed raw view");
            self.bindings.insert(seed_tex_id, cur_raw);
            Some((seed_tex_id.0, surface_w, surface_h))
        } else {
            None
        };
        let fill_root_bg = (is_first
            && root_span_idx == 0
            && self
                .frame
                .property_trees
                .effects
                .get(EffectId::ROOT)
                .subtree_has_blend)
            .then_some(self.frame.palette.background);

        let chunk_scene = &mut self.pipelines.as_mut().expect("pipelines").offscreen_scene;
        super::reset_vello_scene(chunk_scene, tex_w as u16, tex_h as u16);
        let encoded = {
            let mut sink = crate::paint::VelloPaintSink::new(chunk_scene, self.resources);
            crate::paint::encode_span_range(
                root_span_idx,
                chunk_start,
                chunk_end,
                self.frame,
                &self.tree.child_spans,
                self.scale,
                self.frame.palette,
                self.max_filter_dims,
                root_base_transform,
                offscreen_slot_clip,
                offscreen_root_clip_ignore,
                baked_effect_id,
                seed_info,
                fill_root_bg,
                &self.resolved_filters,
                &self.resolved_backdrops,
                self.tile_budget,
                &mut sink,
            )?
        };
        self.glyph_fallbacks += encoded.glyph_fallbacks;

        let mut sub_recorder = self
            .device
            .create_command_recorder(Some("zenui backdrop chunk encoder"));
        {
            let mut options = RenderOptions::default();
            options.target_init = if is_first {
                TargetInit::Clear(ClearSettings::Viewport { color: clear_color })
            } else if needs_blend_pingpong {
                TargetInit::Clear(ClearSettings::Viewport {
                    color: AlphaColor::TRANSPARENT,
                })
            } else {
                TargetInit::SrcOver
            };
            let pipes = self.pipelines.as_ref().expect("pipelines");
            let dst_raw = self
                .device
                .raw_texture_view(pipes.s09.backdrop_surfaces[target_surf].view)
                .expect("backdrop target raw view");
            self.vello
                .render(
                    &pipes.offscreen_scene,
                    self.resources,
                    sub_recorder.raw_encoder_mut(),
                    RenderTarget {
                        view: &dst_raw,
                        depth_view: None,
                    },
                    self.bindings,
                    options,
                )
                .map_err(|error| RenderError::Render {
                    message: error.to_string(),
                })?;
        }
        let cmd = self.device.finish_recorder(sub_recorder);
        self.device
            .submit(cmd)
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })?;

        if needs_blend_pingpong {
            self.bindings.remove(seed_tex_id);
            *cur_surf = target_surf;
        }
        Ok(encoded.ops_encoded)
    }

    /// 为当前作用域的波次或子透传构造精确背景快照：
    /// 顶层/嵌套 Backdrop Root 直接返回 `cur_surf`；隔离透传层则将 `cur_surf` 预乘 `SrcOver`
    /// 合成在 `outer_backdrop_surf` 之上并写入 `snap_surf`。
    fn build_backdrop_snapshot(
        &mut self,
        cur_surf: usize,
        outer_backdrop_surf: Option<usize>,
        snap_surf: usize,
        surface_w: u32,
        surface_h: u32,
    ) -> Result<usize, RenderError> {
        let Some(outer_surf) = outer_backdrop_surf else {
            return Ok(cur_surf);
        };
        let pipes = self.pipelines.as_mut().expect("pipelines");
        pipes
            .s09
            .ensure_backdrop_surface(&mut pipes.bg_cache, snap_surf, surface_w, surface_h);
        self.max_surfaces_used = self.max_surfaces_used.max(snap_surf + 1);

        let dst_size = {
            let t = &pipes.s09.backdrop_surfaces[snap_surf];
            (t.width, t.height)
        };
        let full = AtlasSlot {
            x0: 0,
            y0: 0,
            width: surface_w,
            height: surface_h,
        };
        pipes.staging.clear();
        let copy_off = pipes.staging.push_affine_sample(
            full,
            dst_size,
            full,
            Affine::IDENTITY,
            EdgeMode::Clamp,
        );
        let over_off = pipes.staging.push_affine_sample(
            full,
            dst_size,
            full,
            Affine::IDENTITY,
            EdgeMode::Clamp,
        );
        pipes.upload_staged_uniforms();

        let outer_id = pipes
            .bg_cache
            .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[outer_surf]);
        let cur_id = pipes
            .bg_cache
            .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[cur_surf]);
        let mut sub_recorder = self
            .device
            .create_command_recorder(Some("zenui backdrop passthrough snapshot encoder"));
        let dst_view = pipes.s09.backdrop_surfaces[snap_surf].view;
        pipes.s09.encode_pass_batch(
            &mut sub_recorder,
            dst_view,
            true,
            [
                (
                    S09PassKind::AffineSample,
                    pipes.bg_cache.get_tex1(outer_id),
                    copy_off,
                ),
                (
                    S09PassKind::AffineSampleSrcOver,
                    pipes.bg_cache.get_tex1(cur_id),
                    over_off,
                ),
            ],
        );
        let cmd = self.device.finish_recorder(sub_recorder);
        self.device
            .submit(cmd)
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })?;
        Ok(snap_surf)
    }

    /// 将 `src_surf` 的 `[0..surface_w, 0..surface_h)` 区域以预乘 `SrcOver` 合成到 `dst_surf`。
    fn composite_surface_src_over(
        &mut self,
        src_surf: usize,
        dst_surf: usize,
        surface_w: u32,
        surface_h: u32,
    ) -> Result<(), RenderError> {
        let pipes = self.pipelines.as_mut().expect("pipelines");
        let dst_size = {
            let t = &pipes.s09.backdrop_surfaces[dst_surf];
            (t.width, t.height)
        };
        let full = AtlasSlot {
            x0: 0,
            y0: 0,
            width: surface_w,
            height: surface_h,
        };
        pipes.staging.clear();
        let over_off = pipes.staging.push_affine_sample(
            full,
            dst_size,
            full,
            Affine::IDENTITY,
            EdgeMode::Clamp,
        );
        pipes.upload_staged_uniforms();

        let src_id = pipes
            .bg_cache
            .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[src_surf]);
        let mut sub_recorder = self
            .device
            .create_command_recorder(Some("zenui backdrop passthrough composite encoder"));
        let dst_view = pipes.s09.backdrop_surfaces[dst_surf].view;
        pipes.s09.encode_pass(
            &mut sub_recorder,
            S09PassKind::AffineSampleSrcOver,
            dst_view,
            false,
            pipes.bg_cache.get_tex1(src_id),
            over_off,
        );
        let cmd = self.device.finish_recorder(sub_recorder);
        self.device
            .submit(cmd)
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })
    }

    /// 解析严格落在 `[range_start, range_end)` 内的所有 `needs_offscreen_slot()` 后代 span。
    fn resolve_offscreen_spans_in_range(
        &mut self,
        root_span_idx: u32,
        range_start: u32,
        range_end: u32,
        depth: usize,
    ) -> Result<(), RenderError> {
        if range_start >= range_end {
            return Ok(());
        }
        let dl = &self.frame.display_list;
        let pt = &self.frame.property_trees;

        // 收集区间内所有尚未解析的离屏后代 span（不越过嵌套 Backdrop Root 或隔离透传层内部）。
        let mut nested_brs: Vec<(u32, u32)> = Vec::new();
        let mut regular_offscreen: HashSet<u32> = HashSet::new();
        let mut stack: Vec<u32> = Vec::new();
        for &child_idx in &self.tree.child_spans[root_span_idx as usize] {
            let child = dl.effect_spans[child_idx as usize];
            if child.item_end > range_start && child.item_start < range_end {
                stack.push(child_idx);
            }
        }
        while let Some(si) = stack.pop() {
            if self.resolved_filters.contains_key(&si) {
                continue;
            }
            let span = dl.effect_spans[si as usize];
            let eff = pt.effects.get(span.effect_id);
            if eff.is_invisible() || span.item_start >= span.item_end {
                continue;
            }
            if eff.is_nested_backdrop_root() {
                if span.item_start >= range_start && span.item_end <= range_end {
                    nested_brs.push((self.tree.subtree_depth[si as usize], si));
                }
                continue;
            }
            if eff.is_isolated_backdrop_passthrough() {
                // 隔离透传层由 `render_backdrop_scope` 独立递归，其内部离屏槽位在递归时按段解析。
                continue;
            }
            if eff.needs_offscreen_slot()
                && span.item_start >= range_start
                && span.item_end <= range_end
            {
                regular_offscreen.insert(si);
            }
            for &c in &self.tree.child_spans[si as usize] {
                let cs = dl.effect_spans[c as usize];
                if cs.item_end > range_start && cs.item_start < range_end {
                    stack.push(c);
                }
            }
        }

        // 1. 先按子树深度升序解析同层嵌套 Backdrop Root（同层互无祖先关系，供外层 `filter`/`mask` 直接采样）。
        nested_brs.sort_by_key(|&(d, si)| (d, si));
        for (_, br_span_idx) in nested_brs {
            self.render_nested_backdrop_root_to_slot(br_span_idx, depth + 1)?;
        }

        // 2. 再解析本区间内其余常规 `filter` / `mask` 离屏槽位（含同时带 `backdrop-filter` 的渐进模糊元素）。
        if !regular_offscreen.is_empty() {
            execute_filter_graph_into(
                self.device,
                self.format,
                self.viewport_phys,
                self.max_filter_dims,
                self.scale,
                self.frame,
                Some(&regular_offscreen),
                true,
                self.vello,
                self.resources,
                self.pipelines,
                self.bindings,
                &mut self.resolved_filters,
                &self.resolved_backdrops,
                &mut self.output_page_idx,
                &mut self.glyph_fallbacks,
                self.tile_budget,
            )?;
        }
        Ok(())
    }

    /// 递归执行单个嵌套 Backdrop Root（`opacity < 1` / `filter` / `mask` / `clip-path` / `mix-blend-mode` /
    /// 外层 `backdrop-filter` 且含后代 `backdrop-filter`），随后依次施加自身 `filter` 与 `mask` 并输出至 `level_outputs`。
    fn render_nested_backdrop_root_to_slot(
        &mut self,
        span_idx: u32,
        depth: usize,
    ) -> Result<(), RenderError> {
        let vp_rect = Rect::new(
            0.0,
            0.0,
            f32::from(self.viewport_phys.0) / self.scale.max(1e-6),
            f32::from(self.viewport_phys.1) / self.scale.max(1e-6),
        );
        let Some(task) = plan_filter_task(
            span_idx,
            self.tree.subtree_depth[span_idx as usize],
            self.tree.span_input_bounds[span_idx as usize],
            self.frame,
            self.scale,
            vp_rect,
            self.max_dim,
        ) else {
            return Ok(());
        };

        let br_span = self.frame.display_list.effect_spans[span_idx as usize];
        let br_eff = self.frame.property_trees.effects.get(br_span.effect_id);
        let br_slot_clip = Some(KurboRect::new(
            0.0,
            0.0,
            f64::from(task.slot_w),
            f64::from(task.slot_h),
        ));
        let (_, surf_idx) = self.render_backdrop_scope(
            span_idx,
            depth,
            task.slot_w,
            task.slot_h,
            task.slot_base_transform,
            AlphaColor::TRANSPARENT,
            None,
            Some(br_eff.clip_id),
            Some(br_span.effect_id),
            br_slot_clip,
        )?;

        let page_idx = self.output_page_idx;
        let tex_id = TextureId(FILTER_ATLAS_TEXTURE_ID_BASE | (page_idx as u64));
        let slot = AtlasSlot {
            x0: 0,
            y0: 0,
            width: task.slot_w,
            height: task.slot_h,
        };
        let needs_c = task_needs_scratch_c(&task);

        if task.ops.is_empty() && !task.has_mask {
            // 纯隔离 Backdrop Root（如 `opacity < 1` / `clip-path` / `mix-blend-mode` / 外层 `backdrop-filter`）：
            // 直接 1:1 拷入 `level_outputs[page_idx]`。
            let pipes = self.pipelines.as_mut().expect("pipelines");
            pipes.ensure_level_output(page_idx, task.slot_w, task.slot_h);
            let out_size = {
                let t = &pipes.level_outputs[page_idx];
                (t.width, t.height)
            };
            pipes.staging.clear();
            let u_off = pipes.staging.push_affine_sample(
                slot,
                out_size,
                slot,
                Affine::IDENTITY,
                EdgeMode::Transparent,
            );
            pipes.upload_staged_uniforms();
            let src_id = pipes
                .bg_cache
                .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[surf_idx]);
            let mut sub_recorder = self
                .device
                .create_command_recorder(Some("zenui nested backdrop copy encoder"));
            pipes.s09.encode_pass(
                &mut sub_recorder,
                S09PassKind::AffineSample,
                pipes.level_outputs[page_idx].view,
                true,
                pipes.bg_cache.get_tex1(src_id),
                u_off,
            );
            let cmd = self.device.finish_recorder(sub_recorder);
            self.device
                .submit(cmd)
                .map_err(|error| RenderError::Render {
                    message: error.to_string(),
                })?;
            let out_raw = self
                .device
                .raw_texture_view(pipes.level_outputs[page_idx].view)
                .expect("nested backdrop level output raw view");
            self.bindings.insert(tex_id, out_raw);
        } else {
            // 嵌套 Backdrop Root 自身还带有 `filter` 和/或 `mask`：先拷入 `ScratchA`，再按 W3C 顺序执行 `filter -> mask`。
            let mut cleared_output = false;
            let content_role = {
                let pipes = self.pipelines.as_mut().expect("pipelines");
                pipes.ensure_scratch_a(task.slot_w, task.slot_h);
                pipes.ensure_scratch_b(task.slot_w, task.slot_h);
                if needs_c {
                    pipes.ensure_scratch_c(task.slot_w, task.slot_h);
                }
                pipes.ensure_level_output(page_idx, task.slot_w, task.slot_h);

                let tex_sizes = pool_sizes_for(pipes, page_idx, needs_c);
                pipes.staging.clear();
                let copy_off = pipes.staging.push_affine_sample(
                    slot,
                    tex_sizes.a,
                    slot,
                    Affine::IDENTITY,
                    EdgeMode::Transparent,
                );
                let mut scheduled: Vec<ScheduledPass> = Vec::new();
                let role = if task.has_mask {
                    if task.ops.is_empty() {
                        TexRole::ScratchA
                    } else {
                        schedule_slot_passes_with_edge(
                            &task.ops,
                            task.scale_x,
                            task.scale_y,
                            task.offset_sign_x,
                            task.offset_sign_y,
                            slot,
                            None,
                            EdgeMode::Transparent,
                            tex_sizes,
                            &mut pipes.staging,
                            &mut scheduled,
                        )
                    }
                } else {
                    schedule_slot_passes_with_edge(
                        &task.ops,
                        task.scale_x,
                        task.scale_y,
                        task.offset_sign_x,
                        task.offset_sign_y,
                        slot,
                        Some(TexRole::LevelOutput),
                        EdgeMode::Transparent,
                        tex_sizes,
                        &mut pipes.staging,
                        &mut scheduled,
                    )
                };
                pipes.upload_staged_uniforms();
                let copy_id = pipes
                    .bg_cache
                    .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[surf_idx]);
                let mut sub_recorder = self
                    .device
                    .create_command_recorder(Some("zenui nested backdrop filter encoder"));
                pipes.s09.encode_pass(
                    &mut sub_recorder,
                    S09PassKind::AffineSample,
                    pipes.scratch_a.as_ref().expect("scratch A").view,
                    true,
                    pipes.bg_cache.get_tex1(copy_id),
                    copy_off,
                );
                pipes.encode_scheduled_passes(
                    &mut sub_recorder,
                    &scheduled,
                    false,
                    page_idx,
                    &mut cleared_output,
                );
                let cmd = self.device.finish_recorder(sub_recorder);
                self.device
                    .submit(cmd)
                    .map_err(|error| RenderError::Render {
                        message: error.to_string(),
                    })?;
                role
            };

            let has_mask = task.has_mask;
            let slot_w = task.slot_w;
            let slot_h = task.slot_h;
            let composite_transform = task.composite_transform;
            let quality = task.quality;
            if has_mask {
                let packed = [PackedTask { task, slot }];
                let roles = [Some(content_role)];
                let pipes = self.pipelines.as_mut().expect("pipelines");
                execute_mask_page(
                    self.device,
                    self.scale,
                    self.frame,
                    &packed,
                    &roles,
                    slot_w,
                    slot_h,
                    page_idx,
                    &mut cleared_output,
                    self.vello,
                    self.resources,
                    pipes,
                    self.bindings,
                    self.tile_budget,
                )?;
            }
            let pipes = self.pipelines.as_ref().expect("pipelines");
            let out_page = &pipes.level_outputs[page_idx];
            let out_view_id = out_page.view;
            let out_atlas_size = (out_page.width, out_page.height);
            let out_raw = self
                .device
                .raw_texture_view(out_view_id)
                .expect("nested backdrop level output raw view");
            self.bindings.insert(tex_id, out_raw);
            self.resolved_filters.insert(
                span_idx,
                ResolvedFilterSlot {
                    texture_id: tex_id.0,
                    view_id: out_view_id,
                    atlas_size: out_atlas_size,
                    region: vello_gpu::RectU16::new(0, 0, slot_w as u16, slot_h as u16),
                    composite_transform,
                    width: slot_w,
                    height: slot_h,
                    quality,
                },
            );
            self.output_page_idx += 1;
            return Ok(());
        }

        let pipes = self.pipelines.as_ref().expect("pipelines");
        let out_page = &pipes.level_outputs[page_idx];
        self.resolved_filters.insert(
            span_idx,
            ResolvedFilterSlot {
                texture_id: tex_id.0,
                view_id: out_page.view,
                atlas_size: (out_page.width, out_page.height),
                region: vello_gpu::RectU16::new(0, 0, task.slot_w as u16, task.slot_h as u16),
                composite_transform: task.composite_transform,
                width: task.slot_w,
                height: task.slot_h,
                quality: task.quality,
            },
        );
        self.output_page_idx += 1;
        Ok(())
    }

    /// 批量执行单个波次内全部 `backdrop-filter` 消费者：从 `src_surf_idx` 经 `AffineSample (EdgeMode::Clamp)`
    /// 抽取并运行 `EdgeMode::Clamp` WGSL 滤波链，写入 `backdrop_outputs` 并登记到 `resolved_backdrops`。
    fn execute_backdrop_wave(
        &mut self,
        wave_spans: &[u32],
        src_surf_idx: usize,
        surface_w: u32,
        surface_h: u32,
        root_base_transform: Affine,
    ) -> Result<(), RenderError> {
        let mut tasks: Vec<FilterTask> = Vec::with_capacity(wave_spans.len());
        for &span_idx in wave_spans {
            if let Some(task) = plan_backdrop_task(
                span_idx,
                self.frame,
                self.scale,
                self.viewport_phys,
                surface_w,
                surface_h,
                root_base_transform,
                self.max_dim,
            ) {
                tasks.push(task);
            }
        }
        if tasks.is_empty() {
            return Ok(());
        }

        let pages = shelf_pack_pages(tasks, self.max_dim);
        let src_rect = AtlasSlot {
            x0: 0,
            y0: 0,
            width: surface_w,
            height: surface_h,
        };

        for (atlas_w, atlas_h, packed_tasks) in pages {
            let bd_page = self.backdrop_page_idx;
            let tex_id = TextureId(BACKDROP_ATLAS_TEXTURE_ID_BASE | (bd_page as u64));
            let needs_c = packed_tasks.iter().any(|p| task_needs_scratch_c(&p.task));

            let pipes = self.pipelines.as_mut().expect("pipelines");
            pipes.ensure_scratch_a(atlas_w, atlas_h);
            pipes.ensure_scratch_b(atlas_w, atlas_h);
            if needs_c {
                pipes.ensure_scratch_c(atlas_w, atlas_h);
            }
            pipes
                .s09
                .ensure_backdrop_output(&mut pipes.bg_cache, bd_page, atlas_w, atlas_h);

            let tex_sizes = {
                let a = pipes.scratch_a.as_ref().expect("scratch A");
                let b = pipes.scratch_b.as_ref().expect("scratch B");
                let c = if needs_c {
                    let t = pipes.scratch_c.as_ref().expect("scratch C");
                    (t.width, t.height)
                } else {
                    (1, 1)
                };
                let out = &pipes.s09.backdrop_outputs[bd_page];
                PoolSizes {
                    a: (a.width, a.height),
                    b: (b.width, b.height),
                    c,
                    out: (out.width, out.height),
                }
            };

            pipes.staging.clear();
            let mut extract_offsets: Vec<u32> = Vec::with_capacity(packed_tasks.len());
            let mut slot_queues: Vec<Vec<ScheduledPass>> = Vec::with_capacity(packed_tasks.len());
            for pt in &packed_tasks {
                let local_to_src = root_base_transform * pt.task.composite_transform;
                let u_off = pipes.staging.push_affine_sample(
                    pt.slot,
                    tex_sizes.a,
                    src_rect,
                    local_to_src,
                    EdgeMode::Clamp,
                );
                extract_offsets.push(u_off);

                let mut q = Vec::new();
                schedule_slot_passes_with_edge(
                    &pt.task.ops,
                    pt.task.scale_x,
                    pt.task.scale_y,
                    pt.task.offset_sign_x,
                    pt.task.offset_sign_y,
                    pt.slot,
                    Some(TexRole::LevelOutput),
                    EdgeMode::Clamp,
                    tex_sizes,
                    &mut pipes.staging,
                    &mut q,
                );
                if !q.is_empty() {
                    slot_queues.push(q);
                }
            }
            let scheduled = coalesce_independent_slot_passes(&slot_queues);

            pipes.upload_staged_uniforms();
            let mut sub_recorder = self
                .device
                .create_command_recorder(Some("zenui backdrop wave encoder"));

            // 1. 单次 `RenderPass` 从当前 Backdrop 表面按 `EdgeMode::Clamp` 批量抽取全部槽位至 `ScratchA`。
            {
                let extract_id = pipes
                    .bg_cache
                    .ensure_tex1(pipes.tex1_bgl, &pipes.s09.backdrop_surfaces[src_surf_idx]);
                let scratch_a_view = pipes.scratch_a.as_ref().expect("scratch A").view;
                let extract_bg = pipes.bg_cache.get_tex1(extract_id);
                pipes.s09.encode_pass_batch(
                    &mut sub_recorder,
                    scratch_a_view,
                    true,
                    extract_offsets
                        .iter()
                        .map(|&u_off| (S09PassKind::AffineSample, extract_bg, u_off)),
                );
            }

            // 2. 按同目标合批执行全部 `EdgeMode::Clamp` WGSL 滤波链并写入 `backdrop_outputs[bd_page]`。
            let mut cleared_output = false;
            pipes.encode_scheduled_passes(
                &mut sub_recorder,
                &scheduled,
                true,
                bd_page,
                &mut cleared_output,
            );

            let cmd = self.device.finish_recorder(sub_recorder);
            self.device
                .submit(cmd)
                .map_err(|error| RenderError::Render {
                    message: error.to_string(),
                })?;
            let bd_page_tex = &pipes.s09.backdrop_outputs[bd_page];
            let bd_view_id = bd_page_tex.view;
            let bd_atlas_size = (bd_page_tex.width, bd_page_tex.height);
            let bd_out_raw = self
                .device
                .raw_texture_view(bd_view_id)
                .expect("backdrop output raw view");
            self.bindings.insert(tex_id, bd_out_raw);

            for pt in packed_tasks {
                let eff_id =
                    self.frame.display_list.effect_spans[pt.task.span_idx as usize].effect_id;
                let region = vello_gpu::RectU16::new(
                    pt.slot.x0 as u16,
                    pt.slot.y0 as u16,
                    pt.slot.x1() as u16,
                    pt.slot.y1() as u16,
                );
                self.resolved_backdrops.insert(
                    eff_id,
                    ResolvedFilterSlot {
                        texture_id: tex_id.0,
                        view_id: bd_view_id,
                        atlas_size: bd_atlas_size,
                        region,
                        composite_transform: pt.task.composite_transform,
                        width: pt.task.slot_w,
                        height: pt.task.slot_h,
                        quality: pt.task.quality,
                    },
                );
            }
            self.backdrop_page_idx += 1;
        }
        Ok(())
    }
}
