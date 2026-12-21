//! S09 统一 WGSL Render-Graph v2 执行器：多图层 CSS `mask-*` 合成与 CSS `backdrop-filter`
//! 递归 Backdrop Root / 依赖波次合批（Dependency Wave Batching）。
//!
//! 关键不变量：
//! - `mask` 严格按 W3C 顺序在 `filter` 之后执行，图层按声明逆序（`N-1 -> 0`）从底到顶合成，
//!   同时支持 `alpha`/`luminance`、`add`/`subtract`/`intersect`/`exclude` 与 `none` 透明黑层；
//! - `backdrop-filter` 严格按 W3C Filter Effects 2 Backdrop Root 边界隔离：`<overlay>`、`transform`
//!   与 `isolation: isolate` 透传外层背景，而 `opacity < 1`、`filter`、`backdrop-filter`、`mask`、
//!   `clip-path`、`mix-blend-mode != normal` 建立独立嵌套 Backdrop Root 离屏表面；
//! - 同 Backdrop Root 内互不依赖的 `backdrop-filter` 卡片合批进同一波次，每波次单次货架打包与
//!   `EdgeMode::Clamp` 滤波，兼顾轴对齐 1:1 零糊边与旋转/斜切预旋转局部空间精确滤波。

use std::collections::{HashMap, HashSet};

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::kurbo::{Affine, Rect as KurboRect};
use vello_gpu::peniko::ImageQuality;
use vello_gpu::{
    ClearSettings, RenderOptions, RenderTarget, TargetInit, TextureBindings, TextureId,
};
use wgpu::{CommandEncoder, CommandEncoderDescriptor, Device, Queue, TextureFormat, TextureView};
use zenui_style::cascade::{BlendModeVal, FilterOp};

use crate::gpu::RenderError;
use crate::layout::geometry::Rect;
use crate::paint::{EncodeStats, PaintFrame, ResolvedFilterSlot};
use crate::scene::{ClipId, EffectId};

use super::filter_graph::{
    ATLAS_SLOT_GUTTER, FILTER_ATLAS_TEXTURE_ID_BASE, FilterTask, PackedTask, PoolSizes,
    ScheduledPass, SpanTreeBounds, TexRole, build_span_tree_and_bounds, execute_filter_graph_into,
    expand_single_op, intersect_rect, item_unclipped_world_bounds, map_rect_affine,
    plan_filter_task, pool_sizes_for, schedule_slot_passes_with_edge, shelf_pack_pages,
    task_needs_scratch_c, view_of_role,
};
use super::filter_pipeline::{AtlasSlot, EdgeMode, FilterPipelines, UniformStaging};
use super::mask_pipeline::{MaskCompositeOp, S09PassKind};

/// `backdrop-filter` 离屏图集输出页专用 `TextureId` 高位保留段。
const BACKDROP_ATLAS_TEXTURE_ID_BASE: u64 = (1_u64 << 63) | (1_u64 << 62);

/// 波次含根级未隔离 `mix-blend-mode` 时用于乒乓传递底层画面的临时 `TextureId` 高位段。
const BACKDROP_SEED_TEXTURE_ID_BASE: u64 = (1_u64 << 63) | (1_u64 << 61);

