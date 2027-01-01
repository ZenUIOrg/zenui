//! 纯 CPU 离屏效果组任务规划器（CSS `filter` / `mask` / 嵌套 Backdrop Root 共用）。
//!
//! 本模块不依赖 GPU 后端，供无头 `planned_encode_ops` 与启用 `gpu` 特性后的
//! `gpu::filter_graph` / `gpu::backdrop_plan` 单源共享完全一致的可见域裁剪与反向依赖传播。

use std::collections::HashSet;

use vello_common::kurbo::{Affine, Point as KurboPoint, Rect as KurboRect};
use vello_common::peniko::ImageQuality;
use zenui_style::cascade::FilterOp;

use crate::layout::geometry::Rect;
use crate::paint::PaintFrame;
use crate::scene::{ClipId, DisplayItem, DisplayPayload, EffectId, PropertyTrees};

/// 同图集相邻 slot 之间预留的透明隔离带（物理像素），杜绝边界渗色。
pub(crate) const ATLAS_SLOT_GUTTER: u32 = 2;

/// 单个待执行的活跃离屏效果组规划（CSS `filter` / `mask` / 嵌套 Backdrop Root 共用）。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) struct FilterTask {
    pub(crate) span_idx: u32,
    pub(crate) depth: u32,
    /// 将场景物理坐标映射进该 slot 局部像素 `[0..slot_w, 0..slot_h]` 的前置矩阵（尚未叠加图集偏移）。
    pub(crate) slot_base_transform: Affine,
    /// 将处理后 slot `[0..slot_w, 0..slot_h]` 贴回父场景物理坐标的合成矩阵。
    pub(crate) composite_transform: Affine,
    /// slot 在滤波空间中的物理尺寸（整数像素，≥ 1）。
    pub(crate) slot_w: u32,
    pub(crate) slot_h: u32,
    /// 滤波空间每逻辑像素对应的物理缩放 `(sx, sy)`（含降尺 `fit_scale`）。
    pub(crate) scale_x: f32,
    pub(crate) scale_y: f32,
    /// `drop-shadow` 偏移符号（轴对齐镜像变换时保留负号）。
    pub(crate) offset_sign_x: f32,
    pub(crate) offset_sign_y: f32,
    /// 贴回父场景时的采样质量（轴对齐 1:1 用 `Low`，旋转/缩放回退用 `Medium`）。
    pub(crate) quality: ImageQuality,
    /// 过滤后的非恒等滤镜操作链（纯 `mask` 或纯嵌套 Backdrop Root 时可为空）。
    pub(crate) ops: Vec<FilterOp>,
    /// 该任务是否需要在滤波之后继续执行 CSS `mask-*` 多图层蒙版合成。
    pub(crate) has_mask: bool,
    /// 滤波空间原点 `[x0, y0]`，与图集槽位偏移组合后可还原场景空间 TPDF 抖动坐标（与货架排布无关）。
    pub(crate) dither_origin: [f32; 2],
    /// 该任务是否为非根 Backdrop Root（需由 `backdrop_graph` 递归执行内部波次）。
    pub(crate) is_nested_backdrop_root: bool,
}

/// 单帧 `EffectSpan` 子表与自底向上派生的离屏深度与未裁切输入/输出包围盒。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) struct SpanTreeBounds {
    pub(crate) child_spans: Vec<Vec<u32>>,
    pub(crate) active_flag: Vec<bool>,
    pub(crate) subtree_depth: Vec<u32>,
    pub(crate) span_input_bounds: Vec<Rect>,
    pub(crate) span_output_bounds: Vec<Rect>,
}

/// O(1) 检查展示列表是否存在至少一个需要离屏槽位的效果组（`filter` / `mask` / 嵌套 Backdrop Root）。
pub(crate) fn frame_has_active_filters(frame: &PaintFrame) -> bool {
    !frame.display_list.filtered_span_indices.is_empty()
}

