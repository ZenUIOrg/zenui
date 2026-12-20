//! 统一 WGSL 效果 Render-Graph 规划与按深度合批执行器（S05 CSS `filter`）。
//!
//! 职责：
//! 1. 扫描展示列表中的 `EffectSpan`，若整帧无非恒等 CSS `filter` 则走零开销快路径；
//! 2. 对存在活跃滤镜的 `EffectSpan` 计算滤镜嵌套深度 `d = 0..=max_depth`，自底向上逐层执行；
//! 3. 轴对齐元素直接在物理像素网格 1:1 光栅化与滤波（文字零糊边）；旋转/斜切元素分解为
//!    预旋转局部缩放空间滤波后再以残余仿射矩阵合成回父场景，保证各向异性模糊与斜向阴影方向精确；
//! 4. 对超大或部分离屏元素执行“可见输出裁剪 + 滤镜链反向输入依赖传播”，避免 5000px 长页分配超大纹理
//!    同时确保屏幕外投射进视口的 `drop-shadow` / `blur` 源内容零截断；
//! 5. 同深度滤镜子树按货架打包（shelf-pack）合批进单张离屏图集，每深度仅一次 `queue.submit()`，
//!    彻底规避 `vello_gpu` 字形图集的跨编码器竞态。

use std::collections::HashMap;

use vello_gpu::color::AlphaColor;
use vello_gpu::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_gpu::peniko::ImageQuality;
use vello_gpu::{
    ClearSettings, RenderOptions, RenderTarget, TargetInit, TextureBindings, TextureId,
};
use wgpu::{CommandEncoderDescriptor, Device, Queue, TextureFormat};
use zenui_style::cascade::FilterOp;

use crate::gpu::RenderError;
use crate::layout::geometry::Rect;
use crate::paint::{PaintFrame, ResolvedFilterSlot};
use crate::scene::{ClipId, DisplayItem, DisplayPayload, EffectId, PropertyTrees};

use super::filter_pipeline::{
    AtlasSlot, DIRECT_BLUR_MAX_SIGMA, EdgeMode, FilterPassKind, FilterPipelines,
    MAX_COLOR_OPS_PER_PASS, PackedColorOp, UniformStaging,
};

/// 滤镜离屏图集专用 `TextureId` 高位保留段，与用户图像 `ImageHandle` 单调递增编号永久隔离。
const FILTER_ATLAS_TEXTURE_ID_BASE: u64 = 1_u64 << 63;

/// 同图集相邻 slot 之间预留的透明隔离带（物理像素），杜绝边界渗色。
const ATLAS_SLOT_GUTTER: u32 = 2;

/// 大模糊降采样金字塔最大层数（5 层 = 1/32 边长）。
const MAX_PYRAMID_LEVELS: usize = 5;

/// 单个待执行的活跃滤镜效果组规划。
struct FilterTask {
    span_idx: u32,
    depth: u32,
    /// 将场景物理坐标映射进该 slot 局部像素 `[0..slot_w, 0..slot_h]` 的前置矩阵（尚未叠加图集偏移）。
    slot_base_transform: Affine,
    /// 将滤波后 slot `[0..slot_w, 0..slot_h]` 贴回父场景物理坐标的合成矩阵。
    composite_transform: Affine,
    /// slot 在滤波空间中的物理尺寸（整数像素，≥ 1）。
    slot_w: u32,
    slot_h: u32,
    /// 滤波空间每逻辑像素对应的物理缩放 `(sx, sy)`（含降尺 `fit_scale`）。
    scale_x: f32,
    scale_y: f32,
    /// `drop-shadow` 偏移符号（轴对齐镜像变换时保留负号）。
    offset_sign_x: f32,
    offset_sign_y: f32,
    /// 贴回父场景时的采样质量（轴对齐 1:1 用 `Low`，旋转/缩放回退用 `Medium`）。
    quality: ImageQuality,
    /// 过滤后的非恒等滤镜操作链。
    ops: Vec<FilterOp>,
}

/// 打包进某张离屏图集页的单个任务。
struct PackedTask {
    task: FilterTask,
    slot: AtlasSlot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TexRole {
    ScratchA,
    ScratchB,
    ScratchC,
    LevelOutput,
}

impl TexRole {
    const fn other_scratch(self) -> Self {
        match self {
            Self::ScratchA => Self::ScratchB,
            Self::ScratchB | Self::ScratchC | Self::LevelOutput => Self::ScratchA,
        }
    }
}

struct ScheduledPass {
    kind: FilterPassKind,
    src0: TexRole,
    src1: Option<TexRole>,
    dst: TexRole,
    uniform_offset: u32,
}

/// 扫描展示列表是否存在至少一个活跃 CSS `filter` 效果组（供快路径短路）。
pub(super) fn frame_has_active_filters(frame: &PaintFrame) -> bool {
    let dl = &frame.display_list;
    let effects = &frame.property_trees.effects;
    dl.effect_spans.iter().any(|span| {
        span.item_start < span.item_end
            && effects.get(span.effect_id).has_active_filter()
            && !effects.is_effectively_invisible(span.effect_id)
    })
}

/// 为当前帧中全部活跃 CSS `filter` 效果组执行自底向上 WGSL Render-Graph 合成。
///
/// 返回 `span_idx -> ResolvedFilterSlot` 映射表，并将对应离屏图集纹理写入 `bindings`
/// 供主场景编码直接采样。
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_filter_graph(
    device: &Device,
    queue: &Queue,
    format: TextureFormat,
    viewport_phys: (u16, u16),
    max_filter_dims: (u32, u32),
    scale: f32,
    frame: &PaintFrame,
    vello: &mut vello_gpu::Renderer,
    resources: &mut vello_gpu::Resources,
    pipelines: &mut Option<FilterPipelines>,
    bindings: &mut TextureBindings,
    glyph_fallbacks: &mut u64,
    tile_budget: &mut usize,
) -> Result<HashMap<u32, ResolvedFilterSlot>, RenderError> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let effects = &pt.effects;

