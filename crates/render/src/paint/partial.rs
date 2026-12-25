//! S07 Damage-Closed 局部编码规划与执行前置校验（ADR-0078）。
//!
//! 仅当全部前置条件成立时才启用局部编码：
//! 1. 物理像素对齐的脏矩形集合非空、数量与面积占比均在阈值内；
//! 2. 场景根不含触发 `vello_gpu` `root_is_blend_target` 的未隔离混合模式，且对顶层无 GPU 隔离图层的
//!    非 `Normal` `background-blend-mode` 保守回退全帧编码；
//! 3. 所有与物理像素脏区（含 ±1px 抗锯齿边缘召回余量）相交的展示项与滤镜效果组（含被裁剪盒的
//!    滤镜外溢祖先与嵌套子滤镜）均完整纳入；
//! 4. 局部编码在懒分配的同尺寸暂存纹理上以硬件 `LoadOp::Clear` 与 `depth_view: None`
//!    用原始未截断几何光栅化受影响条目，再按 `clear_rects` 经硬件 `copy_texture_to_texture`
//!    精确回写持久纹理，彻底杜绝脏区外双混与非整数缩放边界 1 LSB 舍入漂移。
//!
//! 任一条件不满足时返回 `None`，调用方无缝回退整帧渲染。

use std::collections::{HashMap, HashSet};

use vello_gpu::RectU16;
use vello_gpu::kurbo::{Affine, Rect as KurboRect};
use vello_gpu::peniko::Fill;
use zenui_style::cascade::BlendModeVal;

use crate::gpu::{RenderError, RenderPalette};
use crate::layout::geometry::Rect;
use crate::scene::{ClipId, Damage, DisplayPayload, EffectId, effective_paint_bounds};

use super::blend::ResolvedFilterSlot;
use super::clip_stack::ActiveClipStack;
use super::records::PaintFrame;

/// 局部编码允许的最大物理脏矩形个数（超过则直接回退全帧，避免复杂裁剪路径拖慢光栅化）。
const MAX_PARTIAL_DAMAGE_RECTS: usize = 16;
/// 局部编码允许的最大脏区面积占比（超过视口 60% 时全帧渲染更省开销）。
const MAX_PARTIAL_AREA_RATIO: f64 = 0.60;

/// 一次已通过全部前置条件检查的局部编码执行计划。
pub(crate) struct PartialEncodePlan {
    /// 硬件逐矩形将暂存纹理回写至持久纹理时使用的整数物理像素脏矩形集合。
    pub(crate) clear_rects: Vec<RectU16>,
    /// 按 CSS 2.2 Appendix E 绘制顺序升序排列的待编码展示项下标。
    pub(crate) included_items: Vec<u32>,
    /// 需要进入的 `EffectSpan` 下标集合（含根 span `0` 及所有包含脏项/相交滤镜的祖先闭包）。
    pub(crate) included_spans: HashSet<u32>,
    /// 仅包含 `included_spans` 内部边的子 span 邻接表（按 `span_idx` 升序，O(K * depth) 构建）。
    pub(crate) active_children: HashMap<u32, Vec<u32>>,
    /// 与脏区相交且需要执行离屏 WGSL 滤波的 `EffectSpan` 下标集合（含其内部嵌套滤镜子组）。
    pub(crate) active_filter_spans: HashSet<u32>,
}

impl PartialEncodePlan {
    #[inline]
    pub(crate) fn includes_span(&self, span_idx: u32) -> bool {
        self.included_spans.contains(&span_idx)
    }

    /// 返回落在 `[start, end)` 区间内的待编码展示项下标切片（利用有序性二分定位，严格 O(log K)）。
    #[inline]
    pub(crate) fn items_in_range(&self, start: u32, end: u32) -> &[u32] {
        if start >= end || self.included_items.is_empty() {
            return &[];
        }
        let lo = self.included_items.partition_point(|&idx| idx < start);
        let hi = self.included_items.partition_point(|&idx| idx < end);
        &self.included_items[lo..hi]
    }

    #[inline]
    pub(crate) fn child_spans_of(&self, span_idx: u32) -> &[u32] {
        self.active_children
            .get(&span_idx)
            .map_or(&[], Vec::as_slice)
    }