/// 对单张离屏图集页中所有带 CSS `mask-*` 的槽位执行自底向上多层蒙版合成，并写入 `LevelOutput`。
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_mask_page(
    device: &Device,
    queue: &Queue,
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
    staging: &mut UniformStaging,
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

    pipes.s09.ensure_mask_layer_tex(device, atlas_w, atlas_h);
    pipes.s09.ensure_mask_accum_a(device, atlas_w, atlas_h);
    if max_layers > 1 {
        pipes.s09.ensure_mask_accum_b(device, atlas_w, atlas_h);
    }

    let (ml_w, ml_h) = {
        let t = pipes.s09.mask_layer_tex.as_ref().expect("mask layer tex");
        (t.width, t.height)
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
        let mut mask_scene = vello_gpu::Scene::new(ml_w as u16, ml_h as u16);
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
            crate::paint::encode_mask_layer_offscreen(
                mask,
                layer_idx,
                world,
                scale,
                slot_base,
                slot_clip,
                tile_budget,
                &mut mask_scene,
            );
            active_indices.push((ti, layer_idx));
            final_accum_is_a[ti] = dst_is_a;
        }

        let mut sub_encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("zenui mask layer encoder"),
        });
        {
            let mut options = RenderOptions::default();
            options.target_init = TargetInit::Clear(ClearSettings::Viewport {
                color: AlphaColor::TRANSPARENT,
            });
            let ml_view = &pipes
                .s09
                .mask_layer_tex
                .as_ref()
                .expect("mask layer tex")
                .view;
            vello
                .render(
                    &mask_scene,
                    resources,
                    &mut sub_encoder,
                    RenderTarget {
                        view: ml_view,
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
        staging.clear();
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
            let u_off =
                staging.push_mask_composite(pt_task.slot, dst_accum_size, pt_task.slot, mode, op);
            comp_offsets.push((ti, u_off));
        }

        let is_final_step = step + 1 == max_layers;
        let mut apply_offsets: Vec<(usize, TexRole, bool, u32)> = Vec::new();
        if is_final_step {
            for (ti, pt_task) in packed_tasks.iter().enumerate() {
                let Some(content_role) = content_roles[ti] else {
                    continue;
                };
                let u_off =
                    staging.push_apply_mask(pt_task.slot, out_size, pt_task.slot, pt_task.slot);
                apply_offsets.push((ti, content_role, final_accum_is_a[ti], u_off));
            }
        }

        // 3. Phase B：上传本步 Uniform。
        pipes.upload_uniforms(device, queue, staging.as_bytes());

        // 4. Phase C：录制 `MaskComposite` 与末步 `ApplyMask`。
        {
            let ml_view = &pipes
                .s09
                .mask_layer_tex
                .as_ref()
                .expect("mask layer tex")
                .view;
            let (dst_accum_view, src_accum_view) = if dst_is_a {
                let a = &pipes.s09.mask_accum_a.as_ref().expect("mask accum A").view;
                let b = pipes.s09.mask_accum_b.as_ref().map_or(ml_view, |t| &t.view);
                (a, b)
            } else {
                let a = &pipes.s09.mask_accum_a.as_ref().expect("mask accum A").view;
                let b = &pipes.s09.mask_accum_b.as_ref().expect("mask accum B").view;
                (b, a)
            };
            let comp_bg = pipes.make_tex2_bg(device, ml_view, src_accum_view);
            for &(_, u_off) in &comp_offsets {
                pipes.s09.encode_pass(
                    &mut sub_encoder,
                    S09PassKind::MaskComposite,
                    dst_accum_view,
                    false,
                    &comp_bg,
                    u_off,
                );
            }
        }

        if is_final_step {
            let out_view = &pipes.level_outputs[output_page_idx].view;
            for &(_, content_role, mask_is_a, u_off) in &apply_offsets {
                let content_view = view_of_role(pipes, output_page_idx, content_role);
                let mask_view = if mask_is_a {
                    &pipes.s09.mask_accum_a.as_ref().expect("mask accum A").view
                } else {
                    &pipes.s09.mask_accum_b.as_ref().expect("mask accum B").view
                };
                let apply_bg = pipes.make_tex2_bg(device, content_view, mask_view);
                let clear_dst = !*cleared_output;
                if clear_dst {
                    *cleared_output = true;
                }
                pipes.s09.encode_pass(
                    &mut sub_encoder,
                    S09PassKind::ApplyMask,
                    out_view,
                    clear_dst,
                    &apply_bg,
                    u_off,
                );
            }
        }

        queue.submit(Some(sub_encoder.finish()));
    }

    Ok(())
}