    // 1. 构建 `EffectSpan` 子表，自底向上同时计算滤镜嵌套深度与未裁切世界包围盒
    //    （使离屏子滤镜的 `drop-shadow`/`blur` 外扩可准确汇入父滤镜的输入包围盒）。
    let span_count = dl.effect_spans.len();
    let mut child_spans: Vec<Vec<u32>> = vec![Vec::new(); span_count];
    for (idx, span) in dl.effect_spans.iter().enumerate() {
        if let Some(parent) = span.parent_span {
            child_spans[parent as usize].push(idx as u32);
        }
    }

    let mut active_flag = vec![false; span_count];
    let mut subtree_depth = vec![0_u32; span_count];
    let mut has_child_filter = vec![false; span_count];
    let mut span_input_bounds = vec![Rect::new(0.0, 0.0, 0.0, 0.0); span_count];
    let mut span_output_bounds = vec![Rect::new(0.0, 0.0, 0.0, 0.0); span_count];
    for idx in (0..span_count).rev() {
        let span = dl.effect_spans[idx];
        let eff = effects.get(span.effect_id);
        let invisible = eff.is_invisible();
        let is_active = span.item_start < span.item_end
            && eff.has_active_filter()
            && !effects.is_effectively_invisible(span.effect_id);
        active_flag[idx] = is_active;

        let mut max_child_d = 0_u32;
        let mut any_child = false;
        let mut input_bounds = Rect::new(0.0, 0.0, 0.0, 0.0);
        let mut cursor = span.item_start;
        for &c in &child_spans[idx] {
            let cspan = dl.effect_spans[c as usize];
            if !invisible {
                while cursor < cspan.item_start {
                    input_bounds = union_rect(
                        input_bounds,
                        item_unclipped_world_bounds(pt, &dl.items[cursor as usize]),
                    );
                    cursor += 1;
                }
                input_bounds = union_rect(input_bounds, span_output_bounds[c as usize]);
                cursor = cspan.item_end;
            }
            if active_flag[c as usize] || has_child_filter[c as usize] {
                any_child = true;
                let cd = if active_flag[c as usize] {
                    subtree_depth[c as usize] + 1
                } else {
                    subtree_depth[c as usize]
                };
                max_child_d = max_child_d.max(cd);
            }
        }
        if !invisible {
            while cursor < span.item_end {
                input_bounds = union_rect(
                    input_bounds,
                    item_unclipped_world_bounds(pt, &dl.items[cursor as usize]),
                );
                cursor += 1;
            }
            span_input_bounds[idx] = input_bounds;
            let mut out = input_bounds;
            if eff.has_active_filter() && out.width > 0.0 && out.height > 0.0 {
                let [wl, wt, wr, wb] = eff.world_filter_outset;
                out = Rect::new(
                    out.x - wl,
                    out.y - wt,
                    out.width + wl + wr,
                    out.height + wt + wb,
                );
            }
            if let Some(cp) = &eff.clip_path {
                if cp.is_empty {
                    out = Rect::new(0.0, 0.0, 0.0, 0.0);
                } else if out.width > 0.0 && out.height > 0.0 {
                    let nw = pt
                        .transforms
                        .world_with_offset(eff.transform_id, eff.local_offset);
                    out = intersect_rect(out, nw.map_rect(cp.bounds));
                }
            }
            span_output_bounds[idx] = out;
        }
        has_child_filter[idx] = any_child;
        subtree_depth[idx] = max_child_d;
    }

    let max_dim = device
        .limits()
        .max_texture_dimension_2d
        .min(u32::from(u16::MAX))
        .min(max_filter_dims.0.max(max_filter_dims.1))
        .max(64);

    // 2. 规划每个活跃滤镜任务的滤波空间与安全裁切框（分段 W3C 裁剪与逐级反向输入依赖传播）。
    let mut by_depth: Vec<Vec<FilterTask>> = Vec::new();
    let vp_rect = Rect::new(
        0.0,
        0.0,
        f32::from(viewport_phys.0) / scale.max(1e-6),
        f32::from(viewport_phys.1) / scale.max(1e-6),
    );
    for (idx, &is_active) in active_flag.iter().enumerate() {
        if !is_active {
            continue;
        }
        if let Some(task) = plan_filter_task(
            idx as u32,
            subtree_depth[idx],
            span_input_bounds[idx],
            frame,
            scale,
            vp_rect,
            max_dim,
        ) {
            let d = task.depth as usize;
            if by_depth.len() <= d {
                by_depth.resize_with(d + 1, Vec::new);
            }
            by_depth[d].push(task);
        }
    }

    if by_depth.iter().all(Vec::is_empty) {
        return Ok(HashMap::new());
    }

    let pipes = pipelines.get_or_insert_with(|| FilterPipelines::new(device, format));
    pipes.note_active_frame();

    let min_align = device.limits().min_uniform_buffer_offset_alignment;
    let mut staging = UniformStaging::new(min_align);
    let mut resolved: HashMap<u32, ResolvedFilterSlot> = HashMap::new();
    let mut output_page_idx = 0usize;

