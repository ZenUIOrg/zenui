//! 视觉层切片不变量（Visual-Slice Invariant）与 `HdrOverlayEligibility` 硬谓词（`#![forbid(unsafe_code)]`）。
//!
//! 严格落实 ADR-0097 跨视觉合成资格边界：
//! - 按绘制序将 `Scene::display_list` 划分为连续切片，每个切片唯一归属一张视觉/表面；
//! - 独立 FP16 HDR DComp 子视觉（如 HDR 视频/3D/画布叶节点）仅在同时满足以下三条硬条件时生效：
//!   1. 无任何带特效祖先（`opacity < 1`、`filter`、`backdrop-filter`、`mask`、`clip-path`、`mix-blend-mode != normal`）；
//!   2. 无后续跨边界 `backdrop-filter`（含展开后的 `world_input_outset` 采样域）或非 `normal` 混合采样域覆盖其包围盒，
//!      且无未做顶层切片/挖洞的后续主目标重叠绘制；
//!   3. 全部祖先裁剪均可由宿主原生轴对齐矩形/均匀圆形圆角裁剪精确表达且几何非空；
//! - 凡任一条件不满足，自动返回 [`HdrOverlayDecision::FallbackToSharedFp16RenderGraph`]，
//!   由宿主导入共享 FP16 Render-Graph 单目标合成；`Scene::display_list` 始终维持命中测试、UIA 与读回的唯一权威。

use std::collections::HashSet;
use std::ops::Range;

use zenui_presentation::NodeId;
use zenui_style::cascade::BlendModeVal;

use crate::layout::geometry::Rect;

use super::compositor::CompositorClip;
use super::incremental::effective_paint_bounds;
use super::property_tree::{ClipId, ClipShape, EffectId, PropertyTrees, TransformId};
use super::{Scene, intersect_rect};

/// 单个待评估独立 FP16 HDR 子视觉候选叶节点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdrOverlayCandidate {
    /// 候选叶节点对应的运行时 `NodeId`。
    pub node_id: NodeId,
    /// 该节点承载的外部表面或 HDR 负载标识（由调用方/宿主关联 `SurfaceLease`）。
    pub surface_tag: u64,
    /// 是否具备宽色域/HDR 内容（非 HDR 内容无需独立 FP16 子视觉）。
    pub is_hdr_content: bool,
}

/// 独立 FP16 HDR 子视觉被拒并回退至共享 FP16 Render-Graph 的精确原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrOverlayRejection {
    /// 节点不在当前可见 `display_list` 中或世界包围盒为空/完全裁出视口。
    NotVisibleOrInvalidBounds,
    /// 内容非 HDR 表面，无需拆出独立 FP16 子视觉。
    NonHdrContent,
    /// 存在带特效祖先（`opacity < 1`、`filter`、`backdrop-filter`、`mask`、`clip-path` 或非 `normal` 混合模式）。
    EffectAncestor,
    /// 存在后续跨边界 `backdrop-filter` 或非 `normal` 混合采样域覆盖候选包围盒。
    SubsequentBackdropOrBlendDomain,
    /// 存在后续重叠主目标绘制且当前宿主未开启顶层切片拆分/挖洞支持。
    InterleavedWithoutSliceSplit,
    /// 祖先裁剪链包含无法由宿主原生表达的非轴对齐/任意路径/凹超椭圆裁剪。
    UnsupportedClipChain,
    /// 候选节点携带非纯平移/正缩放变换（如旋转/斜切/负镜像），需留于主目标合成。
    UnsupportedTransform,
}

/// 单个 HDR 候选节点的资格判定结果。
#[derive(Clone, Debug, PartialEq)]
pub enum HdrOverlayDecision {
    /// 位于所有重叠主目标绘制之上，可直接挂接至顶层独立 FP16 HDR 子视觉并在主交换链中省略。
    EligibleTopSlice {
        /// 在 `Scene::display_list` 中的展示项下标。
        item_index: u32,
        /// 世界逻辑包围盒。
        world_bounds: Rect,
        /// 从外到内可由宿主表达的祖先裁剪链。
        clip_chain: Vec<CompositorClip>,
    },
    /// 与后续主目标绘制在 Z 序交错，但已通过显式视觉层切片拆分保序（`bottom -> HDR overlay -> top`）。
    EligibleInterleavedSliceSplit {
        /// 在 `Scene::display_list` 中的展示项下标。
        item_index: u32,
        /// 世界逻辑包围盒。
        world_bounds: Rect,
        /// 从外到内可由宿主表达的祖先裁剪链。
        clip_chain: Vec<CompositorClip>,
    },
    /// 不满足独立 HDR 子视觉资格，自动回退共享 FP16 Render-Graph 单目标合成。
    FallbackToSharedFp16RenderGraph(HdrOverlayRejection),
}