    /// 精确计算该局部编码计划将提交给编码器的绘制操作数（与 `encode_partial` 及 `filter_graph` 单源一致）。
    pub(crate) fn planned_ops(
        &self,
        frame: &PaintFrame,
        resolved_filter_spans: &HashSet<u32>,
    ) -> u64 {
        if self.included_items.is_empty() && self.active_filter_spans.is_empty() {
            return 0;
        }
        let dl = &frame.display_list;
        let pt = &frame.property_trees;
        fn count_span(
            span_idx: u32,
            plan: &PartialEncodePlan,
            resolved_filter_spans: &HashSet<u32>,
            dl: &crate::scene::DisplayList,
            pt: &crate::scene::PropertyTrees,
        ) -> u64 {
            if !plan.includes_span(span_idx) {
                return 0;
            }
            let span = dl.effect_spans[span_idx as usize];
            let eff = pt.effects.get(span.effect_id);
            if eff.is_invisible() || span.item_start >= span.item_end {
                return 0;
            }
            if eff.needs_offscreen_slot() {
                return u64::from(
                    resolved_filter_spans.contains(&span_idx)
                        && !pt.clips.get(eff.clip_id).is_empty,
                );
            }
            let mut ops = 0_u64;
            let mut cursor = span.item_start;
            for &child_idx in plan.child_spans_of(span_idx) {
                let child = dl.effect_spans[child_idx as usize];
                ops += plan.items_in_range(cursor, child.item_start).len() as u64;
                ops += count_span(child_idx, plan, resolved_filter_spans, dl, pt);
                cursor = child.item_end;
            }
            ops += plan.items_in_range(cursor, span.item_end).len() as u64;
            ops
        }
        count_span(0, self, resolved_filter_spans, dl, pt)
    }
}

/// 纯 CPU 规划与统计本帧编码条目数（与 GPU `render_prepared_persistent` 共用同一份
/// `plan_partial_encode` 与 `filter_graph::planned_resolved_filter_spans` 逻辑）。
///
/// 按已提交、有效且无残留 `uncommitted_dirty` 的 [`crate::PersistentTarget`] 建模返回
/// `(ops_encoded, partial_encode)`（调用方应传入与 `scene.viewport().scale()` 一致的 `scale`）；
/// 若需要结合真实持久目标的有效状态与未提交脏区合并语义进行规划，请使用 [`planned_encode_ops_for_target`]。
pub fn planned_encode_ops(
    scene: &crate::scene::Scene,
    paint: &super::PaintCache,
    scale: f32,
) -> (u64, bool) {
    let Some(frame) = paint.frame() else {
        return (0, false);
    };
    let stats = paint.stats();
    let phys_w = (scene.viewport().width() * scale).round().max(1.0) as u16;
    let phys_h = (scene.viewport().height() * scale).round().max(1.0) as u16;
    planned_encode_ops_with_damage(
        frame,
        stats.full_rebuild(),
        stats.damage(),
        true,
        scale,
        phys_w,
        phys_h,
    )
}

/// 结合真实 [`crate::PersistentTarget`] 事务状态（兼容性、有效位与 `uncommitted_dirty ∪ frame_damage` 合并）
/// 纯 CPU 规划本帧将实际提交给 GPU 编码器的 `(ops_encoded, partial_encode)`，与
/// `GpuRenderer::render_prepared_persistent` 的判定逻辑单源完全一致。
pub fn planned_encode_ops_for_target(
    scene: &crate::scene::Scene,
    paint: &super::PaintCache,
    persistent: &crate::gpu::PersistentTarget,
    scale: f32,
) -> (u64, bool) {
    let Some(frame) = paint.frame() else {
        return (0, false);
    };
    let stats = paint.stats();
    let phys_w = (scene.viewport().width() * scale).round().max(1.0) as u16;
    let phys_h = (scene.viewport().height() * scale).round().max(1.0) as u16;
    let persistent_valid = persistent.is_compatible_for_plan(phys_w, phys_h, scale, frame.palette);
    let effective_damage = persistent.effective_damage(stats.damage(), scene.viewport());
    planned_encode_ops_with_damage(
        frame,
        stats.full_rebuild(),
        &effective_damage,
        persistent_valid,
        scale,
        phys_w,
        phys_h,
    )
}