    // 3. 按深度从叶到根执行；每张图集页独立 `sub_encoder -> queue.submit()`，杜绝字形图集竞态。
    for tasks in by_depth {
        if tasks.is_empty() {
            continue;
        }
        let pages = shelf_pack_pages(tasks, max_dim);
        for (atlas_w, atlas_h, packed_tasks) in pages {
            let tex_id = TextureId(FILTER_ATLAS_TEXTURE_ID_BASE | (output_page_idx as u64));
            let needs_c = packed_tasks.iter().any(|p| task_needs_scratch_c(&p.task));

            pipes.ensure_scratch_a(device, atlas_w, atlas_h);
            pipes.ensure_scratch_b(device, atlas_w, atlas_h);
            if needs_c {
                pipes.ensure_scratch_c(device, atlas_w, atlas_h);
            }
            pipes.ensure_level_output(device, output_page_idx, atlas_w, atlas_h);

            let (tex_a_w, tex_a_h) = {
                let a = pipes.scratch_a.as_ref().expect("scratch A allocated");
                (a.width, a.height)
            };

            // 3a. 将本页全部 slot 编码进单张 `vello_gpu::Scene` 并光栅化到 `scratch_a`。
            let mut offscreen_scene = vello_gpu::Scene::new(tex_a_w as u16, tex_a_h as u16);
            for pt in &packed_tasks {
                let slot_base = Affine::translate((f64::from(pt.slot.x0), f64::from(pt.slot.y0)))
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
                    &resolved,
                    tile_budget,
                    &mut offscreen_scene,
                    resources,
                )?;
                *glyph_fallbacks += fallbacks;
            }

            let mut sub_encoder = device.create_command_encoder(&CommandEncoderDescriptor {
                label: Some("zenui filter depth encoder"),
            });
            {
                let mut options = RenderOptions::default();
                options.target_init = TargetInit::Clear(ClearSettings::Viewport {
                    color: AlphaColor::TRANSPARENT,
                });
                let scratch_a_view = &pipes.scratch_a.as_ref().expect("scratch A").view;
                vello
                    .render(
                        &offscreen_scene,
                        resources,
                        &mut sub_encoder,
                        RenderTarget {
                            view: scratch_a_view,
                            depth_view: None,
                        },
                        bindings,
                        options,
                    )
                    .map_err(|error| RenderError::Render {
                        message: error.to_string(),
                    })?;
            }

            // 3b. Phase A：规划本页全部 WGSL 滤镜 pass 并填充动态 Uniform 暂存切片。
            staging.clear();
            let mut scheduled: Vec<ScheduledPass> = Vec::new();
            let dims = |role: TexRole, p: &FilterPipelines| -> (u32, u32) {
                match role {
                    TexRole::ScratchA => {
                        let t = p.scratch_a.as_ref().expect("scratch A");
                        (t.width, t.height)
                    }
                    TexRole::ScratchB => {
                        let t = p.scratch_b.as_ref().expect("scratch B");
                        (t.width, t.height)
                    }
                    TexRole::ScratchC => {
                        let t = p.scratch_c.as_ref().expect("scratch C");
                        (t.width, t.height)
                    }
                    TexRole::LevelOutput => {
                        let t = &p.level_outputs[output_page_idx];
                        (t.width, t.height)
                    }
                }
            };
            let tex_sizes = PoolSizes {
                a: dims(TexRole::ScratchA, pipes),
                b: dims(TexRole::ScratchB, pipes),
                c: if needs_c {
                    dims(TexRole::ScratchC, pipes)
                } else {
                    (1, 1)
                },
                out: dims(TexRole::LevelOutput, pipes),
            };

            for pt in &packed_tasks {
                schedule_slot_passes(pt, tex_sizes, &mut staging, &mut scheduled);
            }

            // 3c. Phase B：在任何 render pass 录制前一次性上传 Uniform（确保动态缓冲不失效）。
            pipes.upload_uniforms(device, queue, staging.as_bytes());

            // 3d. Phase C：录制全部 WGSL pass；首次写 `LevelOutput` 时清空透明背景。
            let view_of = |role: TexRole| -> &wgpu::TextureView {
                match role {
                    TexRole::ScratchA => &pipes.scratch_a.as_ref().expect("scratch A").view,
                    TexRole::ScratchB => &pipes.scratch_b.as_ref().expect("scratch B").view,
                    TexRole::ScratchC => &pipes.scratch_c.as_ref().expect("scratch C").view,
                    TexRole::LevelOutput => &pipes.level_outputs[output_page_idx].view,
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
                    Some(src1) => pipes.make_tex2_bg(device, view_of(pass.src0), view_of(src1)),
                    None => pipes.make_tex1_bg(device, view_of(pass.src0)),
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

            // 3e. 立即提交本深度页，使离屏滤波产物与字形图集均已落盘后再进入上层深度。
            queue.submit(Some(sub_encoder.finish()));

            bindings.insert(tex_id, pipes.level_outputs[output_page_idx].view.clone());

            for pt in packed_tasks {
                let region = vello_gpu::RectU16::new(
                    pt.slot.x0 as u16,
                    pt.slot.y0 as u16,
                    pt.slot.x1() as u16,
                    pt.slot.y1() as u16,
                );
                resolved.insert(
                    pt.task.span_idx,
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
            output_page_idx += 1;
        }
    }

    pipes.note_used_level_outputs(output_page_idx);
    Ok(resolved)
}

fn item_unclipped_world_bounds(pt: &PropertyTrees, item: &DisplayItem) -> Rect {
    let item_world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let local_b = match &item.payload {
        DisplayPayload::Element { element, .. } => element.bounds,
        DisplayPayload::Scrollbar(bar) => bar.track(),
    };
    let unclipped = item_world.map_rect(local_b);
    if unclipped.width > 0.0 && unclipped.height > 0.0 {
        unclipped
    } else {
        item.world_paint_bounds
    }
}

/// 规划单个活跃滤镜效果组的滤波坐标系、可见输出裁剪框与逐级反向输入依赖框。
fn plan_filter_task(
    span_idx: u32,
    depth: u32,
    subtree_world: Rect,
    frame: &PaintFrame,
    scale: f32,
    viewport_logical: Rect,
    max_dim: u32,
) -> Option<FilterTask> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];
    let eff = pt.effects.get(span.effect_id);
    let raw_ops = eff.filter_ops.as_deref()?;
    let ops: Vec<FilterOp> = raw_ops
        .iter()
        .copied()
        .filter(|op| !op.is_identity())
        .collect();
    if ops.is_empty() || subtree_world.width <= 0.0 || subtree_world.height <= 0.0 {
        return None;
    }

    let world = pt
        .transforms
        .world_with_offset(eff.transform_id, eff.local_offset);
    let [a, b, c, d, _, _] = world.components();
    let axis_aligned = b.abs() < 1e-5 && c.abs() < 1e-5 && a.abs() > 1e-5 && d.abs() > 1e-5;

    // 仅沿活跃滤镜祖先链（加本节点）自顶向下增量施加区间裁剪与后置 `clip-path`，
    // 再按每级外层滤镜的精确逆向外扩 `[wr, wb, wl, wt]` 扩张输入需求：
    // 1. 绝不重施已在外层滤镜后生效的祖先 `overflow`/`clip-path`；
    // 2. 不受中间非滤镜层叠上下文 `clip_id` 干扰（保护 `position: fixed` 跳出祖先 `overflow` 的契约）。
    let mut filter_chain = Vec::new();
    let mut cur_eid = Some(span.effect_id);
    while let Some(eid) = cur_eid {
        if eid == EffectId::ROOT {
            break;
        }
        let node = pt.effects.get(eid);
        if eid == span.effect_id || node.has_active_filter() {
            filter_chain.push(eid);
        }
        cur_eid = node.parent;
    }
    let mut visible_world = viewport_logical;
    let mut prev_clip = ClipId::ROOT;
    let mut prev_eid: Option<EffectId> = None;
    for &eid in filter_chain.iter().rev() {
        let node = pt.effects.get(eid);
        visible_world = pt
            .clips
            .intersect_range(visible_world, node.clip_id, prev_clip, prev_eid);
        if let Some(cp) = &node.clip_path {
            if cp.is_empty {
                return None;
            }
            let nw = pt
                .transforms
                .world_with_offset(node.transform_id, node.local_offset);
            let cp_world = nw.map_rect(cp.bounds);
            visible_world = intersect_rect(visible_world, cp_world);
        }
        if visible_world.width <= 0.0 || visible_world.height <= 0.0 {
            return None;
        }
        if eid != span.effect_id {
            let [wl, wt, wr, wb] = node.world_filter_outset;
            if wl > 0.0 || wt > 0.0 || wr > 0.0 || wb > 0.0 {
                // 正向输出 `[x - wl .. x + wr]` 覆盖目标 `[vx0 .. vx1]` 等价于输入须落入 `[vx0 - wr .. vx1 + wl]`。
                visible_world = Rect::new(
                    visible_world.x - wr,
                    visible_world.y - wb,
                    visible_world.width + wr + wl,
                    visible_world.height + wb + wt,
                );
            }
        }
        prev_clip = node.clip_id;
        prev_eid = Some(eid);
    }

    // 构造“世界物理坐标 -> 滤波空间坐标”的线性变换 `phys_to_filter` 与逆变换 `filter_to_phys`。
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

    // 将子树包围盒与可见世界裁切框映射到滤波像素空间。
    let map_world_rect = |r: Rect| -> KurboRect {
        let m = phys_to_filter * Affine::scale(f64::from(scale));
        map_rect_affine(m, r)
    };
    let sub_f = map_world_rect(subtree_world);
    let vis_f = map_world_rect(visible_world);

    // 逐级前向与反向传播：确保统一 slot 同时覆盖可见输出、初始输入及全部中间滤镜阶段的必需像素域。
    let combined =
        compute_chain_slot_bounds(sub_f, vis_f, &ops, base_sx, base_sy, off_sign_x, off_sign_y)?;

    let x0 = (combined.x0.floor() - 1.0).max(-1e6);
    let y0 = (combined.y0.floor() - 1.0).max(-1e6);
    let x1 = (combined.x1.ceil() + 1.0).min(1e6);
    let y1 = (combined.y1.ceil() + 1.0).min(1e6);
    let raw_w = (x1 - x0).max(1.0);
    let raw_h = (y1 - y0).max(1.0);
    if !raw_w.is_finite() || !raw_h.is_finite() {
        return None;
    }

    // 若 slot 尺寸超出设备安全上限，按统一比例 `fit_scale` 优雅降尺，并严格钳制到 `max_dim - gutter`。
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
        depth,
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
    })
}