/// 视觉层切片计划中的单个连续切片（按绘制序自底向上排列）。
#[derive(Clone, Debug, PartialEq)]
pub enum VisualSlice {
    /// 由主 Render-Graph / 主交换链绘制的连续展示项区间（半开区间）。
    MainTarget {
        /// `Scene::display_list.items` 连续区间。
        item_range: Range<usize>,
    },
    /// 独立 FP16 HDR 子视觉切片。
    HdrOverlay {
        /// 候选节点标识。
        node_id: NodeId,
        /// 外部表面/租约标识。
        surface_tag: u64,
        /// 在 `Scene::display_list.items` 中的展示项下标。
        item_index: u32,
        /// 世界逻辑包围盒。
        world_bounds: Rect,
        /// 祖先裁剪链。
        clip_chain: Vec<CompositorClip>,
    },
}

/// 整帧视觉层切片规划结果（只改变绘制所有权，完整 `Scene::display_list` 始终维持唯一权威）。
#[derive(Clone, Debug, PartialEq)]
pub struct VisualSlicePlan {
    /// 按绘制序严格不重叠且覆盖全部可见项的连续切片序列。
    pub slices: Vec<VisualSlice>,
    /// 每个候选节点对应的判定结果（与入参 `candidates` 顺序一致）。
    pub decisions: Vec<(HdrOverlayCandidate, HdrOverlayDecision)>,
    /// 主交换链应省略的 `display_list` 展示项下标（按升序排列）。
    pub omitted_main_items: Vec<u32>,
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.width > 0.0
        && a.height > 0.0
        && b.width > 0.0
        && b.height > 0.0
        && a.x < b.right()
        && b.x < a.right()
        && a.y < b.bottom()
        && b.y < a.bottom()
}

fn effect_has_ancestor_barrier(pt: &PropertyTrees, mut effect_id: EffectId) -> bool {
    loop {
        let node = pt.effects.get(effect_id);
        let has_opacity = node.opacity < 1.0 - 1e-4;
        let has_filter = node.has_active_filter();
        let has_backdrop = node.has_active_backdrop_filter();
        let has_mask = node.has_active_mask();
        let has_clip_path = node.clip_path.is_some();
        let has_blend = node.mix_blend_mode != BlendModeVal::Normal;
        if has_opacity || has_filter || has_backdrop || has_mask || has_clip_path || has_blend {
            return true;
        }
        let Some(parent) = node.parent else {
            return false;
        };
        effect_id = parent;
    }
}

fn effect_has_sampling_ancestor(pt: &PropertyTrees, mut effect_id: EffectId) -> bool {
    loop {
        let node = pt.effects.get(effect_id);
        if node.has_active_backdrop_filter() || node.mix_blend_mode != BlendModeVal::Normal {
            return true;
        }
        let Some(parent) = node.parent else {
            return false;
        };
        effect_id = parent;
    }
}

fn extract_host_clip_chain(
    pt: &PropertyTrees,
    mut clip_id: ClipId,
    viewport_rect: Rect,
) -> Option<(Vec<CompositorClip>, Rect)> {
    let mut raw: Vec<CompositorClip> = Vec::new();
    let mut bounds = viewport_rect;
    loop {
        let node = pt.clips.get(clip_id);
        if node.is_empty {
            return Some((Vec::new(), Rect::new(0.0, 0.0, 0.0, 0.0)));
        }
        let tr = pt
            .transforms
            .world_with_offset(node.transform_id, node.local_offset);
        let shift = tr.pure_translation()?;
        match &node.shape {
            ClipShape::Rect(r) => {
                let wr = Rect::new(r.x + shift.x, r.y + shift.y, r.width, r.height);
                bounds = intersect_rect(bounds, wr);
                raw.push(CompositorClip {
                    rect_world: wr,
                    radii: [0.0; 4],
                });
            }
            ClipShape::RoundedRect { rect, radii } => {
                // 仅允许对称圆形圆角进入 DComp 宿主裁剪；椭圆/超椭圆/凹角回退共享 FP16 Render-Graph。
                let all_round = radii.is_all_round();
                let uniform_axes = (radii.tl.0 - radii.tl.1).abs() <= 1e-4
                    && (radii.tr.0 - radii.tr.1).abs() <= 1e-4
                    && (radii.br.0 - radii.br.1).abs() <= 1e-4
                    && (radii.bl.0 - radii.bl.1).abs() <= 1e-4;
                if !all_round || !uniform_axes {
                    return None;
                }
                let wr = Rect::new(rect.x + shift.x, rect.y + shift.y, rect.width, rect.height);
                bounds = intersect_rect(bounds, wr);
                raw.push(CompositorClip {
                    rect_world: wr,
                    radii: [
                        radii.tl.0 as f32,
                        radii.tr.0 as f32,
                        radii.br.0 as f32,
                        radii.bl.0 as f32,
                    ],
                });
            }
            ClipShape::ClipPath(_) => return None,
        }
        let Some(parent) = node.parent else {
            break;
        };
        clip_id = parent;
    }
    raw.reverse();
    Some((raw, bounds))
}