fn planned_encode_ops_with_damage(
    frame: &PaintFrame,
    full_rebuild: bool,
    effective_damage: &Damage,
    persistent_valid: bool,
    scale: f32,
    phys_w: u16,
    phys_h: u16,
) -> (u64, bool) {
    let can_try_partial = persistent_valid && !full_rebuild;
    if can_try_partial && effective_damage.is_empty() {
        return (0, true);
    }
    if can_try_partial
        && let Some(plan) = plan_partial_encode(frame, effective_damage, scale, phys_w, phys_h)
    {
        let resolved_filters = crate::gpu::filter_graph::planned_resolved_filter_spans(
            frame,
            Some(&plan.active_filter_spans),
            scale,
            (phys_w, phys_h),
        );
        return (plan.planned_ops(frame, &resolved_filters), true);
    }
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    if dl.effect_spans.is_empty() {
        return (0, false);
    }
    let resolved_filters = crate::gpu::filter_graph::planned_resolved_filter_spans(
        frame,
        None,
        scale,
        (phys_w, phys_h),
    );
    if dl.effect_spans.len() == 1 {
        let span = dl.effect_spans[0];
        let eff = pt.effects.get(span.effect_id);
        if eff.is_invisible() || span.item_start >= span.item_end {
            return (0, false);
        }
        if eff.needs_offscreen_slot() {
            return (
                u64::from(resolved_filters.contains(&0) && !pt.clips.get(eff.clip_id).is_empty),
                false,
            );
        }
        return (
            count_non_omitted_in_range(&frame.omitted_items, span.item_start, span.item_end),
            false,
        );
    }
    let mut child_spans: Vec<Vec<u32>> = vec![Vec::new(); dl.effect_spans.len()];
    for (idx, span) in dl.effect_spans.iter().enumerate() {
        if let Some(parent) = span.parent_span {
            child_spans[parent as usize].push(idx as u32);
        }
    }
    fn count_full_span(
        span_idx: u32,
        child_spans: &[Vec<u32>],
        resolved_filter_spans: &HashSet<u32>,
        omitted: &[u32],
        dl: &crate::scene::DisplayList,
        pt: &crate::scene::PropertyTrees,
    ) -> u64 {
        let span = dl.effect_spans[span_idx as usize];
        let eff = pt.effects.get(span.effect_id);
        if eff.is_invisible() || span.item_start >= span.item_end {
            return 0;
        }
        if eff.needs_offscreen_slot() {
            return u64::from(
                resolved_filter_spans.contains(&span_idx) && !pt.clips.get(eff.clip_id).is_empty,
            );
        }
        let mut ops = 0_u64;
        let mut cursor = span.item_start;
        for &child_idx in &child_spans[span_idx as usize] {
            let child = dl.effect_spans[child_idx as usize];
            ops += count_non_omitted_in_range(omitted, cursor, child.item_start);
            ops += count_full_span(
                child_idx,
                child_spans,
                resolved_filter_spans,
                omitted,
                dl,
                pt,
            );
            cursor = child.item_end;
        }
        ops += count_non_omitted_in_range(omitted, cursor, span.item_end);
        ops
    }
    (
        count_full_span(
            0,
            &child_spans,
            &resolved_filters,
            &frame.omitted_items,
            dl,
            pt,
        ),
        false,
    )
}

#[inline]
fn count_non_omitted_in_range(omitted: &[u32], start: u32, end: u32) -> u64 {
    let total = u64::from(end.saturating_sub(start));
    if omitted.is_empty() || total == 0 {
        return total;
    }
    let lo = omitted.partition_point(|&idx| idx < start);
    let hi = omitted.partition_point(|&idx| idx < end);
    total.saturating_sub((hi - lo) as u64)
}