/// 当帧内存在至少一个活跃 `backdrop-filter` 时，运行统一 WGSL Render-Graph v2（递归 Backdrop Root
/// + 依赖波次合批 + 离屏滤镜/蒙版 + 最终 1:1 拷屏到调用方 `target`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn render_frame_with_backdrops(
    device: &Device,
    queue: &Queue,
    format: TextureFormat,
    viewport_phys: (u16, u16),
    max_filter_dims: (u32, u32),
    scale: f32,
    frame: &PaintFrame,
    target: &TextureView,
    depth_view: Option<&TextureView>,
    encoder: &mut CommandEncoder,
    vello: &mut vello_gpu::Renderer,
    resources: &mut vello_gpu::Resources,
    pipelines: &mut Option<FilterPipelines>,
    bindings: &mut TextureBindings,
    tile_budget: &mut usize,
) -> Result<EncodeStats, RenderError> {
    let max_dim = device
        .limits()
        .max_texture_dimension_2d
        .min(u32::from(u16::MAX))
        .min(max_filter_dims.0.max(max_filter_dims.1))
        .max(64);
    let tree = build_span_tree_and_bounds(frame);
    let pipes = pipelines.get_or_insert_with(|| FilterPipelines::new(device, format));
    pipes.note_active_frame();

    let mut ctx = BackdropGraphCtx {
        device,
        queue,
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

    let root_consumers = collect_direct_backdrop_consumers(frame, &tree.child_spans, 0);
    if root_consumers.is_empty() {
        // 所有 `backdrop-filter` 均位于嵌套 Backdrop Root 内：先解析全部根下离屏槽位，再直绘调用方 `target`（零额外全屏表面）。
        let root_span = frame.display_list.effect_spans[0];
        ctx.resolve_offscreen_spans_in_range(0, root_span.item_start, root_span.item_end, 0)?;

        let mut vello_scene = vello_gpu::Scene::new(viewport_phys.0, viewport_phys.1);
        let encoded = crate::paint::encode(
            frame,
            scale,
            frame.palette,
            max_filter_dims,
            &ctx.resolved_filters,
            &ctx.resolved_backdrops,
            ctx.tile_budget,
            &mut vello_scene,
            ctx.resources,
        )?;
        ctx.glyph_fallbacks += encoded.glyph_fallbacks;

        let mut options = RenderOptions::default();
        options.target_init = TargetInit::Clear(ClearSettings::Viewport {
            color: crate::paint::color(frame.palette.background),
        });
        ctx.vello
            .render(
                &vello_scene,
                ctx.resources,
                encoder,
                RenderTarget {
                    view: target,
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
            pipes.s09.note_used_backdrop_resources(max_surfs, bd_pages);
        }
        return Ok(EncodeStats {
            glyph_fallbacks: gf,
            ops_encoded: encoded.ops_encoded,
        });
    }

    let (ops_encoded, final_surf_idx) = ctx.render_backdrop_root(
        0,
        0,
        u32::from(viewport_phys.0),
        u32::from(viewport_phys.1),
        Affine::IDENTITY,
        crate::paint::color(frame.palette.background),
    )?;

    let out_pages = ctx.output_page_idx;
    let bd_pages = ctx.backdrop_page_idx;
    let max_surfs = ctx.max_surfaces_used;
    let gf = ctx.glyph_fallbacks;
    let pipes = ctx.pipelines.as_mut().expect("pipelines initialized");
    let src_view = &pipes.s09.backdrop_surfaces[final_surf_idx].view;
    let src_bg = pipes.make_tex1_bg(device, src_view);
    pipes.s09.encode_final_blit(
        queue,
        encoder,
        target,
        &src_bg,
        u32::from(viewport_phys.0),
        u32::from(viewport_phys.1),
    );
    pipes.note_used_level_outputs(out_pages);
    pipes.s09.note_used_backdrop_resources(max_surfs, bd_pages);

    Ok(EncodeStats {
        glyph_fallbacks: gf,
        ops_encoded,
    })
}

struct BackdropGraphCtx<'a> {
    device: &'a Device,
    queue: &'a Queue,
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
    /// 渲染一个 Backdrop Root 效果组（`root_span_idx == 0` 为视口根，`!= 0` 为嵌套 Backdrop Root），
    /// 返回 `(ops_encoded, final_backdrop_surface_idx)`。
    fn render_backdrop_root(
        &mut self,
        root_span_idx: u32,
        depth: usize,
        surface_w: u32,
        surface_h: u32,
        root_base_transform: Affine,
        clear_color: AlphaColor<Srgb>,
    ) -> Result<(u64, usize), RenderError> {
        let dl = &self.frame.display_list;
        let pt = &self.frame.property_trees;
        let root_span = dl.effect_spans[root_span_idx as usize];
        let consumers =
            collect_direct_backdrop_consumers(self.frame, &self.tree.child_spans, root_span_idx);
        let waves = partition_backdrop_waves(self.frame, &consumers);

        let surf_a = depth * 2;
        let surf_b = depth * 2 + 1;
        {
            let pipes = self.pipelines.as_mut().expect("pipelines");
            pipes
                .s09
                .ensure_backdrop_surface(self.device, surf_a, surface_w, surface_h);
        }
        self.max_surfaces_used = self.max_surfaces_used.max(surf_a + 1);
        let mut cur_surf = surf_a;
        let mut total_ops = 0_u64;

        let slot_clip = (root_span_idx != 0)
            .then(|| KurboRect::new(0.0, 0.0, f64::from(surface_w), f64::from(surface_h)));

        let chunk_count = waves.len() + 1;
        for c in 0..chunk_count {
            let chunk_start = if c == 0 {
                root_span.item_start
            } else {
                waves[c - 1].start_item
            };
            let chunk_end = if c < waves.len() {
                waves[c].start_item
            } else {
                root_span.item_end
            };

            // 1. 先解析落在本 chunk 内的全部离屏子槽位（嵌套 Backdrop Root 优先，其次常规 `filter`/`mask`）。
            self.resolve_offscreen_spans_in_range(root_span_idx, chunk_start, chunk_end, depth)?;

            // 2. 将本 chunk 编码到当前（或乒乓）Backdrop 表面并立即提交。
            let is_first = c == 0;
            let needs_blend_pingpong = !is_first
                && chunk_has_unisolated_root_blend(
                    self.frame,
                    &self.tree.child_spans,
                    root_span_idx,
                    chunk_start,
                    chunk_end,
                );
            let target_surf = if needs_blend_pingpong {
                let other = if cur_surf == surf_a { surf_b } else { surf_a };
                let pipes = self.pipelines.as_mut().expect("pipelines");
                pipes
                    .s09
                    .ensure_backdrop_surface(self.device, other, surface_w, surface_h);
                self.max_surfaces_used = self.max_surfaces_used.max(other + 1);
                other
            } else {
                cur_surf
            };

            let (tex_w, tex_h) = {
                let pipes = self.pipelines.as_ref().expect("pipelines");
                let t = &pipes.s09.backdrop_surfaces[target_surf];
                (t.width, t.height)
            };

            let seed_tex_id = TextureId(BACKDROP_SEED_TEXTURE_ID_BASE | (depth as u64));
            let seed_info = if needs_blend_pingpong {
                let pipes = self.pipelines.as_ref().expect("pipelines");
                self.bindings.insert(
                    seed_tex_id,
                    pipes.s09.backdrop_surfaces[cur_surf].view.clone(),
                );
                Some((seed_tex_id, surface_w, surface_h))
            } else {
                None
            };
            let fill_root_bg = (is_first
                && root_span_idx == 0
                && pt.effects.get(EffectId::ROOT).subtree_has_blend)
                .then_some(self.frame.palette.background);

            let mut vello_scene = vello_gpu::Scene::new(tex_w as u16, tex_h as u16);
            let encoded = crate::paint::encode_span_range(
                root_span_idx,
                chunk_start,
                chunk_end,
                self.frame,
                &self.tree.child_spans,
                self.scale,
                self.frame.palette,
                self.max_filter_dims,
                root_base_transform,
                slot_clip,
                seed_info,
                fill_root_bg,
                &self.resolved_filters,
                &self.resolved_backdrops,
                self.tile_budget,
                &mut vello_scene,
                self.resources,
            )?;
            self.glyph_fallbacks += encoded.glyph_fallbacks;
            total_ops += encoded.ops_encoded;

            let mut sub_encoder = self
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("zenui backdrop chunk encoder"),
                });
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
                let dst_view = &self
                    .pipelines
                    .as_ref()
                    .expect("pipelines")
                    .s09
                    .backdrop_surfaces[target_surf]
                    .view;
                self.vello
                    .render(
                        &vello_scene,
                        self.resources,
                        &mut sub_encoder,
                        RenderTarget {
                            view: dst_view,
                            depth_view: None,
                        },
                        self.bindings,
                        options,
                    )
                    .map_err(|error| RenderError::Render {
                        message: error.to_string(),
                    })?;
            }
            self.queue.submit(Some(sub_encoder.finish()));

            if needs_blend_pingpong {
                self.bindings.remove(seed_tex_id);
                cur_surf = target_surf;
            }

            // 3. 若紧随其后存在波次 `W_c`，从当前表面 `cur_surf` 批量提取并滤波全部波次成员。
            if c < waves.len() {
                self.execute_backdrop_wave(
                    &waves[c].span_indices,
                    cur_surf,
                    surface_w,
                    surface_h,
                    root_base_transform,
                )?;
            }
        }

        Ok((total_ops, cur_surf))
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

        // 收集区间内所有尚未解析的离屏后代 span（不越过嵌套 Backdrop Root 内部，由递归自行处理）。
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
                // 不展开其子 span，交由 `render_nested_backdrop_root_to_slot` 递归处理。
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

        // 1. 先按嵌套深度从深到浅解析嵌套 Backdrop Root（保证外层 `filter`/`mask` 可直接采样它们）。
        nested_brs.sort_by_key(|&(d, si)| (d, si));
        for (_, br_span_idx) in nested_brs {
            self.render_nested_backdrop_root_to_slot(br_span_idx, depth + 1)?;
        }

        // 2. 再解析本区间内其余常规 `filter` / `mask` 离屏槽位（含同时带 `backdrop-filter` 的渐进模糊元素）。
        if !regular_offscreen.is_empty() {
            execute_filter_graph_into(
                self.device,
                self.queue,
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

        let (_, surf_idx) = self.render_backdrop_root(
            span_idx,
            depth,
            task.slot_w,
            task.slot_h,
            task.slot_base_transform,
            AlphaColor::TRANSPARENT,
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
        let min_align = self.device.limits().min_uniform_buffer_offset_alignment;
        let mut staging = UniformStaging::new(min_align);

        if task.ops.is_empty() && !task.has_mask {
            // 纯隔离 Backdrop Root（如 `opacity < 1` / `clip-path` / `mix-blend-mode` / 外层 `backdrop-filter`）：
            // 直接 1:1 拷入 `level_outputs[page_idx]`。
            let pipes = self.pipelines.as_mut().expect("pipelines");
            pipes.ensure_level_output(self.device, page_idx, task.slot_w, task.slot_h);
            let out_size = {
                let t = &pipes.level_outputs[page_idx];
                (t.width, t.height)
            };
            let u_off = staging.push_affine_sample(
                slot,
                out_size,
                slot,
                Affine::IDENTITY,
                EdgeMode::Transparent,
            );
            pipes.upload_uniforms(self.device, self.queue, staging.as_bytes());
            let mut sub_encoder = self
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("zenui nested backdrop copy encoder"),
                });
            let tex_bg =
                pipes.make_tex1_bg(self.device, &pipes.s09.backdrop_surfaces[surf_idx].view);
            pipes.s09.encode_pass(
                &mut sub_encoder,
                S09PassKind::AffineSample,
                &pipes.level_outputs[page_idx].view,
                true,
                &tex_bg,
                u_off,
            );
            self.queue.submit(Some(sub_encoder.finish()));
            self.bindings
                .insert(tex_id, pipes.level_outputs[page_idx].view.clone());
        } else {
            // 嵌套 Backdrop Root 自身还带有 `filter` 和/或 `mask`：先拷入 `ScratchA`，再按 W3C 顺序执行 `filter -> mask`。
            let mut cleared_output = false;
            let content_role = {
                let pipes = self.pipelines.as_mut().expect("pipelines");
                pipes.ensure_scratch_a(self.device, task.slot_w, task.slot_h);
                pipes.ensure_scratch_b(self.device, task.slot_w, task.slot_h);
                if needs_c {
                    pipes.ensure_scratch_c(self.device, task.slot_w, task.slot_h);
                }
                pipes.ensure_level_output(self.device, page_idx, task.slot_w, task.slot_h);

                let tex_sizes = pool_sizes_for(pipes, page_idx, needs_c);
                let copy_off = staging.push_affine_sample(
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
                            &mut staging,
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
                        &mut staging,
                        &mut scheduled,
                    )
                };
                pipes.upload_uniforms(self.device, self.queue, staging.as_bytes());
                let mut sub_encoder =
                    self.device
                        .create_command_encoder(&CommandEncoderDescriptor {
                            label: Some("zenui nested backdrop filter encoder"),
                        });
                let copy_bg =
                    pipes.make_tex1_bg(self.device, &pipes.s09.backdrop_surfaces[surf_idx].view);
                pipes.s09.encode_pass(
                    &mut sub_encoder,
                    S09PassKind::AffineSample,
                    &pipes.scratch_a.as_ref().expect("scratch A").view,
                    true,
                    &copy_bg,
                    copy_off,
                );
                for pass in &scheduled {
                    let dst_view = view_of_role(pipes, page_idx, pass.dst);
                    let clear_dst = pass.dst == TexRole::LevelOutput && !cleared_output;
                    if clear_dst {
                        cleared_output = true;
                    }
                    let tex_bg = match pass.src1 {
                        Some(src1) => pipes.make_tex2_bg(
                            self.device,
                            view_of_role(pipes, page_idx, pass.src0),
                            view_of_role(pipes, page_idx, src1),
                        ),
                        None => pipes
                            .make_tex1_bg(self.device, view_of_role(pipes, page_idx, pass.src0)),
                    };
                    pipes.encode_pass(
                        &mut sub_encoder,
                        pass.kind,
                        dst_view,
                        clear_dst,
                        &tex_bg,
                        pass.uniform_offset,
                    );
                }
                self.queue.submit(Some(sub_encoder.finish()));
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
                    self.queue,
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
                    &mut staging,
                    self.tile_budget,
                )?;
            }
            let pipes = self.pipelines.as_ref().expect("pipelines");
            self.bindings
                .insert(tex_id, pipes.level_outputs[page_idx].view.clone());
            self.resolved_filters.insert(
                span_idx,
                ResolvedFilterSlot {
                    texture_id: tex_id,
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

        self.resolved_filters.insert(
            span_idx,
            ResolvedFilterSlot {
                texture_id: tex_id,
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
        let min_align = self.device.limits().min_uniform_buffer_offset_alignment;
        let mut staging = UniformStaging::new(min_align);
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
            pipes.ensure_scratch_a(self.device, atlas_w, atlas_h);
            pipes.ensure_scratch_b(self.device, atlas_w, atlas_h);
            if needs_c {
                pipes.ensure_scratch_c(self.device, atlas_w, atlas_h);
            }
            pipes
                .s09
                .ensure_backdrop_output(self.device, bd_page, atlas_w, atlas_h);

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

            staging.clear();
            let mut extract_offsets: Vec<u32> = Vec::with_capacity(packed_tasks.len());
            let mut scheduled: Vec<ScheduledPass> = Vec::new();
            for pt in &packed_tasks {
                let local_to_src = root_base_transform * pt.task.composite_transform;
                let u_off = staging.push_affine_sample(
                    pt.slot,
                    tex_sizes.a,
                    src_rect,
                    local_to_src,
                    EdgeMode::Clamp,
                );
                extract_offsets.push(u_off);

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
                    &mut staging,
                    &mut scheduled,
                );
            }

            pipes.upload_uniforms(self.device, self.queue, staging.as_bytes());
            let mut sub_encoder = self
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("zenui backdrop wave encoder"),
                });

            // 1. 从当前 Backdrop 表面按 `EdgeMode::Clamp` 抽取各槽位至 `ScratchA`。
            {
                let src_view = &pipes.s09.backdrop_surfaces[src_surf_idx].view;
                let scratch_a_view = &pipes.scratch_a.as_ref().expect("scratch A").view;
                let extract_bg = pipes.make_tex1_bg(self.device, src_view);
                for (idx, &u_off) in extract_offsets.iter().enumerate() {
                    pipes.s09.encode_pass(
                        &mut sub_encoder,
                        S09PassKind::AffineSample,
                        scratch_a_view,
                        idx == 0,
                        &extract_bg,
                        u_off,
                    );
                }
            }

            // 2. 执行全部 `EdgeMode::Clamp` WGSL 滤波链并写入 `backdrop_outputs[bd_page]`。
            let view_of = |role: TexRole| -> &TextureView {
                match role {
                    TexRole::ScratchA => &pipes.scratch_a.as_ref().expect("scratch A").view,
                    TexRole::ScratchB => &pipes.scratch_b.as_ref().expect("scratch B").view,
                    TexRole::ScratchC => &pipes.scratch_c.as_ref().expect("scratch C").view,
                    TexRole::LevelOutput => &pipes.s09.backdrop_outputs[bd_page].view,
                }
            };
            let mut cleared_output = false;
            for pass in &scheduled {
                let dst_view = view_of(pass.dst);
                let clear_dst = pass.dst == TexRole::LevelOutput && !cleared_output;
                if clear_dst {
                    cleared_output = true;
                }
                let tex_bg = match pass.src1 {
                    Some(src1) => {
                        pipes.make_tex2_bg(self.device, view_of(pass.src0), view_of(src1))
                    }
                    None => pipes.make_tex1_bg(self.device, view_of(pass.src0)),
                };
                pipes.encode_pass(
                    &mut sub_encoder,
                    pass.kind,
                    dst_view,
                    clear_dst,
                    &tex_bg,
                    pass.uniform_offset,
                );
            }

            self.queue.submit(Some(sub_encoder.finish()));
            self.bindings
                .insert(tex_id, pipes.s09.backdrop_outputs[bd_page].view.clone());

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
                        texture_id: tex_id,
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

struct BackdropWave {
    start_item: u32,
    span_indices: Vec<u32>,
}

/// 收集直属 `root_span_idx`（未被中间 `is_backdrop_root` 隔断）的全部活跃 `backdrop-filter` 后代 span（按绘制顺序）。
fn collect_direct_backdrop_consumers(
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    root_span_idx: u32,
) -> Vec<u32> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let mut out = Vec::new();
    fn visit(
        span_idx: u32,
        dl: &crate::scene::DisplayList,
        pt: &crate::scene::PropertyTrees,
        child_spans: &[Vec<u32>],
        out: &mut Vec<u32>,
    ) {
        for &c in &child_spans[span_idx as usize] {
            let span = dl.effect_spans[c as usize];
            let eff = pt.effects.get(span.effect_id);
            if eff.is_invisible() || span.item_start >= span.item_end {
                continue;
            }
            if eff.has_active_backdrop_filter() {
                out.push(c);
            }
            if !eff.is_backdrop_root {
                visit(c, dl, pt, child_spans, out);
            }
        }
    }
    visit(root_span_idx, dl, pt, child_spans, &mut out);
    out.sort_by_key(|&si| dl.effect_spans[si as usize].item_start);
    out
}