fn transform_is_axis_aligned_positive(pt: &PropertyTrees, transform_id: TransformId) -> bool {
    let [a, b, c, d, tx, ty] = pt.transforms.get(transform_id).world.components();
    a.is_finite()
        && b.is_finite()
        && c.is_finite()
        && d.is_finite()
        && tx.is_finite()
        && ty.is_finite()
        && b.abs() <= 1e-5
        && c.abs() <= 1e-5
        && a > 1e-5
        && d > 1e-5
}

/// 评估候选叶节点的 `HdrOverlayEligibility` 并生成严格满足视觉层切片不变量的 [`VisualSlicePlan`]。
pub(super) fn plan_visual_slices_for_scene(
    scene: &Scene,
    candidates: &[HdrOverlayCandidate],
    allow_slice_split: bool,
) -> VisualSlicePlan {
    let dl = &scene.display_list;
    let pt = &scene.property_trees;
    let vp = scene.viewport;
    let viewport_rect = Rect::new(0.0, 0.0, vp.width(), vp.height());
    let total_items = dl.items.len();

    let mut decisions: Vec<(HdrOverlayCandidate, HdrOverlayDecision)> =
        Vec::with_capacity(candidates.len());
    let mut accepted: Vec<(u32, NodeId, u64, Rect, Vec<CompositorClip>)> = Vec::new();
    let mut accepted_items: HashSet<u32> = HashSet::new();

    for &cand in candidates {
        if !cand.is_hdr_content {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::NonHdrContent,
                ),
            ));
            continue;
        }
        // 查找候选叶节点的全部真实元素绘制项（排除合成伪元素与退出 overlay）。
        let mut matched_real_items =
            dl.items.iter().enumerate().filter(|(_, it)| {
                it.owner_id == Some(cand.node_id) && it.scene_element_idx.is_some()
            });
        let Some((idx_usize, item)) = matched_real_items.next() else {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::NotVisibleOrInvalidBounds,
                ),
            ));
            continue;
        };
        let has_extra_real_item = matched_real_items.next().is_some();
        let (is_css_visible, is_full_part) = match &item.payload {
            super::paint_record::DisplayPayload::Element { element, part } => (
                element.resolved.is_css_visible(),
                matches!(part, super::paint_record::ElementPart::Full),
            ),
            super::paint_record::DisplayPayload::Scrollbar(_) => (false, false),
        };
        if !is_css_visible {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::NotVisibleOrInvalidBounds,
                ),
            ));
            continue;
        }
        // 拆分为 `BackdropOnly` / `ForegroundOnly` 的层叠上下文根（或多真实绘制项节点）
        // 无法由单个独立 HDR 子视觉独占；同一展示项亦不得被重复候选二次认领。
        if has_extra_real_item || !is_full_part || accepted_items.contains(&(idx_usize as u32)) {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::InterleavedWithoutSliceSplit,
                ),
            ));
            continue;
        }

        // 1. 祖先特效链门禁：禁止任何带 opacity/filter/backdrop-filter/mask/clip-path/非 normal 混合的祖先。
        if effect_has_ancestor_barrier(pt, item.effect_id) {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::EffectAncestor,
                ),
            ));
            continue;
        }

        // 2. 变换门禁：旋转/斜切/负镜像回退共享 FP16 Render-Graph。
        if !transform_is_axis_aligned_positive(pt, item.transform_id) {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::UnsupportedTransform,
                ),
            ));
            continue;
        }

        // 3. 祖先裁剪链门禁：仅允许可由宿主原生表达的轴对齐矩形/均匀圆形圆角裁剪。
        let Some((clip_chain, clipped_vp)) =
            extract_host_clip_chain(pt, item.clip_id, viewport_rect)
        else {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::UnsupportedClipChain,
                ),
            ));
            continue;
        };

        let world_bounds = intersect_rect(effective_paint_bounds(pt, item), clipped_vp);
        if world_bounds.width <= 0.0 || world_bounds.height <= 0.0 {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::NotVisibleOrInvalidBounds,
                ),
            ));
            continue;
        }

        // 4. 后续绘制与跨边界 `backdrop-filter`/非 `normal` 混合采样域检查。
        let mut has_subsequent_backdrop_or_blend = false;
        let mut has_subsequent_overlap = false;

        // 4a. 检查所有位于候选之后的活跃 `EffectSpan`（特别是 `backdrop-filter` 展开 `world_input_outset` 后的采样域）。
        for span in dl.effect_spans.iter() {
            if (span.item_end as usize) <= idx_usize + 1 {
                continue;
            }
            if pt.effects.is_effectively_invisible(span.effect_id) {
                continue;
            }
            let eff = pt.effects.get(span.effect_id);
            if let Some(bf) = eff.backdrop_filter.as_deref()
                && eff.has_active_backdrop_filter()
            {
                let eff_world = pt.transforms.map_local_rect(
                    eff.transform_id,
                    eff.local_offset,
                    bf.border_rect,
                );
                let [out_l, out_t, out_r, out_b] = bf.world_input_outset;
                let sampling_domain = Rect::new(
                    eff_world.x - out_l,
                    eff_world.y - out_t,
                    eff_world.width + out_l + out_r,
                    eff_world.height + out_t + out_b,
                );
                if rects_overlap(sampling_domain, world_bounds) {
                    has_subsequent_backdrop_or_blend = true;
                    break;
                }
            }
            if eff.mix_blend_mode != BlendModeVal::Normal {
                let start_j = (span.item_start as usize).max(idx_usize + 1);
                let end_j = (span.item_end as usize).min(total_items);
                for j in start_j..end_j {
                    let later = &dl.items[j];
                    if rects_overlap(effective_paint_bounds(pt, later), world_bounds) {
                        has_subsequent_backdrop_or_blend = true;
                        break;
                    }
                }
            }
            if has_subsequent_backdrop_or_blend {
                break;
            }
        }

        // 4b. 检查候选之后每一条 `DisplayItem` 的采样域与重叠情况（含自身伪元素/拆分前景）。
        if !has_subsequent_backdrop_or_blend {
            for j in (idx_usize + 1)..total_items {
                let later = &dl.items[j];
                let later_bounds = effective_paint_bounds(pt, later);
                if !rects_overlap(later_bounds, world_bounds) {
                    continue;
                }
                if effect_has_sampling_ancestor(pt, later.effect_id) {
                    has_subsequent_backdrop_or_blend = true;
                    break;
                }
                has_subsequent_overlap = true;
            }
        }

        if has_subsequent_backdrop_or_blend {
            decisions.push((
                cand,
                HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                    HdrOverlayRejection::SubsequentBackdropOrBlendDomain,
                ),
            ));
            continue;
        }

        let item_index = idx_usize as u32;
        if has_subsequent_overlap {
            if !allow_slice_split {
                decisions.push((
                    cand,
                    HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                        HdrOverlayRejection::InterleavedWithoutSliceSplit,
                    ),
                ));
                continue;
            }
            decisions.push((
                cand,
                HdrOverlayDecision::EligibleInterleavedSliceSplit {
                    item_index,
                    world_bounds,
                    clip_chain: clip_chain.clone(),
                },
            ));
        } else {
            decisions.push((
                cand,
                HdrOverlayDecision::EligibleTopSlice {
                    item_index,
                    world_bounds,
                    clip_chain: clip_chain.clone(),
                },
            ));
        }
        accepted_items.insert(item_index);
        accepted.push((
            item_index,
            cand.node_id,
            cand.surface_tag,
            world_bounds,
            clip_chain,
        ));
    }

    // 5. 按绘制序划分严格不重叠的连续视觉层切片，并收集主交换链省略下标。
    crate::sort_util::sort_by_u64_key(&mut accepted, |a| u64::from(a.0));
    accepted.dedup_by_key(|a| a.0);

    let mut slices = Vec::new();
    let mut omitted_main_items = Vec::with_capacity(accepted.len());
    let mut cursor = 0usize;

    for (item_index, node_id, surface_tag, world_bounds, clip_chain) in accepted {
        let idx = item_index as usize;
        if idx > cursor {
            slices.push(VisualSlice::MainTarget {
                item_range: cursor..idx,
            });
        }
        slices.push(VisualSlice::HdrOverlay {
            node_id,
            surface_tag,
            item_index,
            world_bounds,
            clip_chain,
        });
        omitted_main_items.push(item_index);
        cursor = idx + 1;
    }
    if cursor < total_items {
        slices.push(VisualSlice::MainTarget {
            item_range: cursor..total_items,
        });
    }

    VisualSlicePlan {
        slices,
        decisions,
        omitted_main_items,
    }
}