/// 校验全部前置条件并规划一次 damage-closed 局部编码；任一条件不满足返回 `None` 走全帧回退。
pub(crate) fn plan_partial_encode(
    frame: &PaintFrame,
    damage: &Damage,
    scale: f32,
    phys_w: u16,
    phys_h: u16,
) -> Option<PartialEncodePlan> {
    if !scale.is_finite()
        || scale <= 0.0
        || phys_w == 0
        || phys_h == 0
        || damage.is_empty()
        || damage.is_full()
    {
        return None;
    }

    let pt = &frame.property_trees;
    let dl = &frame.display_list;
    if dl.effect_spans.is_empty() {
        return None;
    }

    // 前置条件 1：根层若存在未隔离的 `mix-blend-mode`，`vello_gpu` 会启用 `open_root_layer`
    // 并将整块 tile-aligned `scene_bbox` 回贴目标纹理，局部编码无法保证脏区外零扰动。
    if pt.effects.get(EffectId::ROOT).subtree_has_blend {
        return None;
    }

    // 1. 将逻辑脏矩形向外取整到物理像素网格并合并重叠/相邻矩形。
    let physical_rects = snap_and_coalesce_physical_rects(damage.rects(), scale, phys_w, phys_h);
    if physical_rects.is_empty() || physical_rects.len() > MAX_PARTIAL_DAMAGE_RECTS {
        return None;
    }
    let total_area: f64 = physical_rects
        .iter()
        .map(|r| (r.x1 - r.x0) * (r.y1 - r.y0))
        .sum();
    let viewport_area = f64::from(phys_w) * f64::from(phys_h);
    if viewport_area <= 0.0 || total_area / viewport_area > MAX_PARTIAL_AREA_RATIO {
        return None;
    }

    // 前置条件 2：若物理脏区命中任意活跃 `backdrop-filter` 的输出盒或反向输入采样域，
    // 保守回退完整帧波次 Render-Graph 路径；严格不相交时允许局部编码直接绕过全部背景滤波。
    for &span_idx in dl.backdrop_span_indices.iter() {
        let span = dl.effect_spans[span_idx as usize];
        let eff = pt.effects.get(span.effect_id);
        let Some(bf) = eff.backdrop_filter.as_deref() else {
            continue;
        };
        let world = pt
            .transforms
            .world_with_offset(eff.transform_id, eff.local_offset);
        let border_world = world.map_rect(bf.border_rect);
        let [wl, wt, wr, wb] = bf.world_input_outset;
        let input_world = Rect::new(
            border_world.x - wl,
            border_world.y - wt,
            border_world.width + wl + wr,
            border_world.height + wt + wb,
        );
        if logical_bounds_intersects_phys_with_aa(span.world_bounds, scale, &physical_rects)
            || logical_bounds_intersects_phys_with_aa(input_world, scale, &physical_rects)
        {
            return None;
        }
    }

    // 2. 构造带 2px 物理抗锯齿边缘召回余量的逻辑查询矩形（严格覆盖 `floor/ceil ± 1px` 召回上界），经 2D 空间网格召回候选绘制项。
    let inv_scale = 1.0_f64 / f64::from(scale);
    let aa_logical_pad = (2.0 * inv_scale) as f32;
    let query_logical_rects: Vec<Rect> = physical_rects
        .iter()
        .map(|r| {
            let x = (r.x0 * inv_scale) as f32 - aa_logical_pad;
            let y = (r.y0 * inv_scale) as f32 - aa_logical_pad;
            let right = (r.x1 * inv_scale) as f32 + aa_logical_pad;
            let bottom = (r.y1 * inv_scale) as f32 + aa_logical_pad;
            Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
        })
        .collect();

    let mut candidates = Vec::new();
    dl.spatial_grid
        .query_rects(&query_logical_rects, dl.items.len(), &mut candidates);

    // 3. 精确过滤与物理脏区相交（含 ±1px AA 召回）的绘制项，并检查顶层未建 GPU 图层的 `background-blend-mode`。
    let mut included_items: Vec<u32> = Vec::with_capacity(candidates.len());
    for item_idx in candidates {
        if frame.is_omitted(item_idx) {
            continue;
        }
        let item = &dl.items[item_idx as usize];
        if pt.effects.is_effectively_invisible(item.effect_id) {
            continue;
        }
        let eff_bounds = effective_paint_bounds(pt, item);
        if !logical_bounds_intersects_phys_with_aa(eff_bounds, scale, &physical_rects) {
            continue;
        }
        if !has_gpu_layer_ancestor(pt, item.effect_id) && item_has_non_normal_bg_blend(item) {
            return None;
        }
        included_items.push(item_idx);
    }

    // 4. 收集与物理脏区相交的活跃离屏槽位效果组（CSS `filter` / `mask` / 嵌套 Backdrop Root）：
    //    - 直接命中 `span.world_bounds` 的离屏组；
    //    - 任何 `included_items` 的离屏祖先组（覆盖源盒离屏或被祖先裁剪但 `blur`/`drop-shadow` 渗入视口的场景）；
    //    - 已激活离屏组的离屏祖先闭包与内部嵌套离屏子组闭包。
    let mut active_filter_spans: HashSet<u32> = HashSet::new();
    for &span_idx in dl.filtered_span_indices.iter() {
        let span = dl.effect_spans[span_idx as usize];
        if span.item_start >= span.item_end {
            continue;
        }
        let eff = pt.effects.get(span.effect_id);
        if !eff.needs_offscreen_slot() || pt.effects.is_effectively_invisible(span.effect_id) {
            continue;
        }
        if logical_bounds_intersects_phys_with_aa(span.world_bounds, scale, &physical_rects) {
            active_filter_spans.insert(span_idx);
        }
    }
    if !dl.filtered_span_indices.is_empty() {
        let initial_filters: Vec<u32> = active_filter_spans.iter().copied().collect();
        let mut mark_filter_ancestors = |start_span: u32| {
            let mut cur = Some(start_span);
            while let Some(si) = cur {
                let span = dl.effect_spans[si as usize];
                let eff = pt.effects.get(span.effect_id);
                if span.item_start < span.item_end
                    && eff.needs_offscreen_slot()
                    && !pt.effects.is_effectively_invisible(span.effect_id)
                {
                    active_filter_spans.insert(si);
                }
                cur = span.parent_span;
            }
        };
        for &item_idx in &included_items {
            let eid = dl.items[item_idx as usize].effect_id;
            if let Some(si) = dl.span_of_effect(eid) {
                mark_filter_ancestors(si);
            }
        }
        for fsi in initial_filters {
            if let Some(parent) = dl.effect_spans[fsi as usize].parent_span {
                mark_filter_ancestors(parent);
            }
        }
    }
    if !active_filter_spans.is_empty() {
        for &span_idx in dl.filtered_span_indices.iter() {
            if active_filter_spans.contains(&span_idx) {
                continue;
            }
            let mut cur = dl.effect_spans[span_idx as usize].parent_span;
            while let Some(p) = cur {
                if active_filter_spans.contains(&p) {
                    active_filter_spans.insert(span_idx);
                    break;
                }
                cur = dl.effect_spans[p as usize].parent_span;
            }
        }
        // 若受脏区影响的离屏组包含嵌套 Backdrop Root，回退整帧波次 Render-Graph 执行。
        if active_filter_spans.iter().any(|&si| {
            pt.effects
                .get(dl.effect_spans[si as usize].effect_id)
                .is_nested_backdrop_root()
        }) {
            return None;
        }
    }

    // 5. 构建需要访问的 `EffectSpan` 祖先闭包（始终包含根 span `0`）与稀疏子表（严格 O(K * depth)）。
    let mut included_spans: HashSet<u32> = HashSet::new();
    included_spans.insert(0);
    let mut mark_ancestors = |start_span: u32| {
        let mut cur = Some(start_span);
        while let Some(si) = cur {
            if !included_spans.insert(si) {
                break;
            }
            cur = dl.effect_spans[si as usize].parent_span;
        }
    };
    for &item_idx in &included_items {
        let eid = dl.items[item_idx as usize].effect_id;
        let si = dl.span_of_effect(eid)?;
        mark_ancestors(si);
    }
    for &fsi in &active_filter_spans {
        mark_ancestors(fsi);
    }

    let mut active_children: HashMap<u32, Vec<u32>> = HashMap::new();
    for &si in &included_spans {
        if let Some(parent) = dl.effect_spans[si as usize].parent_span {
            active_children.entry(parent).or_default().push(si);
        }
    }
    for children in active_children.values_mut() {
        children.sort_unstable();
    }

    let clear_rects: Vec<RectU16> = physical_rects
        .iter()
        .map(|r| RectU16 {
            x0: r.x0 as u16,
            y0: r.y0 as u16,
            x1: r.x1 as u16,
            y1: r.y1 as u16,
        })
        .collect();

    Some(PartialEncodePlan {
        clear_rects,
        included_items,
        included_spans,
        active_children,
        active_filter_spans,
    })
}