/// 计算滤镜链在统一 slot 上所需的最小合并域：先逐级前向计算每步支撑域 `F_0..=F_n`，
/// 取最终可见输出 `O = F_n ∩ vis_f`，再逆序逐级反向扩张并汇入 `need ∩ F_k`，避免中间离屏产物被提前截断。
fn compute_chain_slot_bounds(
    sub_f: KurboRect,
    vis_f: KurboRect,
    ops: &[FilterOp],
    sx: f32,
    sy: f32,
    sign_x: f32,
    sign_y: f32,
) -> Option<KurboRect> {
    let mut forward = Vec::with_capacity(ops.len() + 1);
    forward.push(sub_f);
    for &op in ops {
        let prev = *forward.last().expect("forward non-empty");
        forward.push(expand_single_op_forward(prev, op, sx, sy, sign_x, sign_y));
    }
    let needed_out = forward[ops.len()].intersect(vis_f);
    if needed_out.width() <= 0.0 || needed_out.height() <= 0.0 {
        return None;
    }
    let mut need = needed_out;
    let mut combined = needed_out;
    for (k, &op) in ops.iter().enumerate().rev() {
        need = expand_single_op_reverse(need, op, sx, sy, sign_x, sign_y);
        let stage_req = need.intersect(forward[k]);
        if stage_req.width() > 0.0 && stage_req.height() > 0.0 {
            combined = combined.union(stage_req);
        }
    }
    Some(combined)
}

