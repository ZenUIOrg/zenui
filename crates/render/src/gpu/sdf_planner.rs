//! 混合 GPU-Native SDF 与 `vello_gpu` 三阶段（`Pre-SDF -> Single Vello -> Post-SDF`）规划器。
//!
//! 关键不变量：
//! 1. 使用 `ExactRectMask`（`64×64` 栈分配屏幕瓦片位图快速负过滤 + 16 水平分带精确 AABB 检测）执行
//!    零伪碰撞的 2D 重叠判定，严格保持 CSS 2.2 Appendix E 绘制顺序：任何两项只要屏幕保守包围盒相交，
//!    其在三阶段中的相对先后顺序与展示列表完全一致；
//! 2. 全帧与 `PersistentTarget` 局部编码共享同一份展示列表级分类逻辑（局部编码仅筛选
//!    `PartialEncodePlan::included_items` 发射 GPU 实例），保证全帧与局部编码对每个像素的管线
//!    归属 100% 一致，杜绝 1 LSB 差分漂移；
//! 3. 不满足轴对齐正缩放、纯矩形裁剪、非隔离效果组或简单 SDF 几何条件的条目无缝退回 `vello_gpu`。

use std::collections::HashMap;
use std::ops::Range;

use zenui_style::cascade::BorderStyleVal;

use crate::layout::geometry::Rect;
use crate::paint::{
    CornerRadii, PaintFrame, PartialEncodePlan, ResolvedFilterSlot, SCROLLBAR_RADIUS,
};
use crate::scene::{
    ClipId, ClipShape, ClipTree, DisplayPayload, EffectId, ElementPart, PaintElement,
    ResolvedStyle, TransformTree,
};

use super::RenderPalette;
use super::sdf_backdrop::try_build_element_sdf_backdrop;
use super::sdf_pipeline::{QuadInstance, SdfBatchBuffers, ShadowInstance};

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
    fn clear(&mut self) {
        self.tiles = [0_u64; 64];
        for band in &mut self.bands {
            band.clear();
        }
    }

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

