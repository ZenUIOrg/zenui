//! 混合 GPU-Native SDF 与 `vello_gpu` 三阶段（`Pre-SDF -> Single Vello -> Post-SDF`）规划器。
//!
//! 关键不变量：
//! 1. 使用 64×64 栈分配屏幕瓦片位图（`[u64; 64]`，512 字节零堆分配）执行精确保守 2D 重叠判定，
//!    严格保持 CSS 2.2 Appendix E 绘制顺序：任何两项只要屏幕保守包围盒相交，其在三阶段中的相对
//!    先后顺序与展示列表完全一致；
//! 2. 全帧与 `PersistentTarget` 局部编码共享同一份展示列表级分类逻辑（局部编码仅筛选
//!    `PartialEncodePlan::included_items` 发射 GPU 实例），保证全帧与局部编码对每个像素的管线
//!    归属 100% 一致，杜绝 1 LSB 差分漂移；
//! 3. 不满足轴对齐正缩放、纯矩形裁剪、非隔离效果组或简单 SDF 几何条件的条目无缝退回 `vello_gpu`。

use std::collections::HashMap;

use vello_gpu::kurbo::Rect as KurboRect;
use zenui_style::cascade::{
    BackgroundBoxVal, BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer,
    BackgroundSizeLayer, BlendModeVal, BorderStyleVal, FixedPercent, GradientColorSpace,
    GradientStopColor, GradientStopItem, GradientStopPos, LengthPercentage, LengthPercentageOrAuto,
    LinearGradientDirection,
};

use crate::layout::geometry::Rect;
use crate::paint::{
    CornerRadii, PaintFrame, PartialEncodePlan, ResolvedFilterSlot, effective_border_widths,
    resolve_bg_box,
};
use crate::scene::{
    ClipId, ClipShape, ClipTree, DisplayItem, DisplayPayload, EffectId, ElementPart, PaintElement,
    PropertyTrees, ResolvedStyle, TransformTree,
};

use super::sdf_pipeline::{QuadInstance, SdfBatchBuffers, ShadowInstance};
use super::{RenderPalette, resolve_color};

/// 单条展示项交给 `vello_gpu` 编码阶段的行为指令。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HybridVelloAction {
    /// 完整走 `vello_gpu` 编码（按条目原本的 `ElementPart`）。
    #[default]
    Full,
    /// 背景/边框/外阴影已由 Pre-SDF 阶段原生绘制，`vello_gpu` 仅编码前景部分（`ElementPart::ForegroundOnly`）。
    ForegroundOnly,
    /// 整条展示项已由 Pre-SDF 或 Post-SDF 原生绘制，`vello_gpu` 直接跳过（仍计入 `ops_encoded`）。
    Skip,
}

/// 精确 2D 碰撞集合：64×64 瓦片位图做 O(1) 负过滤，命中时在 16 条水平分带中执行精确 AABB 求交，
/// 既保持微秒级规划开销，又彻底杜绝粗粒度瓦片误碰撞导致无关邻居在 SDF 与 Vello 间切换。
struct ExactRectMask {
    tiles: [u64; 64],
    bands: [Vec<[f32; 4]>; 16],
}

impl Default for ExactRectMask {
    fn default() -> Self {
        Self {
            tiles: [0_u64; 64],
            bands: std::array::from_fn(|_| Vec::new()),
        }
    }
}

impl ExactRectMask {
    #[inline]
    fn rect_to_tiles(rect: [f32; 4], inv_w: f32, inv_h: f32) -> Option<(u64, usize, usize)> {
        if !(rect[0].is_finite()
            && rect[1].is_finite()
            && rect[2].is_finite()
            && rect[3].is_finite())
            || rect[2] <= rect[0]
            || rect[3] <= rect[1]
        {
            return None;
        }
        let fx0 = (rect[0] - 1.0) * inv_w;
        let fx1 = (rect[2] + 1.0) * inv_w;
        let fy0 = (rect[1] - 1.0) * inv_h;
        let fy1 = (rect[3] + 1.0) * inv_h;
        if fx1 < 0.0 || fx0 >= 64.0 || fy1 < 0.0 || fy0 >= 64.0 {
            return None;
        }
        let x0 = fx0.floor().clamp(0.0, 63.0) as u32;
        let x1 = fx1.floor().clamp(0.0, 63.0) as u32;
        let y0 = fy0.floor().clamp(0.0, 63.0) as usize;
        let y1 = fy1.floor().clamp(0.0, 63.0) as usize;
        if x1 < x0 || y1 < y0 {
            return None;
        }
        let span = x1 - x0;
        let mask = if span >= 63 {
            u64::MAX
        } else {
            ((1_u64 << (span + 1)) - 1) << x0
        };
        Some((mask, y0, y1))
    }