fn expand_single_op_forward(
    rect: KurboRect,
    op: FilterOp,
    sx: f32,
    sy: f32,
    sign_x: f32,
    sign_y: f32,
) -> KurboRect {
    match op {
        FilterOp::Blur(px) => {
            let r = px.to_f32_px().max(0.0);
            let rx = f64::from(3.0 * r * sx);
            let ry = f64::from(3.0 * r * sy);
            KurboRect::new(rect.x0 - rx, rect.y0 - ry, rect.x1 + rx, rect.y1 + ry)
        }
        FilterOp::DropShadow {
            offset_x,
            offset_y,
            blur_radius,
            color,
        } => {
            if color.alpha() == 0 {
                return rect;
            }
            let dx = f64::from(offset_x.to_f32_px() * sx * sign_x);
            let dy = f64::from(offset_y.to_f32_px() * sy * sign_y);
            let rx = f64::from(3.0 * blur_radius.to_f32_px().max(0.0) * sx);
            let ry = f64::from(3.0 * blur_radius.to_f32_px().max(0.0) * sy);
            let shadow = KurboRect::new(
                rect.x0 + dx - rx,
                rect.y0 + dy - ry,
                rect.x1 + dx + rx,
                rect.y1 + dy + ry,
            );
            rect.union(shadow)
        }
        _ => rect,
    }
}

fn expand_single_op_reverse(
    need: KurboRect,
    op: FilterOp,
    sx: f32,
    sy: f32,
    sign_x: f32,
    sign_y: f32,
) -> KurboRect {
    match op {
        FilterOp::Blur(px) => {
            let r = px.to_f32_px().max(0.0);
            let rx = f64::from(3.0 * r * sx);
            let ry = f64::from(3.0 * r * sy);
            KurboRect::new(need.x0 - rx, need.y0 - ry, need.x1 + rx, need.y1 + ry)
        }
        FilterOp::DropShadow {
            offset_x,
            offset_y,
            blur_radius,
            color,
        } => {
            if color.alpha() == 0 {
                return need;
            }
            let dx = f64::from(offset_x.to_f32_px() * sx * sign_x);
            let dy = f64::from(offset_y.to_f32_px() * sy * sign_y);
            let rx = f64::from(3.0 * blur_radius.to_f32_px().max(0.0) * sx);
            let ry = f64::from(3.0 * blur_radius.to_f32_px().max(0.0) * sy);
            let shifted = KurboRect::new(
                need.x0 - dx - rx,
                need.y0 - dy - ry,
                need.x1 - dx + rx,
                need.y1 - dy + ry,
            );
            need.union(shifted)
        }
        _ => need,
    }
}