/// 单个可走 SDF 原生管线的元素/滚动条载荷（切片索引指向复用暂存缓冲，零逐元素堆分配）。
pub(super) enum SdfPayload {
    Element {
        shadows: Range<usize>,
        quads: Range<usize>,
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
        /// 离屏槽位在当前绘制（全帧或局部编码）中是否真实待贴回；为 `false` 时仅充当 Z-order 遮挡体。
        active: bool,
        bounds: [f32; 4],
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpPhase {
    PreSdf,
    Vello,
    PostSdf,
}

/// 跨帧复用的混合规划暂存缓冲，彻底消除逐帧逐元素 `Vec`/`HashMap` 与 `ExactRectMask` 堆分配。
#[derive(Default)]
pub(super) struct SdfPlannerScratch {
    shadows_arena: Vec<ShadowInstance>,
    quads_arena: Vec<QuadInstance>,
    ops: Vec<PlannedOpKind>,
    phases: Vec<OpPhase>,
    blocked_pre: ExactRectMask,
    blocked_post: ExactRectMask,
    clip_rect_cache: Vec<u8>,
    child_spans: Vec<Vec<u32>>,
    pub(super) vello_actions: Vec<HybridVelloAction>,
}

/// 混合规划输出：纯 SDF 短路精准操作计数与本帧是否需要启动 `vello_gpu` 渲染（每条目动作表写入 `scratch.vello_actions`）。
#[derive(Clone, Copy, Debug)]
pub(super) struct HybridPlan {
    pub(super) any_vello_work: bool,
    pub(super) pure_sdf_ops_count: u64,
}

/// 规划整帧或局部编码的 `Pre-SDF -> Single Vello -> Post-SDF` 三阶段绘制方案并填充 `batches` 与 `scratch.vello_actions`。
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
    scratch: &mut SdfPlannerScratch,
    batches: &mut SdfBatchBuffers,
) -> Option<HybridPlan> {
    batches.clear();
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    if dl.effect_spans.is_empty() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    // 根级存在未隔离 `mix-blend-mode` 或存在活跃 `backdrop-filter` 时直接走纯 Vello：
    // 全帧 `backdrop-filter` 走 `backdrop_graph`（纯 Vello），局部编码绕过远处 `backdrop-filter` 时
    // 同样须保持纯 Vello 管线归属一致，杜绝全帧与局部编码间的 1 LSB 漂移。
    if pt.effects.get(EffectId::ROOT).subtree_has_blend
        || super::filter_graph::frame_has_active_backdrops(frame)
    {
        return None;
    }

    let phys_w = f32::from(viewport_phys.0.max(1));
    let phys_h = f32::from(viewport_phys.1.max(1));
    let vp_rect = [0.0_f32, 0.0, phys_w, phys_h];
    let inv_w = 64.0 / phys_w;
    let inv_h = 64.0 / phys_h;

    let filter_tree = if super::filter_graph::frame_has_active_filters(frame) {
        Some(super::filter_graph::build_span_tree_and_bounds(frame))
    } else {
        let span_count = dl.effect_spans.len();
        if scratch.child_spans.len() < span_count {
            scratch.child_spans.resize_with(span_count, Vec::new);
        }
        for v in &mut scratch.child_spans[..span_count] {
            v.clear();
        }
        for (idx, span) in dl.effect_spans.iter().enumerate() {
            if let Some(parent) = span.parent_span {
                scratch.child_spans[parent as usize].push(idx as u32);
            }
        }
        None
    };
    let (child_spans_slice, span_output_bounds): (&[Vec<u32>], Option<&[Rect]>) = match &filter_tree
    {
        Some(tree) => (&tree.child_spans, Some(tree.span_output_bounds.as_slice())),
        None => (&scratch.child_spans[..dl.effect_spans.len()], None),
    };

    // 预缓存每个 `ClipId` 的祖先链是否全为轴对齐矩形（O(clips) 致密数组，零哈希零分配）。
    scratch.clip_rect_cache.clear();
    scratch.clip_rect_cache.resize(pt.clips.len(), 0);
    scratch.shadows_arena.clear();
    scratch.quads_arena.clear();
    scratch.ops.clear();
    let mut pure_sdf_ops_count = 0_u64;
    collect_ops_in_span(
        0,
        false,
        frame,
        child_spans_slice,
        span_output_bounds,
        partial,
        scale,
        palette,
        vp_rect,
        resolved_filters,
        &mut scratch.clip_rect_cache,
        &mut scratch.shadows_arena,
        &mut scratch.quads_arena,
        &mut scratch.ops,
        &mut pure_sdf_ops_count,
    );

    // Phase 1（前向扫描）：贪心将不被任何先前 Vello/非-Pre 条目遮挡的 SDF 图元推入 Pre-SDF。
    scratch.phases.clear();
    scratch.phases.resize(scratch.ops.len(), OpPhase::Vello);
    scratch.blocked_pre.clear();
    for (i, op) in scratch.ops.iter().enumerate() {
        match op {
            PlannedOpKind::PureSdf { bounds, .. } => {
                if !scratch.blocked_pre.intersects(*bounds, inv_w, inv_h) {
                    scratch.phases[i] = OpPhase::PreSdf;
                } else {
                    scratch.phases[i] = OpPhase::Vello;
                    scratch.blocked_pre.mark(*bounds, inv_w, inv_h);
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                backdrop_bounds,
                foreground_bounds,
                ..
            } => {
                if !scratch
                    .blocked_pre
                    .intersects(*backdrop_bounds, inv_w, inv_h)
                {
                    scratch.phases[i] = OpPhase::PreSdf;
                    scratch.blocked_pre.mark(*foreground_bounds, inv_w, inv_h);
                } else {
                    scratch.phases[i] = OpPhase::Vello;
                    scratch.blocked_pre.mark(*backdrop_bounds, inv_w, inv_h);
                    scratch.blocked_pre.mark(*foreground_bounds, inv_w, inv_h);
                }
            }
            PlannedOpKind::VelloOnly { bounds, .. } => {
                scratch.phases[i] = OpPhase::Vello;
                scratch.blocked_pre.mark(*bounds, inv_w, inv_h);
            }
        }
    }

    // Phase 2（后向扫描）：将未被任何后续 Vello 条目遮挡的剩余纯 SDF 条目（如顶层滚动条/卡片）推入 Post-SDF。
    scratch.blocked_post.clear();
    for (i, op) in scratch.ops.iter().enumerate().rev() {
        match op {
            PlannedOpKind::PureSdf { bounds, .. } => {
                if scratch.phases[i] == OpPhase::PreSdf {
                    continue;
                }
                if !scratch.blocked_post.intersects(*bounds, inv_w, inv_h) {
                    scratch.phases[i] = OpPhase::PostSdf;
                } else {
                    scratch.blocked_post.mark(*bounds, inv_w, inv_h);
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                backdrop_bounds,
                foreground_bounds,
                ..
            } => {
                if scratch.phases[i] != OpPhase::PreSdf {
                    scratch.blocked_post.mark(*backdrop_bounds, inv_w, inv_h);
                }
                scratch.blocked_post.mark(*foreground_bounds, inv_w, inv_h);
            }
            PlannedOpKind::VelloOnly { bounds, .. } => {
                scratch.blocked_post.mark(*bounds, inv_w, inv_h);
            }
        }
    }

    // Phase 3：生成与全帧/局部编码完全一致的 `vello_actions`，先集中发射全部 Pre-SDF 再集中发射
    // 全部 Post-SDF，确保两阶段在共用实例缓冲中的索引各自连续、不互相拆断合批绘制段。
    scratch.vello_actions.clear();
    scratch
        .vello_actions
        .resize(dl.items.len(), HybridVelloAction::Full);
    let mut any_vello_work = false;
    let item_selected = |idx: u32| -> bool {
        match partial {
            Some(plan) => !plan.items_in_range(idx, idx + 1).is_empty(),
            None => true,
        }
    };

    for (op, &phase) in scratch.ops.iter().zip(scratch.phases.iter()) {
        match op {
            PlannedOpKind::PureSdf {
                item_idx, payload, ..
            } => {
                let selected = item_selected(*item_idx);
                match phase {
                    OpPhase::PreSdf => {
                        scratch.vello_actions[*item_idx as usize] = HybridVelloAction::Skip;
                        if selected {
                            emit_payload(
                                batches,
                                false,
                                payload,
                                &scratch.shadows_arena,
                                &scratch.quads_arena,
                            );
                        }
                    }
                    OpPhase::PostSdf => {
                        scratch.vello_actions[*item_idx as usize] = HybridVelloAction::Skip;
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
                if phase == OpPhase::PreSdf {
                    scratch.vello_actions[*item_idx as usize] = HybridVelloAction::ForegroundOnly;
                    if selected {
                        emit_payload(
                            batches,
                            false,
                            payload,
                            &scratch.shadows_arena,
                            &scratch.quads_arena,
                        );
                        any_vello_work = true;
                    }
                } else if selected {
                    any_vello_work = true;
                }
            }
            PlannedOpKind::VelloOnly {
                item_idx, active, ..
            } => {
                if item_idx.map_or(*active, item_selected) {
                    any_vello_work = true;
                }
            }
        }
    }

    for (op, &phase) in scratch.ops.iter().zip(scratch.phases.iter()) {
        if phase == OpPhase::PostSdf
            && let PlannedOpKind::PureSdf {
                item_idx, payload, ..
            } = op
            && item_selected(*item_idx)
        {
            emit_payload(
                batches,
                true,
                payload,
                &scratch.shadows_arena,
                &scratch.quads_arena,
            );
        }
    }

    Some(HybridPlan {
        any_vello_work,
        pure_sdf_ops_count,
    })
}

fn emit_payload(
    batches: &mut SdfBatchBuffers,
    is_post: bool,
    payload: &SdfPayload,
    shadows_arena: &[ShadowInstance],
    quads_arena: &[QuadInstance],
) {
    match payload {
        SdfPayload::Element { shadows, quads } => {
            for &s in &shadows_arena[shadows.clone()] {
                batches.push_shadow(is_post, s);
            }
            for &q in &quads_arena[quads.clone()] {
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
    span_output_bounds: Option<&[Rect]>,
    partial: Option<&PartialEncodePlan>,
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    clip_rect_cache: &mut [u8],
    shadows_arena: &mut Vec<ShadowInstance>,
    quads_arena: &mut Vec<QuadInstance>,
    ops: &mut Vec<PlannedOpKind>,
    pure_sdf_ops_count: &mut u64,
) {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];
    let eff = pt.effects.get(span.effect_id);
    if eff.is_invisible() || span.item_start >= span.item_end {
        return;
    }
    if eff.needs_offscreen_slot() {
        let clip_node = pt.clips.get(eff.clip_id);
        if !clip_node.is_empty {
            // 无论该离屏滤镜组是否在局部编码 `resolved_filters` 内，均使用全帧/局部完全一致的
            // 未裁切输出包围盒（含 `world_filter_outset` 模糊/阴影外溢，并受祖先裁剪与视口约束）
            // 充当 Vello 遮挡体，确保重叠 SDF 条目的 Pre/Vello/Post 分类零漂移。
            let raw_out = span_output_bounds
                .and_then(|v| v.get(span_idx as usize).copied())
                .map_or(span.world_bounds, |out| {
                    super::filter_graph::union_rect_pub(span.world_bounds, out)
                });
            let clipped_world = super::filter_graph::intersect_rect(raw_out, clip_node.world_aabb);
            let b = if clipped_world.width > 0.0 && clipped_world.height > 0.0 {
                intersect_rect4(
                    [
                        clipped_world.x * scale - 2.0,
                        clipped_world.y * scale - 2.0,
                        clipped_world.right() * scale + 2.0,
                        clipped_world.bottom() * scale + 2.0,
                    ],
                    vp_rect,
                )
            } else {
                [0.0; 4]
            };
            ops.push(PlannedOpKind::VelloOnly {
                item_idx: None,
                active: resolved_filters.contains_key(&span_idx),
                bounds: b,
            });
        }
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
                partial,
                scale,
                palette,
                vp_rect,
                clip_rect_cache,
                shadows_arena,
                quads_arena,
                ops,
                pure_sdf_ops_count,
            );
        }
        collect_ops_in_span(
            child_idx,
            forces_vello,
            frame,
            child_spans,
            span_output_bounds,
            partial,
            scale,
            palette,
            vp_rect,
            resolved_filters,
            clip_rect_cache,
            shadows_arena,
            quads_arena,
            ops,
            pure_sdf_ops_count,
        );
        cursor = child.item_end;
    }
    for idx in cursor..span.item_end {
        classify_display_item(
            idx,
            forces_vello,
            frame,
            partial,
            scale,
            palette,
            vp_rect,
            clip_rect_cache,
            shadows_arena,
            quads_arena,
            ops,
            pure_sdf_ops_count,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_display_item(
    idx: u32,
    forces_vello: bool,
    frame: &PaintFrame,
    partial: Option<&PartialEncodePlan>,
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    clip_rect_cache: &mut [u8],
    shadows_arena: &mut Vec<ShadowInstance>,
    quads_arena: &mut Vec<QuadInstance>,
    ops: &mut Vec<PlannedOpKind>,
    pure_sdf_ops_count: &mut u64,
) {
    if partial.is_none_or(|p| !p.items_in_range(idx, idx + 1).is_empty()) {
        *pure_sdf_ops_count += 1;
    }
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
            active: true,
            bounds: fallback_bounds,
        });
        return;
    }

    if !clip_chain_is_pure_axis_rect(&pt.clips, &pt.transforms, item.clip_id, clip_rect_cache) {
        ops.push(PlannedOpKind::VelloOnly {
            item_idx: Some(idx),
            active: true,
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
            active: true,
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
                    active: true,
                    bounds: fallback_bounds,
                });
                return;
            }
            let (thumb_rgba, track_rgba) = bar
                .colors()
                .unwrap_or((palette.scrollbar_thumb, palette.scrollbar_track));
            let r_phys = SCROLLBAR_RADIUS * sx;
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
                    active: true,
                    bounds: fallback_bounds,
                });
                return;
            }
            let Some((payload, backdrop_bounds)) = try_build_element_sdf_backdrop(
                element,
                sx,
                sy,
                tx,
                ty,
                clip_phys,
                palette,
                pt,
                item,
                shadows_arena,
                quads_arena,
            ) else {
                ops.push(PlannedOpKind::VelloOnly {
                    item_idx: Some(idx),
                    active: true,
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

pub(super) fn circular_phys_radii(corners: CornerRadii, sx: f32, sy: f32) -> Option<[f32; 4]> {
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
    cache: &mut [u8],
) -> bool {
    if clip_id == ClipId::ROOT {
        return true;
    }
    let idx = clip_id.0 as usize;
    if let Some(&cached) = cache.get(idx)
        && cached != 0
    {
        return cached == 2;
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
    if let Some(slot) = cache.get_mut(idx) {
        *slot = if ok { 2 } else { 1 };
    }
    ok
}

#[inline]
pub(super) fn rgba_to_f32(rgba: [u8; 4]) -> [f32; 4] {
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
pub(super) fn intersect_rect4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

#[inline]
pub(super) fn union_rect4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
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