    #[inline]
    fn intersects(&self, rect: [f32; 4], inv_w: f32, inv_h: f32) -> bool {
        let Some((mask, y0, y1)) = Self::rect_to_tiles(rect, inv_w, inv_h) else {
            return false;
        };
        let mut tile_hit = false;
        for &row in &self.tiles[y0..=y1] {
            if (row & mask) != 0 {
                tile_hit = true;
                break;
            }
        }
        if !tile_hit {
            return false;
        }
        // 在 ±1px 抗锯齿余量下执行精确 AABB 求交，杜绝无关非重叠邻居被粗瓦片误伤。
        let q0 = rect[0] - 1.0;
        let q1 = rect[1] - 1.0;
        let q2 = rect[2] + 1.0;
        let q3 = rect[3] + 1.0;
        let b0 = y0 >> 2;
        let b1 = y1 >> 2;
        for band in &self.bands[b0..=b1] {
            for r in band {
                if q0 < r[2] && q2 > r[0] && q1 < r[3] && q3 > r[1] {
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    fn mark(&mut self, rect: [f32; 4], inv_w: f32, inv_h: f32) {
        let Some((mask, y0, y1)) = Self::rect_to_tiles(rect, inv_w, inv_h) else {
            return;
        };
        for row in &mut self.tiles[y0..=y1] {
            *row |= mask;
        }
        let padded = [rect[0] - 1.0, rect[1] - 1.0, rect[2] + 1.0, rect[3] + 1.0];
        let b0 = y0 >> 2;
        let b1 = y1 >> 2;
        for band in &mut self.bands[b0..=b1] {
            band.push(padded);
        }
    }
}

/// 单个可走 SDF 原生管线的元素/滚动条载荷（在分类通过后才真正打包写入 `SdfBatchBuffers`）。
enum SdfPayload {
    Element {
        shadows: Vec<ShadowInstance>,
        quads: Vec<QuadInstance>,
    },
    Scrollbar {
        quads: [Option<QuadInstance>; 2],
    },
}

enum PlannedOpKind {
    /// 整个展示项均由 SDF 绘制（无前景或 `BackdropOnly` 或 `Scrollbar`）。
    PureSdf {
        item_idx: u32,
        bounds: [f32; 4],
        payload: SdfPayload,
    },
    /// 背景/边框/外阴影由 SDF 绘制，前景（文字/图标/图像/外轮廓等）走 Vello。
    SplitSdfAndVello {
        item_idx: u32,
        backdrop_bounds: [f32; 4],
        foreground_bounds: [f32; 4],
        payload: SdfPayload,
    },
    /// 必须走 Vello 的展示项或离屏滤镜合成槽位。
    VelloOnly {
        item_idx: Option<u32>,
        bounds: [f32; 4],
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpPhase {
    PreSdf,
    Vello,
    PostSdf,
}

/// 混合规划输出：Vello 每条目动作表、纯 SDF 短路精准操作计数与本帧是否需要启动 `vello_gpu` 渲染。
pub(super) struct HybridPlan {
    pub(super) vello_actions: Vec<HybridVelloAction>,
    pub(super) any_vello_work: bool,
    pub(super) pure_sdf_ops_count: u64,
}

/// 规划整帧或局部编码的 `Pre-SDF -> Single Vello -> Post-SDF` 三阶段绘制方案并填充 `batches`。
///
/// 返回 `None` 表示当前帧存在根级未隔离 `mix-blend-mode` 等必须直通 Vello 的条件。
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_hybrid_frame(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    viewport_phys: (u16, u16),
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    partial: Option<&PartialEncodePlan>,
    batches: &mut SdfBatchBuffers,
) -> Option<HybridPlan> {
    batches.clear();
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    if dl.effect_spans.is_empty() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    // 根级存在未隔离 `mix-blend-mode` 时，`vello_gpu` 需要自绘根背景以参与混合；直接走纯 Vello。
    if pt.effects.get(EffectId::ROOT).subtree_has_blend {
        return None;
    }

    let phys_w = f32::from(viewport_phys.0.max(1));
    let phys_h = f32::from(viewport_phys.1.max(1));
    let vp_rect = [0.0_f32, 0.0, phys_w, phys_h];
    let inv_w = 64.0 / phys_w;
    let inv_h = 64.0 / phys_h;

    let mut child_spans: Vec<Vec<u32>> = vec![Vec::new(); dl.effect_spans.len()];
    for (idx, span) in dl.effect_spans.iter().enumerate() {
        if let Some(parent) = span.parent_span {
            child_spans[parent as usize].push(idx as u32);
        }
    }

    // 预缓存每个 `ClipId` 的祖先链是否全为轴对齐矩形（O(clips) 均摊）。
    let mut clip_rect_cache: HashMap<u32, bool> = HashMap::new();
    let mut ops: Vec<PlannedOpKind> = Vec::with_capacity(dl.items.len());
    collect_ops_in_span(
        0,
        false,
        frame,
        &child_spans,
        scale,
        palette,
        vp_rect,
        resolved_filters,
        &mut clip_rect_cache,
        &mut ops,
    );

    // Phase 1（前向扫描）：贪心将不被任何先前 Vello/非-Pre 条目遮挡的 SDF 图元推入 Pre-SDF。
    let mut phases = vec![OpPhase::Vello; ops.len()];
    let mut blocked_pre = ExactRectMask::default();
    for (i, op) in ops.iter().enumerate() {
        match op {
            PlannedOpKind::PureSdf { bounds, .. } => {
                if !blocked_pre.intersects(*bounds, inv_w, inv_h) {
                    phases[i] = OpPhase::PreSdf;
                } else {
                    phases[i] = OpPhase::Vello;
                    blocked_pre.mark(*bounds, inv_w, inv_h);
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                backdrop_bounds,
                foreground_bounds,
                ..
            } => {
                if !blocked_pre.intersects(*backdrop_bounds, inv_w, inv_h) {
                    phases[i] = OpPhase::PreSdf;
                    blocked_pre.mark(*foreground_bounds, inv_w, inv_h);
                } else {
                    phases[i] = OpPhase::Vello;
                    blocked_pre.mark(*backdrop_bounds, inv_w, inv_h);
                    blocked_pre.mark(*foreground_bounds, inv_w, inv_h);
                }
            }
            PlannedOpKind::VelloOnly { bounds, .. } => {
                phases[i] = OpPhase::Vello;
                blocked_pre.mark(*bounds, inv_w, inv_h);
            }
        }
    }

    // Phase 2（后向扫描）：将未被任何后续 Vello 条目遮挡的剩余纯 SDF 条目（如顶层滚动条/卡片）推入 Post-SDF。
    let mut blocked_post = ExactRectMask::default();
    for (i, op) in ops.iter().enumerate().rev() {
        match op {
            PlannedOpKind::PureSdf { bounds, .. } => {
                if phases[i] == OpPhase::PreSdf {
                    continue;
                }
                if !blocked_post.intersects(*bounds, inv_w, inv_h) {
                    phases[i] = OpPhase::PostSdf;
                } else {
                    blocked_post.mark(*bounds, inv_w, inv_h);
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                backdrop_bounds,
                foreground_bounds,
                ..
            } => {
                if phases[i] != OpPhase::PreSdf {
                    blocked_post.mark(*backdrop_bounds, inv_w, inv_h);
                }
                blocked_post.mark(*foreground_bounds, inv_w, inv_h);
            }
            PlannedOpKind::VelloOnly { bounds, .. } => {
                blocked_post.mark(*bounds, inv_w, inv_h);
            }
        }
    }

    // Phase 3：生成与全帧/局部编码完全一致的 `vello_actions`，仅对当前需要绘制的条目发射 GPU 实例。
    let mut vello_actions = vec![HybridVelloAction::Full; dl.items.len()];
    let mut any_vello_work = false;
    let mut pure_sdf_ops_count = 0_u64;
    let item_selected = |idx: u32| -> bool {
        match partial {
            Some(plan) => !plan.items_in_range(idx, idx + 1).is_empty(),
            None => true,
        }
    };

    for (op, &phase) in ops.iter().zip(phases.iter()) {
        match op {
            PlannedOpKind::PureSdf {
                item_idx, payload, ..
            } => {
                let selected = item_selected(*item_idx);
                if selected {
                    pure_sdf_ops_count += 1;
                }
                match phase {
                    OpPhase::PreSdf => {
                        vello_actions[*item_idx as usize] = HybridVelloAction::Skip;
                        if selected {
                            emit_payload(batches, false, payload);
                        }
                    }
                    OpPhase::PostSdf => {
                        vello_actions[*item_idx as usize] = HybridVelloAction::Skip;
                        if selected {
                            emit_payload(batches, true, payload);
                        }
                    }
                    OpPhase::Vello => {
                        if selected {
                            any_vello_work = true;
                        }
                    }
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                item_idx, payload, ..
            } => {
                let selected = item_selected(*item_idx);
                if selected {
                    pure_sdf_ops_count += 1;
                }
                if phase == OpPhase::PreSdf {
                    vello_actions[*item_idx as usize] = HybridVelloAction::ForegroundOnly;
                    if selected {
                        emit_payload(batches, false, payload);
                        any_vello_work = true;
                    }
                } else if selected {
                    any_vello_work = true;
                }
            }
            PlannedOpKind::VelloOnly { item_idx, .. } => {
                if item_idx.is_none_or(item_selected) {
                    any_vello_work = true;
                }
            }
        }
    }

    // 若局部编码计划中包含已解析离屏滤镜槽位，确保 Vello 阶段执行以贴回滤镜图集。
    if !resolved_filters.is_empty() {
        any_vello_work = true;
    }

    Some(HybridPlan {
        vello_actions,
        any_vello_work,
        pure_sdf_ops_count,
    })
}

fn emit_payload(batches: &mut SdfBatchBuffers, is_post: bool, payload: &SdfPayload) {
    match payload {
        SdfPayload::Element { shadows, quads } => {
            for &s in shadows {
                batches.push_shadow(is_post, s);
            }
            for &q in quads {
                batches.push_quad(is_post, q);
            }
        }
        SdfPayload::Scrollbar { quads } => {
            for q in quads.iter().flatten() {
                batches.push_quad(is_post, *q);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_ops_in_span(
    span_idx: u32,
    ancestor_forces_vello: bool,
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    clip_rect_cache: &mut HashMap<u32, bool>,
    ops: &mut Vec<PlannedOpKind>,
) {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];
    let eff = pt.effects.get(span.effect_id);
    if eff.is_invisible() || span.item_start >= span.item_end {
        return;
    }
    if resolved_filters.contains_key(&span_idx) {
        if !pt.clips.get(eff.clip_id).is_empty {
            let b = scale_rect_to_phys(span.world_bounds, scale, vp_rect);
            ops.push(PlannedOpKind::VelloOnly {
                item_idx: None,
                bounds: b,
            });
        }
        return;
    }
    if eff.needs_offscreen_slot() {
        return;
    }

    let forces_vello = ancestor_forces_vello || eff.needs_gpu_layer() || eff.clip_path.is_some();

    let mut cursor = span.item_start;
    for &child_idx in &child_spans[span_idx as usize] {
        let child = dl.effect_spans[child_idx as usize];
        for idx in cursor..child.item_start {
            classify_display_item(
                idx,
                forces_vello,
                frame,
                scale,
                palette,
                vp_rect,
                clip_rect_cache,
                ops,
            );
        }
        collect_ops_in_span(
            child_idx,
            forces_vello,
            frame,
            child_spans,
            scale,
            palette,
            vp_rect,
            resolved_filters,
            clip_rect_cache,
            ops,
        );
        cursor = child.item_end;
    }
    for idx in cursor..span.item_end {
        classify_display_item(
            idx,
            forces_vello,
            frame,
            scale,
            palette,
            vp_rect,
            clip_rect_cache,
            ops,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_display_item(
    idx: u32,
    forces_vello: bool,
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    clip_rect_cache: &mut HashMap<u32, bool>,
    ops: &mut Vec<PlannedOpKind>,
) {
    let pt = &frame.property_trees;
    let item = &frame.display_list.items[idx as usize];
    let clip_node = pt.clips.get(item.clip_id);
    if clip_node.is_empty {
        return;
    }

    let fallback_bounds = scale_rect_to_phys(item.world_paint_bounds, scale, vp_rect);
    if forces_vello {
        ops.push(PlannedOpKind::VelloOnly {
            item_idx: Some(idx),
            bounds: fallback_bounds,
        });
        return;
    }

    if !clip_chain_is_pure_axis_rect(&pt.clips, &pt.transforms, item.clip_id, clip_rect_cache) {
        ops.push(PlannedOpKind::VelloOnly {
            item_idx: Some(idx),
            bounds: fallback_bounds,
        });
        return;
    }

    let clip_phys = intersect_rect4(
        [
            clip_node.world_aabb.x * scale,
            clip_node.world_aabb.y * scale,
            clip_node.world_aabb.right() * scale,
            clip_node.world_aabb.bottom() * scale,
        ],
        vp_rect,
    );
    if clip_phys[2] <= clip_phys[0] || clip_phys[3] <= clip_phys[1] {
        return;
    }

    let world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let [ma, mb, mc, md, mtx, mty] = world.components();
    // 仅加速轴对齐正缩放变换；旋转、斜切、镜像与退化矩阵回落 `vello_gpu`。
    if mb.abs() >= 1e-5
        || mc.abs() >= 1e-5
        || !ma.is_finite()
        || !md.is_finite()
        || ma <= 1e-5
        || md <= 1e-5
    {
        ops.push(PlannedOpKind::VelloOnly {
            item_idx: Some(idx),
            bounds: fallback_bounds,
        });
        return;
    }
    let sx = ma * scale;
    let sy = md * scale;
    let tx = mtx * scale;
    let ty = mty * scale;

    match &item.payload {
        DisplayPayload::Scrollbar(bar) => {
            if (sx - sy).abs() > 1e-4 {
                ops.push(PlannedOpKind::VelloOnly {
                    item_idx: Some(idx),
                    bounds: fallback_bounds,
                });
                return;
            }
            let (thumb_rgba, track_rgba) = bar
                .colors()
                .unwrap_or((palette.scrollbar_thumb, palette.scrollbar_track));
            let r_phys = 3.0 * sx;
            let make_bar = |r: Rect, rgba: [u8; 4]| -> Option<QuadInstance> {
                if rgba[3] == 0 || r.width <= 0.0 || r.height <= 0.0 {
                    return None;
                }
                let x0 = r.x * sx + tx;
                let y0 = r.y * sy + ty;
                let x1 = r.right() * sx + tx;
                let y1 = r.bottom() * sy + ty;
                let clamped_r = r_phys.min(0.5 * (x1 - x0)).min(0.5 * (y1 - y0)).max(0.0);
                Some(QuadInstance {
                    bounds: [x0, y0, x1, y1],
                    clip_rect: clip_phys,
                    radii: [clamped_r; 4],
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_f32(rgba),
                    border_or_bg2: [0.0; 4],
                    extra: [0.0; 4],
                })
            };
            let q_track = make_bar(bar.track(), track_rgba);
            let q_thumb = make_bar(bar.thumb(), thumb_rgba);
            let mut bounds = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for q in [q_track, q_thumb].iter().flatten() {
                bounds = union_rect4(bounds, intersect_rect4(q.bounds, clip_phys));
            }
            if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
                ops.push(PlannedOpKind::PureSdf {
                    item_idx: idx,
                    bounds: [0.0; 4],
                    payload: SdfPayload::Scrollbar {
                        quads: [None, None],
                    },
                });
            } else {
                ops.push(PlannedOpKind::PureSdf {
                    item_idx: idx,
                    bounds,
                    payload: SdfPayload::Scrollbar {
                        quads: [q_track, q_thumb],
                    },
                });
            }
        }
        DisplayPayload::Element { element, part } => {
            if matches!(part, ElementPart::ForegroundOnly) {
                ops.push(PlannedOpKind::VelloOnly {
                    item_idx: Some(idx),
                    bounds: fallback_bounds,
                });
                return;
            }
            let Some((payload, backdrop_bounds)) = try_build_element_sdf_backdrop(
                element, sx, sy, tx, ty, clip_phys, palette, pt, item,
            ) else {
                ops.push(PlannedOpKind::VelloOnly {
                    item_idx: Some(idx),
                    bounds: fallback_bounds,
                });
                return;
            };
            let has_fg = matches!(part, ElementPart::Full) && element_has_foreground(element);
            if has_fg {
                ops.push(PlannedOpKind::SplitSdfAndVello {
                    item_idx: idx,
                    backdrop_bounds,
                    foreground_bounds: fallback_bounds,
                    payload,
                });
            } else {
                ops.push(PlannedOpKind::PureSdf {
                    item_idx: idx,
                    bounds: backdrop_bounds,
                    payload,
                });
            }
        }
    }
}

/// 尝试将元素的背景/圆角/边框/外阴影降级为原生 GPU SDF 实例列表；不支持的特性返回 `None` 交由 Vello。
#[allow(clippy::too_many_arguments)]
fn try_build_element_sdf_backdrop(
    element: &PaintElement,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
    palette: RenderPalette,
    pt: &PropertyTrees,
    item: &DisplayItem,
) -> Option<(SdfPayload, [f32; 4])> {
    // 带 `backdrop-filter` 的元素回退到 Vello 路径。
    if pt.effects.get(item.effect_id).has_active_backdrop_filter() {
        return None;
    }

    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let local_rect = KurboRect::new(
        f64::from(element.rect.x),
        f64::from(element.rect.y),
        f64::from(element.rect.right()),
        f64::from(element.rect.bottom()),
    );
    let corners = CornerRadii::resolve(style, visuals, local_rect);
    let phys_radii = circular_phys_radii(corners, sx, sy)?;
    let border_widths = effective_border_widths(element.visual, style, visuals);

    let bx0 = element.rect.x * sx + tx;
    let by0 = element.rect.y * sy + ty;
    let bx1 = element.rect.right() * sx + tx;
    let by1 = element.rect.bottom() * sy + ty;
    let border_bounds = [bx0, by0, bx1, by1];

    // 1. 解析外阴影（拒绝 `inset` 阴影及非等径模糊阴影）。
    let mut shadows = Vec::new();
    let mut overall_bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let uniform_scale = (sx - sy).abs() < 1e-4;

    if let Some(layers) = visuals.and_then(|v| v.box_shadows.as_deref()) {
        for layer in layers.iter().rev() {
            if layer.inset {
                return None;
            }
            let ox = f64::from(layer.offset_x.to_f32_px());
            let oy = f64::from(layer.offset_y.to_f32_px());
            let blur = layer.blur_radius.to_f32_px().max(0.0);
            let spread = f64::from(layer.spread_radius.to_f32_px());
            let rgba = layer.color.0;
            push_outer_shadow_instance(
                local_rect,
                corners,
                border_bounds,
                phys_radii,
                ox,
                oy,
                blur,
                spread,
                rgba,
                sx,
                sy,
                tx,
                ty,
                uniform_scale,
                clip_phys,
                &mut shadows,
                &mut overall_bounds,
            )?;
        }
    } else if let Some(sh) = style.shadow() {
        push_outer_shadow_instance(
            local_rect,
            corners,
            border_bounds,
            phys_radii,
            f64::from(sh.offset_x()),
            f64::from(sh.offset_y()),
            sh.blur().max(0.0),
            f64::from(sh.spread()),
            sh.color(),
            sx,
            sy,
            tx,
            ty,
            uniform_scale,
            clip_phys,
            &mut shadows,
            &mut overall_bounds,
        )?;
    }

    // 2. 校验并提取边框参数（仅接受纯 `Solid` 统一色边框；圆角边框还要求四边等宽，防止内角变椭圆）。
    let has_any_border = border_widths.iter().any(|&w| w > 0.0);
    let mut border_rgba = [0_u8; 4];
    let mut phys_bw = [0.0_f32; 4];
    if has_any_border {
        let styles: [BorderStyleVal; 4] = visuals
            .and_then(|v| v.border_styles)
            .unwrap_or([BorderStyleVal::Solid; 4]);
        let colors: [[u8; 4]; 4] = match visuals.and_then(|v| v.border_colors) {
            Some(per_side) => [
                per_side[0].map_or(palette.border, resolve_color),
                per_side[1].map_or(palette.border, resolve_color),
                per_side[2].map_or(palette.border, resolve_color),
                per_side[3].map_or(palette.border, resolve_color),
            ],
            None => {
                let c = style.border_color().map_or(palette.border, resolve_color);
                [c; 4]
            }
        };
        let mut active_color: Option<[u8; 4]> = None;
        for side in 0..4 {
            if border_widths[side] <= 0.0 || styles[side].suppresses_border_width() {
                continue;
            }
            if !matches!(styles[side], BorderStyleVal::Solid | BorderStyleVal::Auto) {
                return None;
            }
            if let Some(prev) = active_color {
                if prev != colors[side] {
                    return None;
                }
            } else {
                active_color = Some(colors[side]);
            }
        }
        if let Some(c) = active_color
            && c[3] > 0
        {
            phys_bw = [
                border_widths[0] * sy,
                border_widths[1] * sx,
                border_widths[2] * sy,
                border_widths[3] * sx,
            ];
            let has_radius = phys_radii.iter().any(|&r| r > 0.0);
            if has_radius {
                let w0 = phys_bw[0];
                if (phys_bw[1] - w0).abs() > 1e-4
                    || (phys_bw[2] - w0).abs() > 1e-4
                    || (phys_bw[3] - w0).abs() > 1e-4
                {
                    return None;
                }
            }
            border_rgba = c;
        }
    }

    // 3. 解析背景底色与可选单层 2-stop sRGB 线性渐变。
    let layers = visuals.and_then(|v| v.bg_layers.as_deref());
    let images = layers
        .and_then(|l| l.images.as_deref())
        .filter(|s| !s.is_empty());
    let clip_slice = layers
        .and_then(|l| l.clips.as_deref())
        .filter(|s| !s.is_empty());
    let fallback_clip = visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip);
    let bottom_idx = images.map_or(0, |imgs| imgs.len().saturating_sub(1));
    let bottom_clip = clip_slice
        .map(|s| s[bottom_idx % s.len()])
        .unwrap_or(fallback_clip);
    if !matches!(
        bottom_clip,
        BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox | BackgroundBoxVal::ContentBox
    ) {
        return None;
    }
    if visuals.is_some_and(|v| v.bg_blend_mode != BlendModeVal::Normal) {
        return None;
    }
    if layers
        .and_then(|l| l.blend_modes.as_deref())
        .is_some_and(|m| m.iter().any(|&b| b != BlendModeVal::Normal))
    {
        return None;
    }

    let bg_rgba = style.background().map(resolve_color).filter(|c| c[3] > 0);
    let mut quads = Vec::new();

    if let Some(imgs) = images {
        // 多图层或非简单 2-stop sRGB 线性渐变回退 Vello。
        if imgs.len() != 1 {
            return None;
        }
        let grad_quad = try_build_linear_gradient_quad(
            &imgs[0],
            layers,
            visuals,
            local_rect,
            border_widths,
            element.padding,
            corners,
            sx,
            sy,
            tx,
            ty,
            clip_phys,
        )?;

        if let Some(bg) = bg_rgba {
            let (bg_r, bg_c) = resolve_bg_box(
                local_rect,
                border_widths,
                element.padding,
                corners,
                bottom_clip,
            );
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let bg_phys_r = circular_phys_radii(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                quads.push(QuadInstance {
                    bounds: b,
                    clip_rect: clip_phys,
                    radii: bg_phys_r,
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_f32(bg),
                    border_or_bg2: [0.0; 4],
                    extra: [0.0; 4],
                });
                overall_bounds = union_rect4(overall_bounds, intersect_rect4(b, clip_phys));
            }
        }
        overall_bounds = union_rect4(overall_bounds, intersect_rect4(grad_quad.bounds, clip_phys));
        quads.push(grad_quad);
        if border_rgba[3] > 0
            && border_bounds[2] > border_bounds[0]
            && border_bounds[3] > border_bounds[1]
        {
            quads.push(QuadInstance {
                bounds: border_bounds,
                clip_rect: clip_phys,
                radii: phys_radii,
                border_widths: phys_bw,
                bg_color: [0.0; 4],
                border_or_bg2: rgba_to_f32(border_rgba),
                extra: [0.0; 4],
            });
            overall_bounds = union_rect4(overall_bounds, intersect_rect4(border_bounds, clip_phys));
        }
    } else {
        // 无渐变纯色背景 + 实线边框合并快路径：单实例完成背景与边框绘制。
        if let Some(bg) = bg_rgba
            && bottom_clip == BackgroundBoxVal::ContentBox
        {
            let (bg_r, bg_c) = resolve_bg_box(
                local_rect,
                border_widths,
                element.padding,
                corners,
                BackgroundBoxVal::ContentBox,
            );
            if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                let bg_phys_r = circular_phys_radii(bg_c, sx, sy)?;
                let b = [
                    (bg_r.x0 as f32) * sx + tx,
                    (bg_r.y0 as f32) * sy + ty,
                    (bg_r.x1 as f32) * sx + tx,
                    (bg_r.y1 as f32) * sy + ty,
                ];
                quads.push(QuadInstance {
                    bounds: b,
                    clip_rect: clip_phys,
                    radii: bg_phys_r,
                    border_widths: [0.0; 4],
                    bg_color: rgba_to_f32(bg),
                    border_or_bg2: [0.0; 4],
                    extra: [0.0; 4],
                });
                overall_bounds = union_rect4(overall_bounds, intersect_rect4(b, clip_phys));
            }
            if border_rgba[3] > 0
                && border_bounds[2] > border_bounds[0]
                && border_bounds[3] > border_bounds[1]
            {
                quads.push(QuadInstance {
                    bounds: border_bounds,
                    clip_rect: clip_phys,
                    radii: phys_radii,
                    border_widths: phys_bw,
                    bg_color: [0.0; 4],
                    border_or_bg2: rgba_to_f32(border_rgba),
                    extra: [0.0; 4],
                });
                overall_bounds =
                    union_rect4(overall_bounds, intersect_rect4(border_bounds, clip_phys));
            }
        } else if (bg_rgba.is_some() || border_rgba[3] > 0)
            && border_bounds[2] > border_bounds[0]
            && border_bounds[3] > border_bounds[1]
        {
            let mode = if bottom_clip == BackgroundBoxVal::PaddingBox {
                1.0_f32
            } else {
                0.0_f32
            };
            // 无边框且 `PaddingBox` 背景时改用独立 `padding_box` 尺寸与圆角（因为着色器只有在 `has_border` 时才切分内盒）。
            if border_rgba[3] == 0 && bottom_clip == BackgroundBoxVal::PaddingBox {
                let (bg_r, bg_c) = resolve_bg_box(
                    local_rect,
                    border_widths,
                    element.padding,
                    corners,
                    BackgroundBoxVal::PaddingBox,
                );
                if bg_r.width() > 0.0 && bg_r.height() > 0.0 {
                    let bg_phys_r = circular_phys_radii(bg_c, sx, sy)?;
                    let b = [
                        (bg_r.x0 as f32) * sx + tx,
                        (bg_r.y0 as f32) * sy + ty,
                        (bg_r.x1 as f32) * sx + tx,
                        (bg_r.y1 as f32) * sy + ty,
                    ];
                    quads.push(QuadInstance {
                        bounds: b,
                        clip_rect: clip_phys,
                        radii: bg_phys_r,
                        border_widths: [0.0; 4],
                        bg_color: rgba_to_f32(bg_rgba.expect("bg present")),
                        border_or_bg2: [0.0; 4],
                        extra: [0.0; 4],
                    });
                    overall_bounds = union_rect4(overall_bounds, intersect_rect4(b, clip_phys));
                }
            } else {
                quads.push(QuadInstance {
                    bounds: border_bounds,
                    clip_rect: clip_phys,
                    radii: phys_radii,
                    border_widths: if border_rgba[3] > 0 {
                        phys_bw
                    } else {
                        [0.0; 4]
                    },
                    bg_color: bg_rgba.map_or([0.0; 4], rgba_to_f32),
                    border_or_bg2: rgba_to_f32(border_rgba),
                    extra: [mode, 0.0, 0.0, 0.0],
                });
                overall_bounds =
                    union_rect4(overall_bounds, intersect_rect4(border_bounds, clip_phys));
            }
        }
    }

    if overall_bounds[2] <= overall_bounds[0] || overall_bounds[3] <= overall_bounds[1] {
        overall_bounds = [0.0; 4];
    }
    Some((SdfPayload::Element { shadows, quads }, overall_bounds))
}

#[allow(clippy::too_many_arguments)]
fn push_outer_shadow_instance(
    local_rect: KurboRect,
    corners: CornerRadii,
    border_bounds: [f32; 4],
    cutout_radii: [f32; 4],
    ox: f64,
    oy: f64,
    blur: f32,
    spread: f64,
    rgba: [u8; 4],
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    uniform_scale: bool,
    clip_phys: [f32; 4],
    shadows: &mut Vec<ShadowInstance>,
    overall_bounds: &mut [f32; 4],
) -> Option<()> {
    if ox == 0.0 && oy == 0.0 && spread == 0.0 && blur == 0.0 {
        return Some(());
    }
    if rgba[3] == 0 {
        return Some(());
    }
    let shadow_rect = KurboRect::new(
        local_rect.x0 + ox - spread,
        local_rect.y0 + oy - spread,
        local_rect.x1 + ox + spread,
        local_rect.y1 + oy + spread,
    );
    if shadow_rect.width() <= 0.0 || shadow_rect.height() <= 0.0 {
        return Some(());
    }
    let shadow_corners = corners
        .adjust_for_shadow(spread)
        .clamp_overlap(shadow_rect.width(), shadow_rect.height());
    let uniform_r = shadow_corners.uniform_circular()?;
    if blur > 0.0 && !uniform_scale {
        return None;
    }
    let phys_r = if uniform_r > 0.0 {
        if !uniform_scale {
            return None;
        }
        (uniform_r as f32) * sx
    } else {
        0.0
    };
    let sigma_phys = (blur * 0.5) * sx;
    let pad_px = if sigma_phys > 0.0 {
        (sigma_phys * 3.5).ceil() + 2.0
    } else {
        1.0
    };
    let sb = [
        (shadow_rect.x0 as f32) * sx + tx,
        (shadow_rect.y0 as f32) * sy + ty,
        (shadow_rect.x1 as f32) * sx + tx,
        (shadow_rect.y1 as f32) * sy + ty,
    ];
    let padded = [
        sb[0] - pad_px,
        sb[1] - pad_px,
        sb[2] + pad_px,
        sb[3] + pad_px,
    ];
    *overall_bounds = union_rect4(*overall_bounds, intersect_rect4(padded, clip_phys));
    shadows.push(ShadowInstance {
        shadow_bounds: sb,
        clip_rect: clip_phys,
        cutout_bounds: border_bounds,
        cutout_radii,
        color: rgba_to_f32(rgba),
        params: [phys_r, sigma_phys, pad_px, 0.0],
    });
    Some(())
}

#[allow(clippy::too_many_arguments)]
fn try_build_linear_gradient_quad(
    image: &BackgroundImageLayer,
    layers: Option<&zenui_style::cascade::BackgroundLayers>,
    visuals: Option<&crate::scene::PaintVisuals>,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
) -> Option<QuadInstance> {
    let BackgroundImageLayer::LinearGradient {
        repeating: false,
        direction,
        interpolation,
        stops,
    } = image
    else {
        return None;
    };
    if !matches!(
        interpolation.color_space,
        GradientColorSpace::Default | GradientColorSpace::Srgb
    ) {
        return None;
    }
    if stops.len() != 2 {
        return None;
    }
    let (
        GradientStopItem::ColorStop {
            color: GradientStopColor::Srgb(c0),
            position: p0_opt,
        },
        GradientStopItem::ColorStop {
            color: GradientStopColor::Srgb(c1),
            position: p1_opt,
        },
    ) = (stops[0], stops[1])
    else {
        return None;
    };

    let origin_kind = layers
        .and_then(|l| l.origins.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| visuals.map_or(BackgroundBoxVal::PaddingBox, |v| v.bg_origin));
    let clip_kind = layers
        .and_then(|l| l.clips.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip));
    if !matches!(
        clip_kind,
        BackgroundBoxVal::BorderBox | BackgroundBoxVal::PaddingBox | BackgroundBoxVal::ContentBox
    ) {
        return None;
    }
    let size_spec = layers
        .and_then(|l| l.sizes.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_default();
    let is_full_size = matches!(
        size_spec,
        BackgroundSizeLayer::Cover
            | BackgroundSizeLayer::Contain
            | BackgroundSizeLayer::Explicit(
                LengthPercentageOrAuto::Auto,
                LengthPercentageOrAuto::Auto
            )
    );
    if !is_full_size {
        return None;
    }
    let pos_x = layers
        .and_then(|l| l.positions_x.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
                v.bg_pos_x
            })
        });
    let pos_y = layers
        .and_then(|l| l.positions_y.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentage::Percent(FixedPercent::ZERO), |v| {
                v.bg_pos_y
            })
        });
    if pos_x.resolve_px_f64(100.0).abs() > 1e-6 || pos_y.resolve_px_f64(100.0).abs() > 1e-6 {
        return None;
    }
    let repeat = layers
        .and_then(|l| l.repeats.as_deref())
        .and_then(|s| s.first().copied())
        .unwrap_or_else(|| {
            BackgroundRepeatLayer::from_scalar(
                visuals.map_or(zenui_style::cascade::BackgroundRepeatVal::Repeat, |v| {
                    v.bg_repeat
                }),
            )
        });
    if matches!(
        repeat.x,
        BackgroundRepeatAxis::Space | BackgroundRepeatAxis::Round
    ) || matches!(
        repeat.y,
        BackgroundRepeatAxis::Space | BackgroundRepeatAxis::Round
    ) {
        return None;
    }

    let (origin_rect, _) = resolve_bg_box(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        origin_kind,
    );
    let (clip_box, clip_corners) = resolve_bg_box(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        clip_kind,
    );
    // 仅当 `origin_rect == clip_box` 时免平铺直绘（如无边框元素，或 `background-origin == background-clip`）。
    if (origin_rect.x0 - clip_box.x0).abs() > 1e-4
        || (origin_rect.y0 - clip_box.y0).abs() > 1e-4
        || (origin_rect.x1 - clip_box.x1).abs() > 1e-4
        || (origin_rect.y1 - clip_box.y1).abs() > 1e-4
    {
        return None;
    }
    let w = origin_rect.width();
    let h = origin_rect.height();
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (dx, dy) = resolve_linear_dir_local(*direction, w, h);
    let is_axis_aligned = dx == 0.0 || dy == 0.0;
    if !is_axis_aligned && (sx - sy).abs() > 1e-4 {
        return None;
    }

    let axis_len = w * dx.abs() + h * dy.abs();
    if !axis_len.is_finite() || axis_len <= 1e-4 {
        return None;
    }
    let t0 = match p0_opt {
        None => 0.0,
        Some(GradientStopPos::Length(lp)) => lp.resolve_px_f64(axis_len),
        _ => return None,
    };
    let t1 = match p1_opt {
        None => axis_len,
        Some(GradientStopPos::Length(lp)) => lp.resolve_px_f64(axis_len),
        _ => return None,
    };
    // 硬色标（`t1 <= t0`）或极窄跨度回落 Vello 精确抗锯齿路径。
    if !t0.is_finite() || !t1.is_finite() || (t1 - t0) <= 1.0 {
        return None;
    }

    let cx = 0.5 * (origin_rect.x0 + origin_rect.x1);
    let cy = 0.5 * (origin_rect.y0 + origin_rect.y1);
    let start_x = cx - dx * 0.5 * axis_len;
    let start_y = cy - dy * 0.5 * axis_len;

    let p0x = (start_x + dx * t0) * f64::from(sx) + f64::from(tx);
    let p0y = (start_y + dy * t0) * f64::from(sy) + f64::from(ty);
    let p1x = (start_x + dx * t1) * f64::from(sx) + f64::from(tx);
    let p1y = (start_y + dy * t1) * f64::from(sy) + f64::from(ty);
    let vx = p1x - p0x;
    let vy = p1y - p0y;
    let len2 = vx * vx + vy * vy;
    if !len2.is_finite() || len2 <= 1.0 {
        return None;
    }
    let gx = vx / len2;
    let gy = vy / len2;
    let s0 = p0x * gx + p0y * gy;

    let grad_radii = circular_phys_radii(clip_corners, sx, sy)?;
    let bounds = [
        (clip_box.x0 as f32) * sx + tx,
        (clip_box.y0 as f32) * sy + ty,
        (clip_box.x1 as f32) * sx + tx,
        (clip_box.y1 as f32) * sy + ty,
    ];
    Some(QuadInstance {
        bounds,
        clip_rect: clip_phys,
        radii: grad_radii,
        border_widths: [0.0; 4],
        bg_color: rgba_to_f32(c0.0),
        border_or_bg2: rgba_to_f32(c1.0),
        extra: [2.0, gx as f32, gy as f32, s0 as f32],
    })
}

fn resolve_linear_dir_local(direction: LinearGradientDirection, w: f64, h: f64) -> (f64, f64) {
    let norm = |x: f64, y: f64| {
        let l = x.hypot(y);
        if l > 0.0 { (x / l, y / l) } else { (0.0, 1.0) }
    };
    match direction {
        LinearGradientDirection::Angle(deg) => {
            let d = deg.to_f64_deg().rem_euclid(360.0);
            if d == 0.0 {
                (0.0, -1.0)
            } else if d == 90.0 {
                (1.0, 0.0)
            } else if d == 180.0 {
                (0.0, 1.0)
            } else if d == 270.0 {
                (-1.0, 0.0)
            } else {
                let rad = d.to_radians();
                (rad.sin(), -rad.cos())
            }
        }
        LinearGradientDirection::ToTop => (0.0, -1.0),
        LinearGradientDirection::ToBottom => (0.0, 1.0),
        LinearGradientDirection::ToLeft => (-1.0, 0.0),
        LinearGradientDirection::ToRight => (1.0, 0.0),
        LinearGradientDirection::ToTopRight => norm(h, -w),
        LinearGradientDirection::ToTopLeft => norm(-h, -w),
        LinearGradientDirection::ToBottomRight => norm(h, w),
        LinearGradientDirection::ToBottomLeft => norm(-h, w),
    }
}

fn element_has_foreground(element: &PaintElement) -> bool {
    // 刻意不依赖瞬时 `caret_visible` 闪烁态，确保光标闪烁绝不改变元素或邻近条目的管线归属。
    if element.checkbox_native_indicator
        || element.icon.is_some()
        || element.image.is_some()
        || !element.text.is_empty()
        || !element.decorations.is_empty()
        || !element.propagated_decorations.is_empty()
        || element.caret.is_some()
    {
        return true;
    }
    let visuals = element.paint_visuals.as_deref();
    if element.is_placeholder_text
        && visuals
            .and_then(|v| v.placeholder_visual.as_ref())
            .and_then(|p| p.background_color.as_ref())
            .is_some()
    {
        return true;
    }
    has_active_outline(element.resolved, visuals)
}

fn has_active_outline(style: ResolvedStyle, visuals: Option<&crate::scene::PaintVisuals>) -> bool {
    let width = style.outline_width();
    let outline_style = visuals.map_or(BorderStyleVal::Solid, |v| v.outline_style);
    width > 0.0 && !outline_style.suppresses_border_width()
}

fn circular_phys_radii(corners: CornerRadii, sx: f32, sy: f32) -> Option<[f32; 4]> {
    let check = |(rx, ry): (f64, f64)| -> Option<f32> {
        let px = (rx as f32) * sx;
        let py = (ry as f32) * sy;
        if (px - py).abs() <= 1e-3 {
            Some(px.max(0.0))
        } else {
            None
        }
    };
    Some([
        check(corners.tl)?,
        check(corners.tr)?,
        check(corners.br)?,
        check(corners.bl)?,
    ])
}

fn clip_chain_is_pure_axis_rect(
    clips: &ClipTree,
    transforms: &TransformTree,
    clip_id: ClipId,
    cache: &mut HashMap<u32, bool>,
) -> bool {
    if clip_id == ClipId::ROOT {
        return true;
    }
    if let Some(&cached) = cache.get(&clip_id.0) {
        return cached;
    }
    let node = clips.get(clip_id);
    let own_ok = !node.is_clip_path
        && match &node.shape {
            ClipShape::Rect(_) => true,
            ClipShape::RoundedRect { radii, .. } => radii.is_zero(),
            ClipShape::ClipPath(_) => false,
        }
        && {
            let [_, b, c, _, _, _] = transforms
                .world_with_offset(node.transform_id, node.local_offset)
                .components();
            b.abs() < 1e-5 && c.abs() < 1e-5
        };
    let ok = own_ok
        && node
            .parent
            .is_none_or(|p| clip_chain_is_pure_axis_rect(clips, transforms, p, cache));
    cache.insert(clip_id.0, ok);
    ok
}

#[inline]
fn rgba_to_f32(rgba: [u8; 4]) -> [f32; 4] {
    [
        f32::from(rgba[0]) / 255.0,
        f32::from(rgba[1]) / 255.0,
        f32::from(rgba[2]) / 255.0,
        f32::from(rgba[3]) / 255.0,
    ]
}

#[inline]
fn scale_rect_to_phys(r: Rect, scale: f32, vp: [f32; 4]) -> [f32; 4] {
    intersect_rect4(
        [
            r.x * scale,
            r.y * scale,
            r.right() * scale,
            r.bottom() * scale,
        ],
        vp,
    )
}

#[inline]
fn intersect_rect4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

#[inline]
fn union_rect4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    if b[2] <= b[0] || b[3] <= b[1] {
        return a;
    }
    if a[2] <= a[0] || a[3] <= a[1] {
        return b;
    }
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::sdf_pipeline::SdfDrawRun;
    use super::*;

    #[test]
    fn exact_rect_mask_avoids_coarse_tile_false_positives_and_catches_real_overlap() {
        let mut mask = ExactRectMask::default();
        let inv_w = 64.0 / 640.0;
        let inv_h = 64.0 / 640.0;
        mask.mark([100.0, 100.0, 140.0, 140.0], inv_w, inv_h);

        assert!(mask.intersects([139.0, 139.0, 180.0, 180.0], inv_w, inv_h));
        // 4px 间隙同属粗瓦片行但实际不相交，精确求交不得误报。
        assert!(!mask.intersects([100.0, 144.0, 140.0, 180.0], inv_w, inv_h));
        assert!(!mask.intersects([200.0, 200.0, 260.0, 260.0], inv_w, inv_h));
        assert!(!mask.intersects([10.0, 10.0, 40.0, 40.0], inv_w, inv_h));
    }

    #[test]
    fn sdf_batch_buffers_coalesce_adjacent_runs_and_preserve_interleaved_z_order() {
        let mut buf = SdfBatchBuffers::default();
        let q = QuadInstance {
            bounds: [0.0, 0.0, 10.0, 10.0],
            clip_rect: [0.0, 0.0, 100.0, 100.0],
            radii: [0.0; 4],
            border_widths: [0.0; 4],
            bg_color: [1.0; 4],
            border_or_bg2: [0.0; 4],
            extra: [0.0; 4],
        };
        let s = ShadowInstance {
            shadow_bounds: [0.0, 0.0, 10.0, 10.0],
            clip_rect: [0.0, 0.0, 100.0, 100.0],
            cutout_bounds: [0.0, 0.0, 10.0, 10.0],
            cutout_radii: [0.0; 4],
            color: [0.0, 0.0, 0.0, 0.5],
            params: [0.0, 4.0, 16.0, 0.0],
        };
        buf.push_quad(false, q);
        buf.push_quad(false, q);
        buf.push_shadow(false, s);
        buf.push_quad(false, q);
        buf.push_quad(true, q);

        assert_eq!(buf.total_quads(), 4);
        assert_eq!(buf.total_shadows(), 1);
        assert_eq!(
            buf.pre_runs,
            vec![
                SdfDrawRun::Quads(0..2),
                SdfDrawRun::Shadows(0..1),
                SdfDrawRun::Quads(2..3),
            ]
        );
        assert_eq!(buf.post_runs, vec![SdfDrawRun::Quads(3..4)]);
    }
}