/// 按已验证的 [`PartialEncodePlan`] 执行单遍 damage-closed 局部编码：以与全帧完全一致的原始几何
/// 仅编码与脏区相交的展示项与滤镜组，再由调用方按 `clear_rects` 硬件精确回写持久纹理。
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_partial(
    frame: &PaintFrame,
    plan: &PartialEncodePlan,
    scale: f32,
    palette: RenderPalette,
    max_filter_dims: (u32, u32),
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    hybrid_actions: Option<&[crate::gpu::HybridVelloAction]>,
    tile_budget: &mut usize,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
) -> Result<super::EncodeStats, RenderError> {
    if frame.display_list.effect_spans.is_empty()
        || (plan.included_items.is_empty() && plan.active_filter_spans.is_empty())
    {
        return Ok(super::EncodeStats::default());
    }
    let scene_w = u32::from(target.width());
    let scene_h = u32::from(target.height());
    let mut glyph_fallbacks = 0;
    let mut ops_encoded = 0;
    let mut clip_stack = ActiveClipStack::new();
    super::encode_span(
        0,
        frame,
        None,
        Some(plan),
        hybrid_actions,
        scale,
        palette,
        scene_w,
        scene_h,
        max_filter_dims,
        Affine::IDENTITY,
        None,
        resolved_filters,
        resolved_backdrops,
        &mut clip_stack,
        target,
        resources,
        &mut glyph_fallbacks,
        &mut ops_encoded,
        tile_budget,
    )?;
    clip_stack.clear(target);
    target.reset_transform();
    target.set_fill_rule(Fill::NonZero);
    Ok(super::EncodeStats {
        glyph_fallbacks,
        ops_encoded,
    })
}