/// O(1) 检查展示列表是否存在至少一个活跃 CSS `backdrop-filter` 效果组。
#[cfg(feature = "gpu")]
pub(crate) fn frame_has_active_backdrops(frame: &PaintFrame) -> bool {
    !frame.display_list.backdrop_span_indices.is_empty()
}

/// 构建 `EffectSpan` 子表，并自底向上汇总每个 span 的离屏嵌套深度与未裁切世界输入包围盒。
pub(crate) fn build_span_tree_and_bounds(frame: &PaintFrame) -> SpanTreeBounds {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let effects = &pt.effects;

    let span_count = dl.effect_spans.len();
    let mut child_spans: Vec<Vec<u32>> = vec![Vec::new(); span_count];
    for (idx, span) in dl.effect_spans.iter().enumerate() {
        if let Some(parent) = span.parent_span {
            child_spans[parent as usize].push(idx as u32);
        }
    }

    let mut active_flag = vec![false; span_count];
    let mut subtree_depth = vec![0_u32; span_count];
    let mut has_child_offscreen = vec![false; span_count];
    let mut span_input_bounds = vec![Rect::new(0.0, 0.0, 0.0, 0.0); span_count];
    let mut span_output_bounds = vec![Rect::new(0.0, 0.0, 0.0, 0.0); span_count];
    for idx in (0..span_count).rev() {
        let span = dl.effect_spans[idx];
        let eff = effects.get(span.effect_id);
        let invisible = eff.is_invisible();
        let is_active = span.item_start < span.item_end
            && eff.needs_offscreen_slot()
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
            if active_flag[c as usize] || has_child_offscreen[c as usize] {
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
        has_child_offscreen[idx] = any_child;
        subtree_depth[idx] = max_child_d;
    }

    SpanTreeBounds {
        child_spans,
        active_flag,
        subtree_depth,
        span_input_bounds,
        span_output_bounds,
    }
}

/// 纯 CPU 规划本帧真正会产出离屏槽位的任务与 `EffectSpan` 子表（单源供 GPU 执行器与 CPU `planned_encode_ops` 共用）。
pub(crate) fn collect_filter_tasks(
    frame: &PaintFrame,
    allowed_spans: Option<&HashSet<u32>>,
    skip_nested_backdrop_roots: bool,
    scale: f32,
    viewport_phys: (u16, u16),
    max_dim: u32,
) -> (Vec<Vec<FilterTask>>, Vec<Vec<u32>>) {
    let tree = build_span_tree_and_bounds(frame);
    let mut by_depth: Vec<Vec<FilterTask>> = Vec::new();
    let vp_rect = Rect::new(
        0.0,
        0.0,
        f32::from(viewport_phys.0) / scale.max(1e-6),
        f32::from(viewport_phys.1) / scale.max(1e-6),
    );
    for (idx, &is_active) in tree.active_flag.iter().enumerate() {
        if !is_active || allowed_spans.is_some_and(|set| !set.contains(&(idx as u32))) {
            continue;
        }
        if let Some(task) = plan_filter_task(
            idx as u32,
            tree.subtree_depth[idx],
            tree.span_input_bounds[idx],
            frame,
            scale,
            vp_rect,
            max_dim,
        ) {
            if skip_nested_backdrop_roots && task.is_nested_backdrop_root {
                continue;
            }
            let d = task.depth as usize;
            if by_depth.len() <= d {
                by_depth.resize_with(d + 1, Vec::new);
            }
            by_depth[d].push(task);
        }
    }
    (by_depth, tree.child_spans)
}

/// 纯 CPU 计算将被离屏 Render-Graph 实际产出槽位的 `EffectSpan` 下标集合（无活跃离屏组时 O(1) 返回空集）。
pub(crate) fn planned_resolved_filter_spans(
    frame: &PaintFrame,
    allowed_spans: Option<&HashSet<u32>>,
    scale: f32,
    viewport_phys: (u16, u16),
) -> HashSet<u32> {
    if !frame_has_active_filters(frame) || viewport_phys.0 == 0 || viewport_phys.1 == 0 {
        return HashSet::new();
    }
    let max_filter_w = 4096_u32
        .max(
            u32::from(viewport_phys.0)
                .next_multiple_of(4)
                .saturating_add(512),
        )
        .min(u32::from(u16::MAX));
    let max_filter_h = 4096_u32
        .max(
            u32::from(viewport_phys.1)
                .next_multiple_of(4)
                .saturating_add(512),
        )
        .min(u32::from(u16::MAX));
    let max_dim = max_filter_w.max(max_filter_h).max(64);
    let (by_depth, _) =
        collect_filter_tasks(frame, allowed_spans, false, scale, viewport_phys, max_dim);
    let mut out = HashSet::new();
    for level in by_depth {
        for task in level {
            out.insert(task.span_idx);
        }
    }
    out
}

pub(crate) fn item_unclipped_world_bounds(pt: &PropertyTrees, item: &DisplayItem) -> Rect {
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

/// 自顶向下沿离线效果链计算 `span_idx` 所需的逻辑世界可见域：
/// 依次与祖先 `clip_id`、`clip_path` 求交，并按每级滤镜的 `world_filter_outset` 反向扩张，
/// 保证离屏阴影或模糊把视口外/裁剪外像素拉入可见区时不被提前截断。
///
/// - `plan_filter_task` 传入 `expand_self_filter_outset = false`（其自身滤镜算子在滤波空间单独反向展开）；
/// - `plan_backdrop_task` 传入 `expand_self_filter_outset = true`，确保同元素 `backdrop-filter + filter`
///   与 `clip-path` 组合时为下游 `filter` 保留完整背景像素输入域。
pub(crate) fn compute_filter_chain_visible_world(
    span_idx: u32,
    frame: &PaintFrame,
    viewport_logical: Rect,
    expand_self_filter_outset: bool,
) -> Option<Rect> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];

    let mut filter_chain = Vec::new();
    let mut cur_eid = Some(span.effect_id);
    while let Some(eid) = cur_eid {
        if eid == EffectId::ROOT {
            break;
        }
        let node = pt.effects.get(eid);
        if eid == span.effect_id || node.needs_offscreen_slot() {
            filter_chain.push(eid);
        }
        cur_eid = node.parent;
    }

    let mut visible_world = viewport_logical;
    let mut prev_clip = ClipId::ROOT;
    let mut prev_eid: Option<EffectId> = None;
    for &eid in filter_chain.iter().rev() {
        let node = pt.effects.get(eid);
        visible_world = pt.clips.intersect_range(
            &pt.transforms,
            visible_world,
            node.clip_id,
            prev_clip,
            prev_eid,
            false,
        );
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
        if eid != span.effect_id || expand_self_filter_outset {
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
    Some(visible_world)
}

/// 规划单个活跃离屏效果组的滤波坐标系、可见输出裁剪框与逐级反向输入依赖框。
pub(crate) fn plan_filter_task(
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
    let ops: Vec<FilterOp> = eff
        .filter_ops
        .as_deref()
        .map(|raw| raw.iter().copied().filter(|op| !op.is_identity()).collect())
        .unwrap_or_default();
    let has_mask = eff.has_active_mask();
    let is_nested_backdrop_root = eff.is_nested_backdrop_root();
    if (ops.is_empty() && !has_mask && !is_nested_backdrop_root)
        || subtree_world.width <= 0.0
        || subtree_world.height <= 0.0
    {
        return None;
    }

    let world = pt
        .transforms
        .world_with_offset(eff.transform_id, eff.local_offset);
    let [a, b, c, d, _, _] = world.components();
    let axis_aligned = b.abs() < 1e-5 && c.abs() < 1e-5 && a.abs() > 1e-5 && d.abs() > 1e-5;

    let visible_world =
        compute_filter_chain_visible_world(span_idx, frame, viewport_logical, false)?;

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
        has_mask,
        dither_origin: [x0 as f32, y0 as f32],
        is_nested_backdrop_root,
    })
}

