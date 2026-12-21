//! S09 Backdrop 作用域步骤规划、空间依赖波次划分与单槽位 `backdrop-filter` 任务规划。
//!
//! 从 [`super::backdrop_graph`] 拆分出纯规划与分析逻辑，保持渲染图执行器与规划器各自聚焦且
//! 远低于生产文件行数预算。

use vello_gpu::kurbo::Affine;
use vello_gpu::peniko::ImageQuality;
use zenui_style::cascade::{BlendModeVal, FilterOp};

use crate::layout::geometry::Rect;
use crate::paint::PaintFrame;
use crate::scene::{DisplayList, EffectId, PropertyTrees};

use super::filter_graph::{
    ATLAS_SLOT_GUTTER, FilterTask, compute_filter_chain_visible_world, expand_single_op,
    intersect_rect, item_unclipped_world_bounds, map_rect_affine, union_rect_pub,
};

/// 单个 Backdrop 作用域内的有序执行步骤（相邻无依赖的 `backdrop-filter` 合并为同一波次，
/// 非 Backdrop Root 的隔离透传层叠上下文作为独立递归作用域切入）。
pub(super) enum ScopeStep {
    Wave(BackdropWave),
    Passthrough(u32),
}

/// 同一波次内互不空间依赖的活跃 `backdrop-filter` 消费者集合。
pub(super) struct BackdropWave {
    pub(super) start_item: u32,
    pub(super) span_indices: Vec<u32>,
}

enum DirectScopeItem {
    Consumer(u32),
    Passthrough(u32),
}

impl DirectScopeItem {
    fn span_idx(&self) -> u32 {
        match *self {
            Self::Consumer(si) | Self::Passthrough(si) => si,
        }
    }
}

/// 收集直属 `root_span_idx` 作用域的全部活跃 `backdrop-filter` 消费者与隔离透传层叠上下文，
/// 并按严格绘制顺序与空间依赖划分为最少执行步骤列表。
///
/// 遍历在两类边界处停止下探：
/// 1. `eff.is_backdrop_root`：嵌套 Backdrop Root 拥有独立离屏表面，由离屏槽位递归求解；
/// 2. `eff.is_isolated_backdrop_passthrough()`：非 Backdrop Root 但含 `mix-blend-mode`
///    隔离图层的透传层叠上下文（如 `isolation: isolate`、`transform`、`z-index`、`<overlay>`），
///    交由递归 `render_backdrop_scope` 在持久化隔离表面上执行，避免跨波次切分丢失前段隔离像素。
pub(super) fn collect_scope_steps(
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    root_span_idx: u32,
) -> Vec<ScopeStep> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let root_effect_id = dl.effect_spans[root_span_idx as usize].effect_id;

    let mut direct: Vec<DirectScopeItem> = Vec::new();
    fn visit(
        span_idx: u32,
        dl: &DisplayList,
        pt: &PropertyTrees,
        child_spans: &[Vec<u32>],
        out: &mut Vec<DirectScopeItem>,
    ) {
        for &c in &child_spans[span_idx as usize] {
            let span = dl.effect_spans[c as usize];
            let eff = pt.effects.get(span.effect_id);
            if eff.is_invisible() || span.item_start >= span.item_end {
                continue;
            }
            if eff.has_active_backdrop_filter() {
                out.push(DirectScopeItem::Consumer(c));
                // `has_active_backdrop_filter()` 本身即是 Backdrop Root，不继续穿透其后代。
                continue;
            }
            if eff.is_backdrop_root {
                continue;
            }
            if eff.is_isolated_backdrop_passthrough() {
                out.push(DirectScopeItem::Passthrough(c));
                continue;
            }
            visit(c, dl, pt, child_spans, out);
        }
    }
    visit(root_span_idx, dl, pt, child_spans, &mut direct);
    direct.sort_by_key(|item| dl.effect_spans[item.span_idx() as usize].item_start);

    let mut steps: Vec<ScopeStep> = Vec::new();
    let mut consumer_run: Vec<u32> = Vec::new();
    for item in direct {
        match item {
            DirectScopeItem::Consumer(si) => consumer_run.push(si),
            DirectScopeItem::Passthrough(si) => {
                if !consumer_run.is_empty() {
                    for wave in partition_backdrop_waves(frame, root_effect_id, &consumer_run) {
                        steps.push(ScopeStep::Wave(wave));
                    }
                    consumer_run.clear();
                }
                steps.push(ScopeStep::Passthrough(si));
            }
        }
    }
    if !consumer_run.is_empty() {
        for wave in partition_backdrop_waves(frame, root_effect_id, &consumer_run) {
            steps.push(ScopeStep::Wave(wave));
        }
    }
    steps
}

/// 将连续有序的 `backdrop-filter` 消费者按严格空间依赖划分为最少波次：
/// 仅当 `B_j` 的反向输入采样域与 `[wave.start_item .. B_j.item_start)` 内全部已绘几何
/// （含其沿祖先效果链到 `root_effect_id` 之间的全部 `world_filter_outset` 外扩）严格不相交时合批。
fn partition_backdrop_waves(
    frame: &PaintFrame,
    root_effect_id: EffectId,
    consumers: &[u32],
) -> Vec<BackdropWave> {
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
        let can_merge = if waves.last().is_some() {
            // 将自上一波次快照点以来、位于 `span.item_start` 之前的全部已绘几何及其祖先滤镜外扩并入 `dirty_rects`。
            while dirty_cursor < span.item_start {
                let item = &dl.items[dirty_cursor as usize];
                if !pt.effects.is_effectively_invisible(item.effect_id) {
                    let mut b = item_unclipped_world_bounds(pt, item);
                    if b.width > 0.0 && b.height > 0.0 {
                        let mut cur = item.effect_id;
                        while cur != root_effect_id {
                            let en = pt.effects.get(cur);
                            let [wl, wt, wr, wb] = en.world_filter_outset;
                            if wl > 0.0 || wt > 0.0 || wr > 0.0 || wb > 0.0 {
                                b = Rect::new(
                                    b.x - wl,
                                    b.y - wt,
                                    b.width + wl + wr,
                                    b.height + wt + wb,
                                );
                            }
                            match en.parent {
                                Some(pid) => cur = pid,
                                None => break,
                            }
                        }
                        if dirty_rects.len() >= 64 {
                            let merged = dirty_rects.drain(..).fold(b, union_rect_pub);
                            dirty_rects.push(merged);
                        } else {
                            dirty_rects.push(b);
                        }
                    }
                }
                dirty_cursor += 1;
            }
            dirty_rects.iter().all(|&dr| {
                let inter = intersect_rect(dr, in_rect);
                inter.width <= 0.0 || inter.height <= 0.0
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
pub(super) fn chunk_has_unisolated_root_blend(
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
        dl: &DisplayList,
        pt: &PropertyTrees,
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
///
/// 通过 [`compute_filter_chain_visible_world`] 与 `plan_filter_task` 共享单源可见域传播，
/// 同时计入自身与全部祖先 `filter` 的 `world_filter_outset`，防止 `backdrop-filter + filter`
/// 在屏幕外投射阴影或 `clip-path` 边缘模糊时过早裁掉背景像素。
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_backdrop_task(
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
    let visible_world = compute_filter_chain_visible_world(span_idx, frame, vp_logical, true)?;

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