/// 按严格区间 `[range_start, range_end)` 编码 Backdrop 作用域 `root_span_idx` 内的单个波次片段。
///
/// 不变量：任一需要离屏图层（`needs_gpu_layer()`）的后代 span 要么是嵌套 Backdrop Root
/// （作为单一离屏槽位整体合成），要么是隔离透传层叠上下文（由 `backdrop_graph` 递归至
/// 独立持久化隔离表面执行），绝不会在 `encode_span_body_range` 中被波次切点截断成两次
/// 独立的 `push_layer`；仅无 GPU 图层的普通透传容器才会跨波次区间切分。
/// `offscreen_root_clip_ignore` 与 `baked_effect_id` 由调用方显式指定（嵌套 Backdrop Root
/// 忽略自身祖先裁剪并记为已烘焙，而隔离透传层继承外层 Backdrop Root 的裁剪边界）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_span_range(
    root_span_idx: u32,
    range_start: u32,
    range_end: u32,
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    scale: f32,
    palette: RenderPalette,
    max_filter_dims: (u32, u32),
    base_transform: Affine,
    offscreen_slot_clip: Option<KurboRect>,
    offscreen_root_clip_ignore: Option<ClipId>,
    baked_effect_id: Option<EffectId>,
    seed_backdrop_tex: Option<(vello_gpu::TextureId, u32, u32)>,
    fill_root_bg: Option<[u8; 4]>,
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    tile_budget: &mut usize,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
) -> Result<super::EncodeStats, RenderError> {
    let dl = &frame.display_list;
    if dl.effect_spans.is_empty() {
        return Ok(super::EncodeStats::default());
    }
    let scene_w = u32::from(target.width());
    let scene_h = u32::from(target.height());

    if let Some((tex_id, tw, th)) = seed_backdrop_tex {
        target.reset_transform();
        target.reset_paint_transform();
        target.set_paint(vello_gpu::peniko::ImageBrush {
            image: vello_gpu::ImageSource::external_texture(
                tex_id,
                vello_gpu::TextureRegion::Rect(RectU16::new(0, 0, tw as u16, th as u16)),
                true,
            ),
            sampler: vello_gpu::peniko::ImageSampler {
                alpha: 1.0,
                quality: vello_gpu::peniko::ImageQuality::Low,
                ..Default::default()
            },
        });
        target.fill_rect(&KurboRect::new(0.0, 0.0, f64::from(tw), f64::from(th)));
    } else if let Some(bg) = fill_root_bg {
        target.reset_transform();
        target.set_paint(super::color(bg));
        target.fill_rect(&KurboRect::new(
            0.0,
            0.0,
            f64::from(scene_w),
            f64::from(scene_h),
        ));
    }

    if range_start >= range_end {
        target.reset_transform();
        target.set_fill_rule(Fill::NonZero);
        return Ok(super::EncodeStats::default());
    }

    let mut clip_stack = ActiveClipStack::new();
    if let Some(slot_clip) = offscreen_slot_clip {
        clip_stack.push_pinned_rect(target, slot_clip);
    }
    if let Some(ignore_clip_id) = offscreen_root_clip_ignore {
        clip_stack.ignore_clip_ancestors(&frame.property_trees.clips, ignore_clip_id);
    }
    if let Some(baked_eid) = baked_effect_id {
        clip_stack.push_baked_effect(baked_eid);
    }

    let mut glyph_fallbacks = 0_u64;
    let mut ops_encoded = 0_u64;
    encode_span_body_range(
        root_span_idx,
        range_start,
        range_end,
        frame,
        child_spans,
        scale,
        palette,
        scene_w,
        scene_h,
        max_filter_dims,
        base_transform,
        offscreen_slot_clip,
        resolved_filters,
        resolved_backdrops,
        &mut clip_stack,
        target,
        resources,
        &mut glyph_fallbacks,
        &mut ops_encoded,
        tile_budget,
    )?;

    clip_stack.clear(target);
    if let Some(baked_eid) = baked_effect_id {
        clip_stack.pop_baked_effect(baked_eid);
    }
    if offscreen_slot_clip.is_some() {
        clip_stack.pop_pinned(target);
    }
    target.reset_transform();
    target.set_fill_rule(Fill::NonZero);
    Ok(super::EncodeStats {
        glyph_fallbacks,
        ops_encoded,
    })
}