/// 货架打包（shelf-pack）：将同深度所有滤镜 slot 紧凑排入一张或多张不超过 `max_dim × max_dim` 的离屏图集。
fn shelf_pack_pages(mut tasks: Vec<FilterTask>, max_dim: u32) -> Vec<(u32, u32, Vec<PackedTask>)> {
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

fn task_needs_scratch_c(task: &FilterTask) -> bool {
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

/// 将滤镜链归并为步骤列表（连续色彩算子按 16 个一批合并为单 pass）。
enum CoalescedStep {
    ColorBatch(Vec<PackedColorOp>),
    Blur {
        sigma_x: f32,
        sigma_y: f32,
    },
    DropShadow {
        dx: f32,
        dy: f32,
        sigma_x: f32,
        sigma_y: f32,
        rgba: [f32; 4],
    },
}

fn coalesce_steps(task: &FilterTask) -> Vec<CoalescedStep> {
    let mut steps = Vec::new();
    let mut pending_colors: Vec<PackedColorOp> = Vec::new();
    let flush_colors = |pending: &mut Vec<PackedColorOp>, out: &mut Vec<CoalescedStep>| {
        while !pending.is_empty() {
            let take = pending.len().min(MAX_COLOR_OPS_PER_PASS);
            let chunk: Vec<PackedColorOp> = pending.drain(..take).collect();
            out.push(CoalescedStep::ColorBatch(chunk));
        }
    };

    for &op in &task.ops {
        if let Some(packed) = PackedColorOp::from_filter_op(op) {
            pending_colors.push(packed);
            continue;
        }
        flush_colors(&mut pending_colors, &mut steps);
        match op {
            FilterOp::Blur(px) => {
                let r = px.to_f32_px().max(0.0);
                let sx = r * task.scale_x;
                let sy = r * task.scale_y;
                if sx > 1e-4 || sy > 1e-4 {
                    steps.push(CoalescedStep::Blur {
                        sigma_x: sx,
                        sigma_y: sy,
                    });
                }
            }
            FilterOp::DropShadow {
                offset_x,
                offset_y,
                blur_radius,
                color,
            } => {
                if color.alpha() == 0 {
                    continue;
                }
                let r = blur_radius.to_f32_px().max(0.0);
                steps.push(CoalescedStep::DropShadow {
                    dx: offset_x.to_f32_px() * task.scale_x * task.offset_sign_x,
                    dy: offset_y.to_f32_px() * task.scale_y * task.offset_sign_y,
                    sigma_x: r * task.scale_x,
                    sigma_y: r * task.scale_y,
                    rgba: [
                        f32::from(color.0[0]) / 255.0,
                        f32::from(color.0[1]) / 255.0,
                        f32::from(color.0[2]) / 255.0,
                        f32::from(color.0[3]) / 255.0,
                    ],
                });
            }
            _ => {}
        }
    }
    flush_colors(&mut pending_colors, &mut steps);
    steps
}

#[derive(Clone, Copy)]
struct PoolSizes {
    a: (u32, u32),
    b: (u32, u32),
    c: (u32, u32),
    out: (u32, u32),
}

fn tex_size_of(role: TexRole, sizes: PoolSizes) -> (u32, u32) {
    match role {
        TexRole::ScratchA => sizes.a,
        TexRole::ScratchB => sizes.b,
        TexRole::ScratchC => sizes.c,
        TexRole::LevelOutput => sizes.out,
    }
}

/// 为单个 slot 调度全部 WGSL pass，确保最终结果精确落入 `TexRole::LevelOutput` 且全程零读写同源。
fn schedule_slot_passes(
    pt: &PackedTask,
    sizes: PoolSizes,
    staging: &mut UniformStaging,
    out: &mut Vec<ScheduledPass>,
) {
    let slot = pt.slot;
    let steps = coalesce_steps(&pt.task);
    if steps.is_empty() {
        // 极端退化（如缩放后 sigma 下溢为 0）：1:1 透传复制至 `LevelOutput`。
        let u_off = staging.push_scale(
            slot,
            tex_size_of(TexRole::LevelOutput, sizes),
            slot,
            EdgeMode::Transparent,
            false,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Scale,
            src0: TexRole::ScratchA,
            src1: None,
            dst: TexRole::LevelOutput,
            uniform_offset: u_off,
        });
        return;
    }

    let mut cur = TexRole::ScratchA;
    let last_idx = steps.len() - 1;
    for (idx, step) in steps.into_iter().enumerate() {
        let is_last = idx == last_idx;
        let dst = if is_last {
            TexRole::LevelOutput
        } else {
            cur.other_scratch()
        };
        match step {
            CoalescedStep::ColorBatch(ops) => {
                let u_off = staging.push_color_chain(slot, tex_size_of(dst, sizes), slot, &ops);
                out.push(ScheduledPass {
                    kind: FilterPassKind::Color,
                    src0: cur,
                    src1: None,
                    dst,
                    uniform_offset: u_off,
                });
                cur = dst;
            }
            CoalescedStep::Blur { sigma_x, sigma_y } => {
                let temp = if dst == TexRole::LevelOutput {
                    cur.other_scratch()
                } else {
                    // `cur` 与 `dst` 分占 `ScratchA` / `ScratchB`，若双轴模糊且需独立临时缓冲，
                    // 两步（H: cur -> dst，V: dst -> cur）只在 `is_last == false` 时需要最终落 `dst`；
                    // 更简单做法：令 `cur` 在双轴模糊后直接回写 `cur`（`H: cur -> other, V: other -> cur`），
                    // 仅当 `is_last == true` 时最后一步直写 `LevelOutput`！
                    cur.other_scratch()
                };
                if is_last {
                    schedule_gaussian_blur(
                        cur,
                        slot,
                        TexRole::LevelOutput,
                        temp,
                        TexRole::ScratchC,
                        sigma_x,
                        sigma_y,
                        EdgeMode::Transparent,
                        sizes,
                        staging,
                        out,
                    );
                    cur = TexRole::LevelOutput;
                } else {
                    // 非末步模糊：若双轴均非零，可原地回落 `cur`（H: cur -> temp, V: temp -> cur），
                    // 省去额外缓冲且保持读写纹理严格分离；单轴时写入 `temp`。
                    let target = if sigma_x > 1e-4 && sigma_y > 1e-4 {
                        cur
                    } else {
                        temp
                    };
                    schedule_gaussian_blur(
                        cur,
                        slot,
                        target,
                        temp,
                        TexRole::ScratchC,
                        sigma_x,
                        sigma_y,
                        EdgeMode::Transparent,
                        sizes,
                        staging,
                        out,
                    );
                    cur = target;
                }
            }
            CoalescedStep::DropShadow {
                dx,
                dy,
                sigma_x,
                sigma_y,
                rgba,
            } => {
                let orig_tex = cur;
                let blur_temp = orig_tex.other_scratch();
                let shadow_dst = if is_last {
                    TexRole::LevelOutput
                } else {
                    blur_temp
                };
                if sigma_x <= 1e-4 && sigma_y <= 1e-4 {
                    let u_off = staging.push_drop_shadow(
                        slot,
                        tex_size_of(shadow_dst, sizes),
                        slot,
                        slot,
                        (dx, dy),
                        rgba,
                    );
                    out.push(ScheduledPass {
                        kind: FilterPassKind::DropShadow,
                        src0: orig_tex,
                        src1: Some(orig_tex),
                        dst: shadow_dst,
                        uniform_offset: u_off,
                    });
                } else {
                    // 保留 `orig_tex` 原图不动，将模糊后的阴影 alpha 源写入 `ScratchC`。
                    schedule_gaussian_blur(
                        orig_tex,
                        slot,
                        TexRole::ScratchC,
                        blur_temp,
                        blur_temp,
                        sigma_x,
                        sigma_y,
                        EdgeMode::Transparent,
                        sizes,
                        staging,
                        out,
                    );
                    let u_off = staging.push_drop_shadow(
                        slot,
                        tex_size_of(shadow_dst, sizes),
                        slot,
                        slot,
                        (dx, dy),
                        rgba,
                    );
                    out.push(ScheduledPass {
                        kind: FilterPassKind::DropShadow,
                        src0: orig_tex,
                        src1: Some(TexRole::ScratchC),
                        dst: shadow_dst,
                        uniform_offset: u_off,
                    });
                }
                cur = shadow_dst;
            }
        }
    }
}

/// 调度 2D 可分离高斯模糊（支持各向异性 `(sigma_x, sigma_y)`；超大半径自动降采样金字塔有界执行）。
///
/// 约束：`temp` 必须与 `src` 及 `dst` 均不同（单轴直通时 `dst != src`）。
/// 金字塔中间层均落在 `slot` 内部子矩形 `(slot.x0, slot.y0, cur_w, cur_h)`，绝不污染相邻 slot。
#[allow(clippy::too_many_arguments)]
fn schedule_gaussian_blur(
    src: TexRole,
    slot: AtlasSlot,
    dst: TexRole,
    temp: TexRole,
    pyramid_alt: TexRole,
    sigma_x: f32,
    sigma_y: f32,
    edge: EdgeMode,
    sizes: PoolSizes,
    staging: &mut UniformStaging,
    out: &mut Vec<ScheduledPass>,
) {
    let needs_pyramid = sigma_x > DIRECT_BLUR_MAX_SIGMA || sigma_y > DIRECT_BLUR_MAX_SIGMA;
    if !needs_pyramid {
        schedule_direct_separable_blur(
            src, slot, dst, temp, sigma_x, sigma_y, edge, sizes, staging, out,
        );
        return;
    }

    // 计算降采样层级（每层长宽减半、有效 sigma 减半，直至两轴均 <= DIRECT_BLUR_MAX_SIGMA）。
    let mut level_slots = vec![slot];
    let mut eff_sx = sigma_x;
    let mut eff_sy = sigma_y;
    for _ in 0..MAX_PYRAMID_LEVELS {
        if eff_sx <= DIRECT_BLUR_MAX_SIGMA && eff_sy <= DIRECT_BLUR_MAX_SIGMA {
            break;
        }
        let prev = *level_slots.last().expect("at least one level");
        if prev.width <= 4 && prev.height <= 4 {
            break;
        }
        let next = AtlasSlot {
            x0: slot.x0,
            y0: slot.y0,
            width: prev.width.div_ceil(2).max(1),
            height: prev.height.div_ceil(2).max(1),
        };
        level_slots.push(next);
        eff_sx *= 0.5;
        eff_sy *= 0.5;
    }
    // 超过 5 层上限的极端模糊（如 `blur(1000px)`）将有效 sigma 有界夹紧，防止单 pass 超时。
    eff_sx = eff_sx.min(DIRECT_BLUR_MAX_SIGMA);
    eff_sy = eff_sy.min(DIRECT_BLUR_MAX_SIGMA);

    // 极小 slot（`<= 4×4`）无法继续降采样时退回单层直接分离滤波，保证精确写入 `dst` 且不覆写 `src`。
    if level_slots.len() == 1 {
        schedule_direct_separable_blur(
            src, slot, dst, temp, eff_sx, eff_sy, edge, sizes, staging, out,
        );
        return;
    }

    // 选定一对不触及 `src` 的金字塔乒乓缓冲 `(p0, p1)`：
    // 若 `pyramid_alt != temp` 则使用 `(temp, pyramid_alt)`；若 `pyramid_alt == temp`（即 `DropShadow` 场景
    // 下 `dst == ScratchC` 且 `temp == blur_temp`），则使用 `(temp, dst)`！
    let (p0, p1) = if pyramid_alt != temp && pyramid_alt != src {
        (temp, pyramid_alt)
    } else {
        (temp, dst)
    };
    debug_assert_ne!(p0, src);
    debug_assert_ne!(p0, p1);

    // 1. 逐层 2× 降采样（始终只在 `p0` / `p1` 间乒乓，绝不覆写 `src`）。
    let mut cur_tex = src;
    for i in 1..level_slots.len() {
        let next_tex = if cur_tex == p0 { p1 } else { p0 };
        let u_off = staging.push_scale(
            level_slots[i],
            tex_size_of(next_tex, sizes),
            level_slots[i - 1],
            edge,
            true,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Scale,
            src0: cur_tex,
            src1: None,
            dst: next_tex,
            uniform_offset: u_off,
        });
        cur_tex = next_tex;
    }

    // 2. 在最底层分辨率执行分离高斯模糊（仍在 `p0` / `p1` 间乒乓）。
    let small_slot = *level_slots.last().expect("small level");
    let other_p = if cur_tex == p0 { p1 } else { p0 };
    if eff_sx > 1e-4 && eff_sy > 1e-4 {
        schedule_direct_separable_blur(
            cur_tex, small_slot, cur_tex, other_p, eff_sx, eff_sy, edge, sizes, staging, out,
        );
    } else {
        schedule_direct_separable_blur(
            cur_tex, small_slot, other_p, cur_tex, eff_sx, eff_sy, edge, sizes, staging, out,
        );
        cur_tex = other_p;
    }

    // 3. 逐层双线性上采样回完整 slot 分辨率，最后一层精确落盘到 `dst`。
    for i in (0..(level_slots.len() - 1)).rev() {
        let target = if i == 0 {
            dst
        } else if cur_tex == p0 {
            p1
        } else {
            p0
        };
        // 若 `i == 0` 恰好 `cur_tex == dst`（例如 `p1 == dst`），先做一次中转写到 `p0` 避免读写同源。
        let (read_tex, src_slot) = if target == cur_tex {
            let hop = if cur_tex == p0 { p1 } else { p0 };
            let hop_off = staging.push_scale(
                level_slots[i + 1],
                tex_size_of(hop, sizes),
                level_slots[i + 1],
                edge,
                false,
            );
            out.push(ScheduledPass {
                kind: FilterPassKind::Scale,
                src0: cur_tex,
                src1: None,
                dst: hop,
                uniform_offset: hop_off,
            });
            (hop, level_slots[i + 1])
        } else {
            (cur_tex, level_slots[i + 1])
        };
        let u_off = staging.push_scale(
            level_slots[i],
            tex_size_of(target, sizes),
            src_slot,
            edge,
            false,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Scale,
            src0: read_tex,
            src1: None,
            dst: target,
            uniform_offset: u_off,
        });
        cur_tex = target;
    }
}