/// 将有序 `backdrop-filter` 消费者按严格空间依赖划分为最少波次：
/// 仅当 `B_j` 的反向输入采样域与 `[wave.start_item .. B_j.item_start)` 内全部已绘几何严格不相交时合批。
fn partition_backdrop_waves(frame: &PaintFrame, consumers: &[u32]) -> Vec<BackdropWave> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let mut waves: Vec<BackdropWave> = Vec::new();
    let mut dirty_rects: Vec<Rect> = Vec::new();
    let mut dirty_cursor: u32 = 0;

    let backdrop_input_world = |span_idx: u32| -> Rect {
        let span = dl.effect_spans[span_idx as usize];
        let eff = pt.effects.get(span.effect_id);
        let Some(bf) = eff.backdrop_filter.as_deref() else {
            return span.world_bounds;
        };
        let w = pt
            .transforms
            .world_with_offset(eff.transform_id, eff.local_offset);
        let br = w.map_rect(bf.border_rect);
        let [wl, wt, wr, wb] = bf.world_input_outset;
        let pad = w.world_aa_margin() + 2.0;
        Rect::new(
            br.x - wl - pad,
            br.y - wt - pad,
            br.width + wl + wr + 2.0 * pad,
            br.height + wt + wb + 2.0 * pad,
        )
    };

    for &si in consumers {
        let span = dl.effect_spans[si as usize];
        let in_rect = backdrop_input_world(si);
        let can_merge = if let Some(last_wave) = waves.last() {
            // 将自上一波次快照点以来、位于 `span.item_start` 之前的全部已绘几何并入 `dirty_rects`。
            while dirty_cursor < span.item_start {
                let item = &dl.items[dirty_cursor as usize];
                if !pt.effects.is_effectively_invisible(item.effect_id) {
                    let mut b = item_unclipped_world_bounds(pt, item);
                    if let Some(item_si) = dl.span_of_effect(item.effect_id) {
                        let sb = dl.effect_spans[item_si as usize].world_bounds;
                        if sb.width > 0.0 && sb.height > 0.0 {
                            b = super::filter_graph::union_rect_pub(b, sb);
                        }
                    }
                    if b.width > 0.0 && b.height > 0.0 {
                        if dirty_rects.len() >= 64 {
                            let merged = dirty_rects
                                .drain(..)
                                .fold(b, super::filter_graph::union_rect_pub);
                            dirty_rects.push(merged);
                        } else {
                            dirty_rects.push(b);
                        }
                    }
                }
                dirty_cursor += 1;
            }
            let _ = last_wave;
            dirty_rects.iter().all(|&dr| {
                intersect_rect(dr, in_rect).width <= 0.0
                    || intersect_rect(dr, in_rect).height <= 0.0
            })
        } else {
            false
        };

        if can_merge {
            waves.last_mut().expect("non-empty").span_indices.push(si);
        } else {
            dirty_rects.clear();
            dirty_cursor = span.item_start;
            waves.push(BackdropWave {
                start_item: span.item_start,
                span_indices: vec![si],
            });
        }
    }
    waves
}

