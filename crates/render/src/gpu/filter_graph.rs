//! 统一 WGSL 效果 Render-Graph v3 规划与单提交按深度合批执行器（CSS `filter` / `mask`）。
//!
//! 职责：
//! 1. 扫描展示列表中的 `EffectSpan`，若整帧无非恒等 CSS `filter` 则走零开销快路径；
//! 2. 对存在活跃滤镜的 `EffectSpan` 计算滤镜嵌套深度 `d = 0..=max_depth`，自底向上逐层执行；
//! 3. 轴对齐元素直接在物理像素网格 1:1 光栅化与滤波（文字零糊边）；旋转/斜切元素分解为
//!    预旋转局部缩放空间滤波后再以残余仿射矩阵合成回父场景，保证各向异性模糊与斜向阴影方向精确；
//! 4. 对超大或部分离屏元素执行“可见输出裁剪 + 滤镜链反向输入依赖传播”，避免 5000px 长页分配超大纹理
//!    同时确保屏幕外投射进视口的 `drop-shadow` / `blur` 源内容零截断；
//! 5. 同深度滤镜子树按货架打包（shelf-pack）合批进离屏图集，所有离屏原生矢量分派、WGSL 滤波与
//!    蒙版合成全部录制进调用方同一条 [`CommandRecorder`]，整帧严格单次 `queue.submit()`。

use std::collections::{HashMap, HashSet};

use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, Rect as KurboRect};
#[cfg(test)]
use vello_common::peniko::ImageQuality;
use zenui_gpu::{
    BindSlotLayoutId, ClearColor, CommandRecorder, RenderDevice, RenderPipelineId,
    TargetOpacityClass, TextureFormat,
};
use zenui_style::cascade::FilterOp;

use crate::gpu::RenderError;
use crate::paint::filter_plan::collect_filter_tasks;
#[cfg(test)]
use crate::paint::filter_plan::compute_chain_slot_bounds;
pub(super) use crate::paint::filter_plan::{
    ATLAS_SLOT_GUTTER, FilterTask, SpanTreeBounds, build_span_tree_and_bounds,
    compute_filter_chain_visible_world, expand_single_op, frame_has_active_backdrops,
    frame_has_active_filters, intersect_rect, item_unclipped_world_bounds, map_rect_affine,
    plan_filter_task, union_rect_pub,
};
use crate::paint::{PaintFrame, ResolvedFilterSlot};
use crate::scene::EffectId;

use super::PlatformDevice;
use super::filter_pipeline::{AtlasSlot, DIRECT_BLUR_MAX_SIGMA, EdgeMode, FilterPipelines};
#[cfg(test)]
use super::filter_pipeline::{FilterPassKind, UniformStaging, compute_gaussian_weights};
#[cfg(test)]
use super::filter_schedule::schedule_gaussian_blur;
pub(super) use super::filter_schedule::{
    PoolSizes, coalesce_independent_slot_passes, schedule_slot_passes_with_edge,
};
use super::native_paint_sink::NativeGpuPaintSink;
use super::native_vector_engine::{NativeVectorEngine, collect_external_textures};
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_image::ImageTextureCache;

/// 滤镜离屏图集专用 `TextureId` 高位保留段，与用户图像 `ImageHandle` 单调递增编号永久隔离。
pub(super) const FILTER_ATLAS_TEXTURE_ID_BASE: u64 = 1_u64 << 63;