#[allow(clippy::too_many_arguments)]
fn encode_span_body_range(
    span_idx: u32,
    range_start: u32,
    range_end: u32,
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    scale: f32,
    palette: RenderPalette,
    scene_w: u32,
    scene_h: u32,
    max_filter_dims: (u32, u32),
    base_transform: Affine,
    offscreen_slot_clip: Option<KurboRect>,
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    clip_stack: &mut ActiveClipStack,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    glyph_fallbacks: &mut u64,
    ops_encoded: &mut u64,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let dl = &frame.display_list;
    let span = dl.effect_spans[span_idx as usize];
    let mut cursor = span.item_start;
    for &child_idx in &child_spans[span_idx as usize] {
        let child = dl.effect_spans[child_idx as usize];
        let gap_s = cursor.max(range_start);
        let gap_e = child.item_start.min(range_end);
        if gap_s < gap_e {
            encode_item_range(
                gap_s,
                gap_e,
                frame,
                None,
                None,
                scale,
                palette,
                scene_w,
                scene_h,
                max_filter_dims,
                base_transform,
                offscreen_slot_clip,
                resolved_backdrops,
                clip_stack,
                target,
                resources,
                glyph_fallbacks,
                ops_encoded,
                tile_budget,
            )?;
        }
        if child.item_end > range_start && child.item_start < range_end {
            if child.item_start >= range_start && child.item_end <= range_end {
                super::encode_span(
                    child_idx,
                    frame,
                    Some(child_spans),
                    None,
                    None,
                    scale,
                    palette,
                    scene_w,
                    scene_h,
                    max_filter_dims,
                    base_transform,
                    offscreen_slot_clip,
                    resolved_filters,
                    resolved_backdrops,
                    clip_stack,
                    target,
                    resources,
                    glyph_fallbacks,
                    ops_encoded,
                    tile_budget,
                )?;
            } else {
                // 非 Backdrop Root 且无需 GPU 图层的透传容器跨越波次边界：按交集区间直接递归发射。
                // 需要 GPU 图层的隔离透传容器已由 `backdrop_graph` 递归至持久化隔离表面，绝不在此切分。
                let child_eff = frame.property_trees.effects.get(child.effect_id);
                if !child_eff.is_invisible() {
                    debug_assert!(
                        !child_eff.needs_gpu_layer(),
                        "needs_gpu_layer span must not straddle a wave boundary in encode_span_body_range"
                    );
                    encode_span_body_range(
                        child_idx,
                        range_start,
                        range_end,
                        frame,
                        child_spans,
                        scale,
                        palette,
                        scene_w,
                        scene_h,
                        max_filter_dims,
                        base_transform,
                        offscreen_slot_clip,
                        resolved_filters,
                        resolved_backdrops,
                        clip_stack,
                        target,
                        resources,
                        glyph_fallbacks,
                        ops_encoded,
                        tile_budget,
                    )?;
                }
            }
        }
        cursor = child.item_end;
    }
    let tail_s = cursor.max(range_start);
    let tail_e = span.item_end.min(range_end);
    if tail_s < tail_e {
        encode_item_range(
            tail_s,
            tail_e,
            frame,
            None,
            None,
            scale,
            palette,
            scene_w,
            scene_h,
            max_filter_dims,
            base_transform,
            offscreen_slot_clip,
            resolved_backdrops,
            clip_stack,
            target,
            resources,
            glyph_fallbacks,
            ops_encoded,
            tile_budget,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn encode_item_range(
    start: u32,
    end: u32,
    frame: &PaintFrame,
    partial: Option<&PartialEncodePlan>,
    hybrid_actions: Option<&[crate::gpu::HybridVelloAction]>,
    scale: f32,
    palette: RenderPalette,
    scene_w: u32,
    scene_h: u32,
    max_filter_dims: (u32, u32),
    base_transform: Affine,
    offscreen_slot_clip: Option<KurboRect>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    clip_stack: &mut ActiveClipStack,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    glyph_fallbacks: &mut u64,
    ops_encoded: &mut u64,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let dl = &frame.display_list;
    let mut emit_idx = |item_idx: u32| -> Result<(), RenderError> {
        if frame.is_omitted(item_idx) {
            return Ok(());
        }
        *ops_encoded += 1;
        let action = hybrid_actions
            .and_then(|actions| actions.get(item_idx as usize).copied())
            .unwrap_or(crate::gpu::HybridVelloAction::Full);
        if action == crate::gpu::HybridVelloAction::Skip {
            return Ok(());
        }
        let fg_only = action == crate::gpu::HybridVelloAction::ForegroundOnly;
        super::encode_item(
            &dl.items[item_idx as usize],
            fg_only,
            frame,
            scale,
            palette,
            scene_w,
            scene_h,
            max_filter_dims,
            base_transform,
            offscreen_slot_clip,
            resolved_backdrops,
            clip_stack,
            target,
            resources,
            glyph_fallbacks,
            tile_budget,
        )
    };
    if let Some(plan) = partial {
        for &item_idx in plan.items_in_range(start, end) {
            emit_idx(item_idx)?;
        }
    } else {
        for idx in start..end {
            emit_idx(idx)?;
        }
    }
    Ok(())
}

/// 将逻辑矩形集合向外取整到整数物理像素网格、夹到视口内并合并所有重叠矩形。
pub(crate) fn snap_and_coalesce_physical_rects(
    logical_rects: &[Rect],
    scale: f32,
    phys_w: u16,
    phys_h: u16,
) -> Vec<KurboRect> {
    let s = f64::from(scale);
    let max_x = f64::from(phys_w);
    let max_y = f64::from(phys_h);
    let mut snapped: Vec<KurboRect> = Vec::with_capacity(logical_rects.len());
    for rect in logical_rects {
        if !(rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite())
            || rect.width <= 0.0
            || rect.height <= 0.0
        {
            continue;
        }
        // 逻辑脏矩形映射到物理像素后向外各扩 1 个物理像素（夹到视口内），
        // 严格包住 125%/150% 非整数缩放下的圆角、描边与亚像素字形抗锯齿边缘。
        let x0 = ((f64::from(rect.x) * s).floor() - 1.0).clamp(0.0, max_x);
        let y0 = ((f64::from(rect.y) * s).floor() - 1.0).clamp(0.0, max_y);
        let x1 = ((f64::from(rect.right()) * s).ceil() + 1.0).clamp(0.0, max_x);
        let y1 = ((f64::from(rect.bottom()) * s).ceil() + 1.0).clamp(0.0, max_y);
        if x1 > x0 && y1 > y0 {
            snapped.push(KurboRect::new(x0, y0, x1, y1));
        }
    }
    // 迭代合并任意相交或共边相邻的物理矩形，保证输出集合两两严格无重叠。
    loop {
        let mut merged = false;
        'outer: for i in 0..snapped.len() {
            for j in (i + 1)..snapped.len() {
                if rects_overlap_or_touch(snapped[i], snapped[j]) {
                    snapped[i] = snapped[i].union(snapped[j]);
                    snapped.swap_remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }
    snapped.sort_by(|a, b| {
        a.y0.total_cmp(&b.y0)
            .then_with(|| a.x0.total_cmp(&b.x0))
            .then_with(|| a.y1.total_cmp(&b.y1))
            .then_with(|| a.x1.total_cmp(&b.x1))
    });
    snapped
}

#[inline]
fn rects_overlap_or_touch(a: KurboRect, b: KurboRect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

#[inline]
fn logical_bounds_intersects_phys_with_aa(
    logical: Rect,
    scale: f32,
    phys_rects: &[KurboRect],
) -> bool {
    if !(logical.x.is_finite()
        && logical.y.is_finite()
        && logical.width.is_finite()
        && logical.height.is_finite())
        || logical.width <= 0.0
        || logical.height <= 0.0
    {
        return false;
    }
    let s = f64::from(scale);
    // 按 ±1 物理像素外扩，召回紧贴脏区边界的静态邻居抗锯齿边缘像素，消除高 DPI 1px 差分毛刺。
    let px0 = (f64::from(logical.x) * s).floor() - 1.0;
    let py0 = (f64::from(logical.y) * s).floor() - 1.0;
    let px1 = (f64::from(logical.right()) * s).ceil() + 1.0;
    let py1 = (f64::from(logical.bottom()) * s).ceil() + 1.0;
    phys_rects
        .iter()
        .any(|r| px0 < r.x1 && px1 > r.x0 && py0 < r.y1 && py1 > r.y0)
}

fn has_gpu_layer_ancestor(pt: &crate::scene::PropertyTrees, mut eid: EffectId) -> bool {
    while eid != EffectId::ROOT {
        let node = pt.effects.get(eid);
        if node.needs_gpu_layer() {
            return true;
        }
        match node.parent {
            Some(parent) => eid = parent,
            None => break,
        }
    }
    false
}

fn item_has_non_normal_bg_blend(item: &crate::scene::DisplayItem) -> bool {
    let DisplayPayload::Element { element, .. } = &item.payload else {
        return false;
    };
    let Some(vis) = element.paint_visuals.as_deref() else {
        return false;
    };
    if vis.bg_blend_mode != BlendModeVal::Normal {
        return true;
    }
    vis.bg_layers
        .as_deref()
        .and_then(|l| l.blend_modes.as_deref())
        .is_some_and(|modes| modes.iter().any(|&m| m != BlendModeVal::Normal))
}