/// 检查 `[range_start, range_end)` 内是否存在直接对 `root_span_idx` 表面生效的未隔离 `mix-blend-mode`。
fn chunk_has_unisolated_root_blend(
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    root_span_idx: u32,
    range_start: u32,
    range_end: u32,
) -> bool {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    if !pt
        .effects
        .get(dl.effect_spans[root_span_idx as usize].effect_id)
        .subtree_has_blend
    {
        return false;
    }
    fn scan(
        span_idx: u32,
        range_start: u32,
        range_end: u32,
        dl: &crate::scene::DisplayList,
        pt: &crate::scene::PropertyTrees,
        child_spans: &[Vec<u32>],
    ) -> bool {
        for &c in &child_spans[span_idx as usize] {
            let child = dl.effect_spans[c as usize];
            if child.item_end <= range_start || child.item_start >= range_end {
                continue;
            }
            let eff = pt.effects.get(child.effect_id);
            if eff.is_invisible() {
                continue;
            }
            if eff.mix_blend_mode != BlendModeVal::Normal {
                return true;
            }
            if !eff.isolation && scan(c, range_start, range_end, dl, pt, child_spans) {
                return true;
            }
        }
        false
    }
    scan(root_span_idx, range_start, range_end, dl, pt, child_spans)
}