/// 计算滤镜链在统一 slot 上所需的最小合并域：先逐级前向计算每步支撑域 `F_0..=F_n`，
/// 取最终可见输出 `O = F_n ∩ vis_f`，再逆序逐级反向扩张并汇入 `need ∩ F_k`，避免中间离屏产物被提前截断。
pub(crate) fn compute_chain_slot_bounds(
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
        forward.push(expand_single_op(prev, op, sx, sy, sign_x, sign_y, 1.0));
    }
    let needed_out = forward[ops.len()].intersect(vis_f);
    if needed_out.width() <= 0.0 || needed_out.height() <= 0.0 {
        return None;
    }
    let mut need = needed_out;
    let mut combined = needed_out;
    for (k, &op) in ops.iter().enumerate().rev() {
        // 模糊 `drop-shadow` 先在未偏移坐标下把原图模糊写入 `ScratchC`，再由着色器按 `frag_pos - (dx, dy)` 采样，
        // 统一 slot 须同时覆盖未偏移模糊中间域 `(need - (dx, dy)) ∩ (F_k ± (rx, ry))`，避免阴影反侧光晕被槽边截断。
        if let FilterOp::DropShadow {
            offset_x,
            offset_y,
            blur_radius,
            color,
        } = op
            && color.alpha() > 0
        {
            let r = blur_radius.to_f32_px().max(0.0);
            if r > 0.0 {
                let dx = f64::from(offset_x.to_f32_px() * sx * sign_x);
                let dy = f64::from(offset_y.to_f32_px() * sy * sign_y);
                let rx = f64::from(3.0 * r * sx);
                let ry = f64::from(3.0 * r * sy);
                let unshifted_need =
                    KurboRect::new(need.x0 - dx, need.y0 - dy, need.x1 - dx, need.y1 - dy);
                let blur_support = KurboRect::new(
                    forward[k].x0 - rx,
                    forward[k].y0 - ry,
                    forward[k].x1 + rx,
                    forward[k].y1 + ry,
                );
                let blur_stage_req = unshifted_need.intersect(blur_support);
                if blur_stage_req.width() > 0.0 && blur_stage_req.height() > 0.0 {
                    combined = combined.union(blur_stage_req);
                }
            }
        }
        need = expand_single_op(need, op, sx, sy, sign_x, sign_y, -1.0);
        let stage_req = need.intersect(forward[k]);
        if stage_req.width() > 0.0 && stage_req.height() > 0.0 {
            combined = combined.union(stage_req);
        }
    }
    Some(combined)
}

/// 单步前向（`dir_sign = 1.0`）或反向（`dir_sign = -1.0`）支撑域展开。
pub(crate) fn expand_single_op(
    rect: KurboRect,
    op: FilterOp,
    sx: f32,
    sy: f32,
    sign_x: f32,
    sign_y: f32,
    dir_sign: f64,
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
            let dx = dir_sign * f64::from(offset_x.to_f32_px() * sx * sign_x);
            let dy = dir_sign * f64::from(offset_y.to_f32_px() * sy * sign_y);
            let rx = f64::from(3.0 * blur_radius.to_f32_px().max(0.0) * sx);
            let ry = f64::from(3.0 * blur_radius.to_f32_px().max(0.0) * sy);
            rect.union(KurboRect::new(
                rect.x0 + dx - rx,
                rect.y0 + dy - ry,
                rect.x1 + dx + rx,
                rect.y1 + dy + ry,
            ))
        }
        _ => rect,
    }
}

pub(crate) fn map_rect_affine(m: Affine, r: Rect) -> KurboRect {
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

#[cfg(feature = "gpu")]
pub(crate) fn union_rect_pub(a: Rect, b: Rect) -> Rect {
    union_rect(a, b)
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

pub(crate) fn intersect_rect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}