/// 打包进某张离屏图集页的单个任务。
pub(super) struct PackedTask {
    pub(super) task: FilterTask,
    pub(super) slot: AtlasSlot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TexRole {
    ScratchA,
    ScratchB,
    ScratchC,
    LevelOutput,
}

impl TexRole {
    pub(super) const fn other_scratch(self) -> Self {
        match self {
            Self::ScratchA => Self::ScratchB,
            Self::ScratchB | Self::ScratchC | Self::LevelOutput => Self::ScratchA,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ScheduledPass {
    pub(super) kind: super::filter_pipeline::FilterPassKind,
    pub(super) src0: TexRole,
    pub(super) src1: Option<TexRole>,
    pub(super) dst: TexRole,
    pub(super) uniform_offset: u32,
}

/// 为当前帧中全部（或 `allowed_spans` 指定的）活跃 CSS `filter` / `mask` 效果组在单条 `recorder` 内执行自底向上 WGSL Render-Graph v3 合成。
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_filter_graph<R: CommandRecorder>(
    device: &PlatformDevice,
    format: TextureFormat,
    viewport_phys: (u16, u16),
    max_filter_dims: (u32, u32),
    scale: f32,
    frame: &PaintFrame,
    allowed_spans: Option<&HashSet<u32>>,
    recorder: &mut R,
    native: &mut NativeVectorEngine,
    atlas: &mut SdfMaskAtlas,
    images: &mut ImageTextureCache,
    sprite_pipe: RenderPipelineId,
    atlas_bgl: BindSlotLayoutId,
    pipelines: &mut Option<FilterPipelines>,
    glyph_fallbacks: &mut u64,
    tile_budget: &mut usize,
) -> Result<HashMap<u32, ResolvedFilterSlot>, RenderError> {
    let mut resolved = HashMap::new();
    let empty_backdrops = HashMap::new();
    let mut output_page_idx = 0usize;
    if let Some(pipes) = pipelines.as_mut() {
        pipes.begin_frame();
    }
    let ran = execute_filter_graph_into(
        device,
        format,
        viewport_phys,
        max_filter_dims,
        scale,
        frame,
        allowed_spans,
        false,
        recorder,
        native,
        atlas,
        images,
        sprite_pipe,
        atlas_bgl,
        pipelines,
        &mut resolved,
        &empty_backdrops,
        &mut output_page_idx,
        glyph_fallbacks,
        tile_budget,
    )?;
    if ran {
        if let Some(pipes) = pipelines.as_mut() {
            pipes.flush_frame_uniforms();
            pipes.note_used_level_outputs(output_page_idx);
            // 非 backdrop 帧上主动归零背景池峰值计数，使关闭玻璃浮层后即使仍有 filter/mask 动画也能在 60 帧后回收背景表面。
            pipes
                .s09
                .note_used_backdrop_resources(&mut pipes.bg_cache, 0, 0);
        }
    } else if let Some(pipes) = pipelines.as_mut() {
        pipes.note_idle_frame();
    }
    Ok(resolved)
}

/// 供 `execute_filter_graph` 与 `backdrop_graph` 共用的单提交作用域离屏滤波/蒙版执行器。
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_filter_graph_into<R: CommandRecorder>(
    device: &PlatformDevice,
    format: TextureFormat,
    viewport_phys: (u16, u16),
    max_filter_dims: (u32, u32),
    scale: f32,
    frame: &PaintFrame,
    allowed_spans: Option<&HashSet<u32>>,
    skip_nested_backdrop_roots: bool,
    recorder: &mut R,
    native: &mut NativeVectorEngine,
    atlas: &mut SdfMaskAtlas,
    images: &mut ImageTextureCache,
    sprite_pipe: RenderPipelineId,
    atlas_bgl: BindSlotLayoutId,
    pipelines: &mut Option<FilterPipelines>,
    resolved: &mut HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    output_page_idx: &mut usize,
    glyph_fallbacks: &mut u64,
    tile_budget: &mut usize,
) -> Result<bool, RenderError> {
    let device_max = device
        .capabilities()
        .max_texture_dimension_2d
        .min(u32::from(u16::MAX));
    let max_dim = device_max
        .min(max_filter_dims.0.max(max_filter_dims.1))
        .max(64);
    let (by_depth, child_spans) = collect_filter_tasks(
        frame,
        allowed_spans,
        skip_nested_backdrop_roots,
        scale,
        viewport_phys,
        max_dim,
    );

    if by_depth.iter().all(Vec::is_empty) {
        return Ok(false);
    }

    let pipes = pipelines.get_or_insert_with(|| FilterPipelines::new(device, format));
    pipes.note_active_frame();

    // 3. 按深度从叶到根执行；所有页全部编码进调用方同一条 `recorder`，严禁中帧提交。
    for tasks in by_depth {
        if tasks.is_empty() {
            continue;
        }
        let pages = shelf_pack_pages(tasks, max_dim);
        for (atlas_w, atlas_h, packed_tasks) in pages {
            let page_idx = *output_page_idx;
            let tex_id = FILTER_ATLAS_TEXTURE_ID_BASE | (page_idx as u64);
            let needs_c = packed_tasks.iter().any(|p| task_needs_scratch_c(&p.task));
            let any_mask = packed_tasks.iter().any(|p| p.task.has_mask);

            pipes.ensure_scratch_a(atlas_w, atlas_h);
            pipes.ensure_scratch_b(atlas_w, atlas_h);
            if needs_c {
                pipes.ensure_scratch_c(atlas_w, atlas_h);
            }
            pipes.ensure_level_output(page_idx, atlas_w, atlas_h);

            let (tex_a_w, tex_a_h, scratch_a_tex_id, scratch_a_view_id) = {
                let a = pipes.scratch_a.as_ref().expect("scratch A allocated");
                (a.width, a.height, a.texture, a.view)
            };

            // 3a. 将本页全部 slot 编码进原生 `NativePaintPlan` 并单提交光栅化至 `scratch_a`。
            let external_textures = collect_external_textures(resolved, resolved_backdrops);
            {
                let mut sink = NativeGpuPaintSink::new(
                    &mut native.plan,
                    atlas,
                    images,
                    &external_textures,
                    tex_a_w as u16,
                    tex_a_h as u16,
                    device_max,
                );
                for pt in &packed_tasks {
                    sink.set_dither_origin([
                        pt.task.dither_origin[0] - (pt.slot.x0 as f32),
                        pt.task.dither_origin[1] - (pt.slot.y0 as f32),
                    ]);
                    let slot_base =
                        Affine::translate((f64::from(pt.slot.x0), f64::from(pt.slot.y0)))
                            * pt.task.slot_base_transform;
                    let slot_clip = KurboRect::new(
                        f64::from(pt.slot.x0),
                        f64::from(pt.slot.y0),
                        f64::from(pt.slot.x1()),
                        f64::from(pt.slot.y1()),
                    );
                    let fallbacks = crate::paint::encode_filtered_span_offscreen(
                        frame,
                        &child_spans,
                        pt.task.span_idx,
                        scale,
                        frame.palette,
                        (max_filter_dims.0, max_filter_dims.1),
                        slot_base,
                        slot_clip,
                        resolved,
                        resolved_backdrops,
                        tile_budget,
                        &mut sink,
                    )?;
                    *glyph_fallbacks += fallbacks;
                }
            }
            native.dispatch_plan_onto_target(
                recorder,
                Some(scratch_a_tex_id),
                scratch_a_view_id,
                (tex_a_w, tex_a_h),
                TargetOpacityClass::AlphaBearing,
                Some(ClearColor::TRANSPARENT),
                [0, 0, 0, 0],
                device_max,
                sprite_pipe,
                atlas,
                images,
                &external_textures,
                atlas_bgl,
            );

            // 3b. Phase A：预留本页单调 Uniform 余量并按互不重叠 slot 规划同目标合批 WGSL 滤镜 pass。
            let tex_sizes = pool_sizes_for(pipes, page_idx, needs_c);
            let need_uniform_bytes: u64 = packed_tasks
                .iter()
                .map(|pt| pipes.estimate_ops_uniform_bytes(&pt.task.ops))
                .sum();
            pipes.ensure_uniform_headroom(need_uniform_bytes);
            let mut slot_queues: Vec<Vec<ScheduledPass>> = Vec::with_capacity(packed_tasks.len());
            let mut mask_content_roles: Vec<Option<TexRole>> =
                Vec::with_capacity(packed_tasks.len());

            let is_linear_fp16 = format == TextureFormat::Rgba16Float;
            for pt in &packed_tasks {
                let mut q = Vec::new();
                if pt.task.has_mask {
                    let role = if pt.task.ops.is_empty() {
                        TexRole::ScratchA
                    } else {
                        schedule_slot_passes_with_edge(
                            &pt.task.ops,
                            pt.task.scale_x,
                            pt.task.scale_y,
                            pt.task.offset_sign_x,
                            pt.task.offset_sign_y,
                            is_linear_fp16,
                            pt.slot,
                            None,
                            EdgeMode::Transparent,
                            tex_sizes,
                            &mut pipes.staging,
                            &mut q,
                        )
                    };
                    mask_content_roles.push(Some(role));
                } else {
                    schedule_slot_passes_with_edge(
                        &pt.task.ops,
                        pt.task.scale_x,
                        pt.task.scale_y,
                        pt.task.offset_sign_x,
                        pt.task.offset_sign_y,
                        is_linear_fp16,
                        pt.slot,
                        Some(TexRole::LevelOutput),
                        EdgeMode::Transparent,
                        tex_sizes,
                        &mut pipes.staging,
                        &mut q,
                    );
                    mask_content_roles.push(None);
                }
                if !q.is_empty() {
                    slot_queues.push(q);
                }
            }
            let scheduled = coalesce_independent_slot_passes(&slot_queues);

            // 3c. Phase B：按同目标合并 `RenderPass` 并复用持久化 `BindGroup` 录制全部 WGSL 滤镜 pass。
            let mut cleared_output = false;
            pipes.encode_scheduled_passes(
                recorder,
                &scheduled,
                false,
                page_idx,
                &mut cleared_output,
            );

            // 3d. 若本页存在 CSS `mask-*` 任务，按 W3C 顺序在滤镜之后于同一 `recorder` 内执行多层蒙版合成并写入 `LevelOutput`。
            if any_mask {
                super::backdrop_graph::execute_mask_page(
                    device,
                    scale,
                    frame,
                    &packed_tasks,
                    &mask_content_roles,
                    atlas_w,
                    atlas_h,
                    page_idx,
                    &mut cleared_output,
                    recorder,
                    native,
                    atlas,
                    images,
                    sprite_pipe,
                    atlas_bgl,
                    pipes,
                    tile_budget,
                )?;
            }

            let out_page = &pipes.level_outputs[page_idx];
            let out_view_id = out_page.view;
            let out_atlas_size = (out_page.width, out_page.height);

            for pt in packed_tasks {
                let region = RectU16::new(
                    pt.slot.x0 as u16,
                    pt.slot.y0 as u16,
                    pt.slot.x1() as u16,
                    pt.slot.y1() as u16,
                );
                resolved.insert(
                    pt.task.span_idx,
                    ResolvedFilterSlot {
                        texture_id: tex_id,
                        view_id: out_view_id,
                        atlas_size: out_atlas_size,
                        region,
                        composite_transform: pt.task.composite_transform,
                        width: pt.task.slot_w,
                        height: pt.task.slot_h,
                        quality: pt.task.quality,
                    },
                );
            }
            *output_page_idx += 1;
        }
    }

    Ok(true)
}

pub(super) fn pool_sizes_for(
    pipes: &FilterPipelines,
    output_page_idx: usize,
    needs_c: bool,
) -> PoolSizes {
    let a = pipes.scratch_a.as_ref().expect("scratch A");
    let b = pipes.scratch_b.as_ref().expect("scratch B");
    let c = if needs_c {
        let t = pipes.scratch_c.as_ref().expect("scratch C");
        (t.width, t.height)
    } else {
        (1, 1)
    };
    let out = &pipes.level_outputs[output_page_idx];
    PoolSizes {
        a: (a.width, a.height),
        b: (b.width, b.height),
        c,
        out: (out.width, out.height),
    }
}

/// 货架打包（shelf-pack）：将同深度所有滤镜 slot 紧凑排入一张或多张不超过 `max_dim × max_dim` 的离屏图集。
pub(super) fn shelf_pack_pages(
    mut tasks: Vec<FilterTask>,
    max_dim: u32,
) -> Vec<(u32, u32, Vec<PackedTask>)> {
    // 按高度降序排序提高货架空间利用率。
    tasks.sort_by(|a, b| {
        b.slot_h
            .cmp(&a.slot_h)
            .then_with(|| b.slot_w.cmp(&a.slot_w))
    });

    let mut pages: Vec<(u32, u32, Vec<PackedTask>)> = Vec::new();
    let mut cur_packed: Vec<PackedTask> = Vec::new();
    let mut cur_x = 0_u32;
    let mut cur_y = 0_u32;
    let mut row_h = 0_u32;
    let mut max_w = 0_u32;

    for task in tasks {
        let w = task.slot_w.min(max_dim);
        let h = task.slot_h.min(max_dim);
        let step_x = if cur_x == 0 { 0 } else { ATLAS_SLOT_GUTTER };
        let wraps_row = cur_x > 0 && cur_x.saturating_add(step_x).saturating_add(w) > max_dim;
        let cand_y = if wraps_row {
            cur_y
                .saturating_add(row_h)
                .saturating_add(ATLAS_SLOT_GUTTER)
        } else {
            cur_y
        };
        if cand_y.saturating_add(h) > max_dim && !cur_packed.is_empty() {
            let page_h = cur_y.saturating_add(row_h).clamp(1, max_dim);
            let page_w = max_w.clamp(1, max_dim);
            pages.push((page_w, page_h, std::mem::take(&mut cur_packed)));
            cur_x = 0;
            cur_y = 0;
            row_h = 0;
            max_w = 0;
        } else if wraps_row {
            cur_y = cand_y;
            cur_x = 0;
            row_h = 0;
        }
        let place_x = if cur_x == 0 {
            0
        } else {
            cur_x + ATLAS_SLOT_GUTTER
        };
        let slot = AtlasSlot {
            x0: place_x,
            y0: cur_y,
            width: w,
            height: h,
        };
        cur_x = slot.x1();
        row_h = row_h.max(h);
        max_w = max_w.max(cur_x);
        cur_packed.push(PackedTask { task, slot });
    }
    if !cur_packed.is_empty() {
        let page_h = cur_y.saturating_add(row_h).clamp(1, max_dim);
        let page_w = max_w.clamp(1, max_dim);
        pages.push((page_w, page_h, cur_packed));
    }
    pages
}

pub(super) fn task_needs_scratch_c(task: &FilterTask) -> bool {
    task.ops.iter().any(|op| match *op {
        FilterOp::DropShadow { blur_radius, .. } => {
            blur_radius.to_f32_px() * task.scale_x.max(task.scale_y) > 0.0
        }
        FilterOp::Blur(px) => {
            let r = px.to_f32_px();
            r * task.scale_x > DIRECT_BLUR_MAX_SIGMA || r * task.scale_y > DIRECT_BLUR_MAX_SIGMA
        }
        _ => false,
    })
}

#[cfg(test)]
#[path = "filter_graph_tests.rs"]
mod tests;