#[allow(clippy::too_many_arguments)]
fn schedule_direct_separable_blur(
    src: TexRole,
    slot: AtlasSlot,
    dst: TexRole,
    temp: TexRole,
    sigma_x: f32,
    sigma_y: f32,
    edge: EdgeMode,
    sizes: PoolSizes,
    staging: &mut UniformStaging,
    out: &mut Vec<ScheduledPass>,
) {
    let do_x = sigma_x > 1e-4;
    let do_y = sigma_y > 1e-4;
    if do_x && do_y {
        let rx = (3.0 * sigma_x).ceil().clamp(1.0, 48.0) as i32;
        let ry = (3.0 * sigma_y).ceil().clamp(1.0, 48.0) as i32;
        let u_h = staging.push_blur(
            slot,
            tex_size_of(temp, sizes),
            slot,
            (1.0, 0.0),
            sigma_x,
            rx,
            edge,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Blur,
            src0: src,
            src1: None,
            dst: temp,
            uniform_offset: u_h,
        });
        let u_v = staging.push_blur(
            slot,
            tex_size_of(dst, sizes),
            slot,
            (0.0, 1.0),
            sigma_y,
            ry,
            edge,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Blur,
            src0: temp,
            src1: None,
            dst,
            uniform_offset: u_v,
        });
    } else if do_x {
        let rx = (3.0 * sigma_x).ceil().clamp(1.0, 48.0) as i32;
        let u_h = staging.push_blur(
            slot,
            tex_size_of(dst, sizes),
            slot,
            (1.0, 0.0),
            sigma_x,
            rx,
            edge,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Blur,
            src0: src,
            src1: None,
            dst,
            uniform_offset: u_h,
        });
    } else if do_y {
        let ry = (3.0 * sigma_y).ceil().clamp(1.0, 48.0) as i32;
        let u_v = staging.push_blur(
            slot,
            tex_size_of(dst, sizes),
            slot,
            (0.0, 1.0),
            sigma_y,
            ry,
            edge,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Blur,
            src0: src,
            src1: None,
            dst,
            uniform_offset: u_v,
        });
    }
}