/// 规划单个 `backdrop-filter` 消费者的滤波空间、反向输入域与图集 slot 尺寸。
#[allow(clippy::too_many_arguments)]
fn plan_backdrop_task(
    span_idx: u32,
    frame: &PaintFrame,
    scale: f32,
    viewport_phys: (u16, u16),
    surface_w: u32,
    surface_h: u32,
    root_base_transform: Affine,
    max_dim: u32,
) -> Option<FilterTask> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];
    let eff = pt.effects.get(span.effect_id);
    let bf = eff.backdrop_filter.as_deref()?;
    let ops: Vec<FilterOp> = bf
        .ops
        .iter()
        .copied()
        .filter(|op| !op.is_identity())
        .collect();
    if ops.is_empty() || bf.border_rect.width <= 0.0 || bf.border_rect.height <= 0.0 {
        return None;
    }

    let world = pt
        .transforms
        .world_with_offset(eff.transform_id, eff.local_offset);
    let [a, b, c, d, _, _] = world.components();
    let axis_aligned = b.abs() < 1e-5 && c.abs() < 1e-5 && a.abs() > 1e-5 && d.abs() > 1e-5;

    let vp_logical = Rect::new(
        0.0,
        0.0,
        f32::from(viewport_phys.0) / scale.max(1e-6),
        f32::from(viewport_phys.1) / scale.max(1e-6),
    );
    let mut visible_world = pt.clips.intersect_range(
        &pt.transforms,
        vp_logical,
        eff.clip_id,
        ClipId::ROOT,
        None,
        false,
    );
    if let Some(cp) = &eff.clip_path {
        if cp.is_empty {
            return None;
        }
        visible_world = intersect_rect(visible_world, world.map_rect(cp.bounds));
    }
    if visible_world.width <= 0.0 || visible_world.height <= 0.0 {
        return None;
    }

    let (phys_to_filter, filter_to_phys, base_sx, base_sy, off_sign_x, off_sign_y, is_1to1) =
        if axis_aligned {
            (
                Affine::IDENTITY,
                Affine::IDENTITY,
                a.abs() * scale,
                d.abs() * scale,
                a.signum(),
                d.signum(),
                true,
            )
        } else {
            let sx = a.hypot(b) * scale;
            let sy = c.hypot(d) * scale;
            if !sx.is_finite() || !sy.is_finite() || sx <= 1e-4 || sy <= 1e-4 {
                return None;
            }
            let world_phys = Affine::scale(f64::from(scale)) * world.to_kurbo();
            let inv_world_phys = world_phys.inverse();
            if !inv_world_phys.is_finite() {
                return None;
            }
            let s_mat = Affine::scale_non_uniform(f64::from(sx), f64::from(sy));
            let inv_s = Affine::scale_non_uniform(1.0 / f64::from(sx), 1.0 / f64::from(sy));
            (
                s_mat * inv_world_phys,
                world_phys * inv_s,
                sx,
                sy,
                1.0,
                1.0,
                false,
            )
        };

    // 将元素自身边框盒精确映射到滤波空间（旋转元素保持紧凑局部矩形而非世界 AABB）。
    let local_to_filter = phys_to_filter * Affine::scale(f64::from(scale)) * world.to_kurbo();
    let border_f = map_rect_affine(local_to_filter, bf.border_rect);
    let vis_f = map_rect_affine(
        phys_to_filter * Affine::scale(f64::from(scale)),
        visible_world,
    );
    let needed_out = border_f.intersect(vis_f);
    if needed_out.width() <= 0.0 || needed_out.height() <= 0.0 {
        return None;
    }

    // 反向展开全部滤镜算子以覆盖所需周边采样源，并夹紧到当前 Backdrop 表面边界（防止超大 blur 分配爆炸）。
    let mut need = needed_out;
    for &op in ops.iter().rev() {
        need = expand_single_op(need, op, base_sx, base_sy, off_sign_x, off_sign_y, -1.0);
    }
    let root_bounds_f = {
        let inv_root = root_base_transform.inverse();
        if inv_root.is_finite() {
            map_rect_affine(
                phys_to_filter * inv_root,
                Rect::new(0.0, 0.0, surface_w as f32, surface_h as f32),
            )
        } else {
            vis_f
        }
    };
    let clamped_need = need.intersect(root_bounds_f.inflate(2.0, 2.0));
    let combined = if clamped_need.width() > 0.0 && clamped_need.height() > 0.0 {
        needed_out.union(clamped_need)
    } else {
        needed_out
    };

    let x0 = (combined.x0.floor() - 1.0).max(-1e6);
    let y0 = (combined.y0.floor() - 1.0).max(-1e6);
    let x1 = (combined.x1.ceil() + 1.0).min(1e6);
    let y1 = (combined.y1.ceil() + 1.0).min(1e6);
    let raw_w = (x1 - x0).max(1.0);
    let raw_h = (y1 - y0).max(1.0);
    if !raw_w.is_finite() || !raw_h.is_finite() {
        return None;
    }

    let max_slot_dim = max_dim.saturating_sub(ATLAS_SLOT_GUTTER).max(1);
    let limit_f = f64::from(max_slot_dim);
    let fit_scale = if raw_w > limit_f || raw_h > limit_f {
        (limit_f / raw_w).min(limit_f / raw_h).clamp(1e-4, 1.0)
    } else {
        1.0
    };
    let slot_w = ((raw_w * fit_scale).ceil() as u32).clamp(1, max_slot_dim);
    let slot_h = ((raw_h * fit_scale).ceil() as u32).clamp(1, max_slot_dim);

    let fit_mat = if fit_scale < 1.0 {
        Affine::scale(fit_scale)
    } else {
        Affine::IDENTITY
    };
    let inv_fit_mat = if fit_scale < 1.0 {
        Affine::scale(1.0 / fit_scale)
    } else {
        Affine::IDENTITY
    };
    let slot_base_transform = fit_mat * Affine::translate((-x0, -y0)) * phys_to_filter;
    let composite_transform = filter_to_phys * Affine::translate((x0, y0)) * inv_fit_mat;
    let quality = if is_1to1 && fit_scale == 1.0 {
        ImageQuality::Low
    } else {
        ImageQuality::Medium
    };

    Some(FilterTask {
        span_idx,
        depth: 0,
        slot_base_transform,
        composite_transform,
        slot_w,
        slot_h,
        scale_x: base_sx * (fit_scale as f32),
        scale_y: base_sy * (fit_scale as f32),
        offset_sign_x: off_sign_x,
        offset_sign_y: off_sign_y,
        quality,
        ops,
        has_mask: false,
        is_nested_backdrop_root: false,
    })
}