fn map_rect_affine(m: Affine, r: Rect) -> KurboRect {
    let corners = [
        m * KurboPoint::new(f64::from(r.x), f64::from(r.y)),
        m * KurboPoint::new(f64::from(r.right()), f64::from(r.y)),
        m * KurboPoint::new(f64::from(r.x), f64::from(r.bottom())),
        m * KurboPoint::new(f64::from(r.right()), f64::from(r.bottom())),
    ];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in corners {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    KurboRect::new(min_x, min_y, max_x, max_y)
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    if a.width <= 0.0 || a.height <= 0.0 {
        return b;
    }
    if b.width <= 0.0 || b.height <= 0.0 {
        return a;
    }
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

fn intersect_rect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_style::cascade::{ColorRgba, FixedPx};

    fn dummy_task(span_idx: u32, slot_w: u32, slot_h: u32) -> FilterTask {
        FilterTask {
            span_idx,
            depth: 0,
            slot_base_transform: Affine::IDENTITY,
            composite_transform: Affine::IDENTITY,
            slot_w,
            slot_h,
            scale_x: 1.0,
            scale_y: 1.0,
            offset_sign_x: 1.0,
            offset_sign_y: 1.0,
            quality: ImageQuality::Low,
            ops: Vec::new(),
        }
    }

    #[test]
    fn shelf_pack_pages_never_exceeds_max_dim_after_row_wrap() {
        for (max_dim, dims) in [
            (8192_u32, vec![(5000, 4095), (5000, 4095), (5000, 100)]),
            (4096_u32, vec![(4000, 2000), (4000, 2093), (1000, 100)]),
        ] {
            let tasks: Vec<FilterTask> = dims
                .iter()
                .enumerate()
                .map(|(i, &(w, h))| dummy_task(i as u32, w, h))
                .collect();
            let pages = shelf_pack_pages(tasks, max_dim);
            assert_eq!(
                pages.len(),
                2,
                "must split into 2 pages for max_dim={max_dim}"
            );
            let mut total_slots = 0usize;
            for (pw, ph, packed) in &pages {
                assert!(
                    *pw >= 1 && *pw <= max_dim,
                    "page_w={pw} exceeded max_dim={max_dim}"
                );
                assert!(
                    *ph >= 1 && *ph <= max_dim,
                    "page_h={ph} exceeded max_dim={max_dim}"
                );
                for (i, a) in packed.iter().enumerate() {
                    assert!(a.slot.x1() <= *pw && a.slot.y1() <= *ph);
                    for b in &packed[(i + 1)..] {
                        let sep_x = a.slot.x1().saturating_add(ATLAS_SLOT_GUTTER) <= b.slot.x0
                            || b.slot.x1().saturating_add(ATLAS_SLOT_GUTTER) <= a.slot.x0;
                        let sep_y = a.slot.y1().saturating_add(ATLAS_SLOT_GUTTER) <= b.slot.y0
                            || b.slot.y1().saturating_add(ATLAS_SLOT_GUTTER) <= a.slot.y0;
                        assert!(
                            sep_x || sep_y,
                            "slots on same page must keep gutter separation"
                        );
                    }
                }
                total_slots += packed.len();
            }
            assert_eq!(total_slots, dims.len());
        }
    }

    #[test]
    fn compute_chain_slot_bounds_preserves_intermediate_offscreen_shadow_for_downstream_blur() {
        let ops = vec![
            FilterOp::DropShadow {
                offset_x: FixedPx::from_px_i32(-30),
                offset_y: FixedPx::from_px_i32(0),
                blur_radius: FixedPx::from_px_i32(0),
                color: ColorRgba::new(255, 0, 0, 255),
            },
            FilterOp::Blur(FixedPx::from_px_i32(10)),
        ];
        let sub_f = KurboRect::new(10.0, 20.0, 30.0, 60.0);
        let vis_f = KurboRect::new(0.0, 0.0, 200.0, 100.0);
        let combined =
            compute_chain_slot_bounds(sub_f, vis_f, &ops, 1.0, 1.0, 1.0, 1.0).expect("slot bounds");
        assert!(
            combined.x0 <= -20.0 + 1e-6,
            "slot must cover offscreen drop-shadow at x=-20..0 before blur(10px), got {combined:?}"
        );
        assert!(combined.x1 >= 60.0 - 1e-6);
    }
}
