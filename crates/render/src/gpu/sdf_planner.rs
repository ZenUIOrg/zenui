//! 混合 Tier-0 解析 SDF 与 Tier-1 原生矢量三阶段（`Pre-SDF -> Native Vector -> Post-SDF`）规划器。
//!
//! 关键不变量：
//! 1. 使用 `ExactRectMask`（`64×64` 栈分配屏幕瓦片位图快速负过滤 + 16 水平分带精确 AABB 检测）执行
//!    零伪碰撞的 2D 重叠判定，严格保持 CSS 2.2 Appendix E 绘制顺序：任何两项只要屏幕保守包围盒相交，
//!    其在三阶段中的相对先后顺序与展示列表完全一致；
//! 2. 全帧与 `PersistentTarget` 局部编码共享同一份展示列表级分类逻辑（局部编码仅筛选
//!    `PartialEncodePlan::included_items` 发射 GPU 实例），保证全帧与局部编码对每个像素的管线
//!    归属 100% 一致，杜绝 1 LSB 差分漂移；
//! 3. 支持元素完整前景 SDF（多页格式分离 `MaskR8` 单色字形/旋转镜像图标/缺字豆腐块、`ColorRgba8` 原生
//!    `CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1` 彩色字形、原生 2D `sdf_image` 图像、选区、装饰线、
//!    光标与外轮廓）、祖先圆形圆角裁剪严格包含绕过（`<Card>` / `<Badge>`）与非嵌套纯 SDF 隔离不透明度组
//!    （`SdfOpacityScratch`），使常规桌面 UI（含图像与彩色 emoji）留在纯 Tier-0 SDF 路径（`any_vello_work == false`）；
//! 4. 其余特性（复杂路径、多色标渐变、`clip-path`、嵌套隔离/混合层、CSS `filter`/`backdrop-filter`/`mask`、
//!    旋转/椭圆圆角图像）无缝交由原生 Tier-1 `NativeGpuPaintSink` + `NativeVectorEngine` 渲染。

use std::collections::HashMap;
use std::ops::Range;

use zenui_gpu::TextureFormat;
use zenui_style::cascade::{BlendModeVal, BorderStyleVal};

use crate::layout::geometry::Rect;
use crate::paint::superellipse::pack_corner_p_pair;
use crate::paint::{PaintFrame, PartialEncodePlan, ResolvedFilterSlot, SCROLLBAR_RADIUS};
use crate::scene::{DisplayPayload, EffectId, ElementPart, PaintElement, ResolvedStyle};

use super::RenderPalette;
pub(super) use super::clip_chain::circular_phys_radii;
use super::clip_chain::{
    ClipChainArena, ClipChainNode, build_pruned_clip_chain, collect_ancestor_clips,
};
use super::sdf_atlas::SdfMaskAtlas;
use super::sdf_backdrop::{BackdropPrim, try_build_element_sdf_backdrop};
use super::sdf_culling::{CdbrScheduler, CullingStats, ExactRectMask, StagedSdfDraw};
use super::sdf_foreground::{ForegroundPrim, try_build_element_sdf_foreground};
use super::sdf_image::ImageInstance;
use super::sdf_opacity::{OpacitySlotAlloc, SdfOpacityScratch};
use super::sdf_pipeline::{
    QuadInstance, SdfBatchBuffers, SdfPassTarget, ShadowInstance, SpriteInstance,
};
use super::sdf_quad_affine::{AffineQuadInstance, try_build_element_affine_backdrop};
use super::slug_text::{SlugGlyphCache, SlugGlyphInstance};

#[path = "sdf_planner_incremental.rs"]
mod incremental;

use incremental::{
    element_has_visible_backdrop, stage_opacity_group, stage_payload, try_collect_opacity_group,
    try_plan_partial_incremental,
};

/// 单条展示项交给 Tier-1 原生矢量编码阶段（`NativeGpuPaintSink`）的行为指令。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HybridVelloAction {
    /// 完整走 Tier-1 原生矢量编码（按条目原本的 `ElementPart`）。
    #[default]
    Full,
    /// 背景/边框/外阴影已由 Pre-SDF 阶段原生绘制，Tier-1 仅编码前景部分（`ElementPart::ForegroundOnly`）。
    ForegroundOnly,
    /// 整条展示项已由 Pre-SDF 或 Post-SDF 原生绘制，Tier-1 直接跳过（仍计入 `ops_encoded`）。
    Skip,
}

/// 单个可走 SDF 原生管线的元素/滚动条载荷（切片索引指向复用暂存缓冲，零逐元素堆分配）。
#[derive(Clone)]
pub(super) enum SdfPayload {
    Element {
        backdrop_prims: Range<usize>,
        fg_prims: Range<usize>,
    },
    Scrollbar {
        quads: Range<usize>,
    },
}

/// 纯 SDF 隔离不透明度组内部的单条已降级子项（已平移到离屏槽位坐标系）。
struct OpacityChildItem {
    item_idx: u32,
    glyph_fallbacks: u32,
    payload: SdfPayload,
}

enum PlannedOpKind {
    /// 整个展示项均由 SDF 绘制（背景+前景或纯前景旋转图标或滚动条）。
    PureSdf {
        item_idx: u32,
        bounds: [f32; 4],
        glyph_fallbacks: u32,
        payload: SdfPayload,
    },
    /// 整个非嵌套 `0 < opacity < 1` 效果组均由 SDF 渲染进 `SdfOpacityScratch` 再按 Z-order 贴回。
    PureSdfOpacityGroup {
        effect_id: EffectId,
        item_start: u32,
        item_end: u32,
        dst_rect: [f32; 4],
        slot: Option<OpacitySlotAlloc>,
        opacity: f32,
        children: Range<usize>,
    },
    /// 背景/边框/外阴影由 SDF 绘制，前景（图像/彩色字形/复杂阴影等）走 Vello。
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpPhase {
    PreSdf,
    Vello,
    PostSdf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CachedPlanMeta {
    scene_id: u64,
    dl_len: usize,
    scale_bits: u32,
    palette: RenderPalette,
    viewport_phys: (u16, u16),
    format: TextureFormat,
    atlas_generation: u64,
    slug_generation: u64,
    caret_visible: bool,
    lcd_is_bgr: Option<bool>,
    opacity_tex_size: (u32, u32),
    has_filters: bool,
    full_frame_pure_sdf: bool,
}

/// 跨帧复用的混合规划暂存缓冲，彻底消除逐帧逐元素堆分配，并在局部增量动画帧上以 O(K)
/// 校验复用全帧分类结果（涵盖 `VelloOnly`、`PureSdf` 旋转图标与不透明度组内旋转图标）。
#[derive(Default)]
pub(super) struct SdfPlannerScratch {
    shadows_arena: Vec<ShadowInstance>,
    quads_arena: Vec<QuadInstance>,
    affine_quads_arena: Vec<AffineQuadInstance>,
    sprites_arena: Vec<SpriteInstance>,
    images_arena: Vec<ImageInstance>,
    slugs_arena: Vec<SlugGlyphInstance>,
    clip_chain_arena: ClipChainArena,
    backdrop_prims_arena: Vec<BackdropPrim>,
    fg_prims_arena: Vec<ForegroundPrim>,
    opacity_children_arena: Vec<OpacityChildItem>,
    pre_staged: Vec<StagedSdfDraw>,
    post_staged: Vec<StagedSdfDraw>,
    opacity_staged: Vec<StagedSdfDraw>,
    cdbr: CdbrScheduler,
    ops: Vec<PlannedOpKind>,
    phases: Vec<OpPhase>,
    /// `item_idx -> ops` 下标映射（`u32::MAX` 表示空裁剪未入表），供局部增量规划 O(1) 定位。
    item_to_op: Vec<u32>,
    /// 本帧全部非空 `PureSdfOpacityGroup` 在 `ops` 中的下标，供增量局部规划绕过 `SpatialGrid` 网格空洞直接核验组外接盒。
    opacity_group_ops: Vec<u32>,
    max_sdf_overhang_phys: f32,
    cached_meta: Option<CachedPlanMeta>,
    cached_omitted: Vec<u32>,
    neighbor_query_rects: Vec<Rect>,
    neighbor_candidates: Vec<u32>,
    patched_bounds_updates: Vec<(u32, [f32; 4])>,
    patched_sprite_updates: Vec<(usize, SpriteInstance)>,
    emitted_group_ops: Vec<u32>,
    blocked_pre: ExactRectMask,
    blocked_post: ExactRectMask,
    /// `0 = unvisited, 1 = rejected, 2 = pure axis rect, 3 = axis-aligned + tier0 convex rounded clips`
    clip_rect_cache: Vec<u8>,
    ancestor_clips_tmp: Vec<ClipChainNode>,
    incremental_tmp_quads: Vec<QuadInstance>,
    incremental_tmp_sprites: Vec<SpriteInstance>,
    incremental_tmp_images: Vec<ImageInstance>,
    incremental_tmp_slugs: Vec<SlugGlyphInstance>,
    incremental_tmp_prims: Vec<ForegroundPrim>,
    child_spans: Vec<Vec<u32>>,
    pub(super) vello_actions: Vec<HybridVelloAction>,
}

/// 混合规划输出：纯 SDF 短路精准操作计数、缺字豆腐块计数、离屏不透明度纹理尺寸、剔除统计与本帧是否需要运行 Tier-1 原生矢量阶段。
#[derive(Clone, Copy, Debug)]
pub(super) struct HybridPlan {
    pub(super) any_vello_work: bool,
    pub(super) full_frame_pure_sdf: bool,
    pub(super) pure_sdf_ops_count: u64,
    pub(super) pure_sdf_glyph_fallbacks: u64,
    pub(super) opacity_tex_size: Option<(u32, u32)>,
    pub(super) culling_stats: CullingStats,
}

/// 规划整帧或局部编码的 `Pre-SDF -> Single Vello -> Post-SDF` 三阶段绘制方案并填充 `batches` 与 `scratch.vello_actions`。
///
/// `allow_shadow_ring_skip` 仅在主目标 `PersistentTarget` 的局部剪裁更新（无活跃离屏滤镜）时允许传 `true`。
/// 返回 `None` 表示当前帧存在根级未隔离 `mix-blend-mode` 或活跃 `backdrop-filter` 等必须直通 Vello 的条件。
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_hybrid_frame(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    viewport_phys: (u16, u16),
    max_tex_dim: u32,
    format: TextureFormat,
    lcd_is_bgr: Option<bool>,
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    partial: Option<&PartialEncodePlan>,
    allow_shadow_ring_skip: bool,
    atlas: &mut SdfMaskAtlas,
    slug_cache: &mut SlugGlyphCache,
    opacity_scratch: &mut SdfOpacityScratch,
    scratch: &mut SdfPlannerScratch,
    batches: &mut SdfBatchBuffers,
) -> Option<HybridPlan> {
    batches.clear();
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    if dl.effect_spans.is_empty() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    #[cfg(feature = "effects")]
    let has_backdrops = super::filter_graph::frame_has_active_backdrops(frame);
    #[cfg(not(feature = "effects"))]
    let has_backdrops = false;
    if pt.effects.get(EffectId::ROOT).subtree_has_blend || has_backdrops {
        scratch.cached_meta = None;
        return None;
    }

    let phys_w = f32::from(viewport_phys.0.max(1));
    let phys_h = f32::from(viewport_phys.1.max(1));
    let vp_rect = [0.0_f32, 0.0, phys_w, phys_h];

    // O(K) 局部增量规划快路径：当本帧由 `ScenePatchManifest` 产出且与缓存基线连续时，
    // 支持 `VelloOnly`、独立 `PureSdf` 旋转图标以及 `PureSdfOpacityGroup` 内旋转图标的 O(K) 原地更新。
    if let (Some(plan), Some(manifest), Some(meta)) = (
        partial,
        frame.patch_manifest.as_deref(),
        scratch.cached_meta,
    ) && resolved_filters.is_empty()
        && !meta.has_filters
        && dl.filtered_span_indices.is_empty()
        && meta.scene_id == manifest.base_scene_id
        && meta.dl_len == dl.items.len()
        && meta.scale_bits == scale.to_bits()
        && meta.palette == palette
        && meta.viewport_phys == viewport_phys
        && meta.format == format
        && meta.atlas_generation == atlas.generation()
        && meta.slug_generation == slug_cache.generation()
        && meta.caret_visible == frame.caret_visible
        && meta.lcd_is_bgr == lcd_is_bgr
        && scratch.cached_omitted.as_slice() == frame.omitted_items.as_ref()
        && let Some(fast) = try_plan_partial_incremental(
            frame,
            plan,
            manifest,
            scale,
            palette,
            vp_rect,
            meta.opacity_tex_size,
            format == TextureFormat::Rgba16Float,
            allow_shadow_ring_skip,
            atlas,
            slug_cache,
            scratch,
            batches,
        )
    {
        if let Some(m) = scratch.cached_meta.as_mut() {
            m.scene_id = frame.scene_id;
            m.atlas_generation = atlas.generation();
            m.slug_generation = slug_cache.generation();
        }
        return Some(fast);
    }

    let inv_w = 64.0 / phys_w;
    let inv_h = 64.0 / phys_h;

    #[cfg(feature = "effects")]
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
    #[cfg(feature = "effects")]
    let (child_spans_slice, span_output_bounds): (&[Vec<u32>], Option<&[Rect]>) = match &filter_tree
    {
        Some(tree) => (&tree.child_spans, Some(tree.span_output_bounds.as_slice())),
        None => (&scratch.child_spans[..dl.effect_spans.len()], None),
    };
    #[cfg(not(feature = "effects"))]
    let (child_spans_slice, span_output_bounds): (&[Vec<u32>], Option<&[Rect]>) = {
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
        (&scratch.child_spans[..span_count], None)
    };

    opacity_scratch.begin_plan();
    scratch.clip_rect_cache.clear();
    scratch.clip_rect_cache.resize(pt.clips.len(), 0);
    scratch.shadows_arena.clear();
    scratch.quads_arena.clear();
    scratch.affine_quads_arena.clear();
    scratch.sprites_arena.clear();
    scratch.images_arena.clear();
    scratch.slugs_arena.clear();
    scratch.clip_chain_arena.clear();
    scratch.backdrop_prims_arena.clear();
    scratch.fg_prims_arena.clear();
    scratch.opacity_children_arena.clear();
    scratch.pre_staged.clear();
    scratch.post_staged.clear();
    scratch.opacity_staged.clear();
    scratch.ops.clear();
    let mut pure_sdf_ops_count = 0_u64;

    let mut ctx = CollectCtx {
        frame,
        child_spans: child_spans_slice,
        span_output_bounds,
        partial,
        scale,
        palette,
        vp_rect,
        max_tex_dim,
        lcd_is_bgr,
        is_linear_fp16: format == TextureFormat::Rgba16Float,
        resolved_filters,
        atlas,
        slug_cache,
        opacity_scratch,
        clip_rect_cache: &mut scratch.clip_rect_cache,
        ancestor_clips_tmp: &mut scratch.ancestor_clips_tmp,
        clip_dedup_floor: 0,
        shadows_arena: &mut scratch.shadows_arena,
        quads_arena: &mut scratch.quads_arena,
        affine_quads_arena: &mut scratch.affine_quads_arena,
        sprites_arena: &mut scratch.sprites_arena,
        images_arena: &mut scratch.images_arena,
        slugs_arena: &mut scratch.slugs_arena,
        clip_chain_arena: &mut scratch.clip_chain_arena,
        backdrop_prims_arena: &mut scratch.backdrop_prims_arena,
        fg_prims_arena: &mut scratch.fg_prims_arena,
        opacity_children_arena: &mut scratch.opacity_children_arena,
        ops: &mut scratch.ops,
        pure_sdf_ops_count: &mut pure_sdf_ops_count,
    };
    collect_ops_in_span(0, false, &mut ctx);
    let opacity_tex_size = opacity_scratch.finalize_plan(max_tex_dim, format);

    // Phase 1（前向扫描）：贪心将不被先前 Vello 条目遮挡的 SDF 图元与纯 SDF 不透明度组推入 Pre-SDF。
    scratch.phases.clear();
    scratch.phases.resize(scratch.ops.len(), OpPhase::Vello);
    scratch.blocked_pre.clear();
    for (i, op) in scratch.ops.iter().enumerate() {
        match op {
            PlannedOpKind::PureSdf { bounds, .. }
            | PlannedOpKind::PureSdfOpacityGroup {
                dst_rect: bounds, ..
            } => {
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

    // Phase 2（后向扫描）：将未被任何后续 Vello 条目遮挡的剩余纯 SDF 条目/不透明度组推入 Post-SDF。
    scratch.blocked_post.clear();
    for (i, op) in scratch.ops.iter().enumerate().rev() {
        match op {
            PlannedOpKind::PureSdf { bounds, .. }
            | PlannedOpKind::PureSdfOpacityGroup {
                dst_rect: bounds, ..
            } => {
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

    // Phase 3：生成与全帧/局部编码完全一致的 `vello_actions`，先集中发射全部 Pre-SDF 再集中发射 Post-SDF。
    scratch.vello_actions.clear();
    scratch
        .vello_actions
        .resize(dl.items.len(), HybridVelloAction::Full);
    for &idx in frame.omitted_items.iter() {
        if let Some(slot) = scratch.vello_actions.get_mut(idx as usize) {
            *slot = HybridVelloAction::Skip;
        }
    }
    let mut any_vello_work = false;
    let item_selected = |idx: u32| -> bool {
        match partial {
            Some(plan) => !plan.items_in_range(idx, idx + 1).is_empty(),
            None => true,
        }
    };
    let range_selected = |start: u32, end: u32| -> bool {
        match partial {
            Some(plan) => !plan.items_in_range(start, end).is_empty(),
            None => start < end,
        }
    };

    // 先判定 `any_vello_work` 与 `vello_actions`，再决定是否启用主目标 `PersistentTarget` 外阴影环跳过谓词。
    for (op, &phase) in scratch.ops.iter().zip(scratch.phases.iter()) {
        match op {
            PlannedOpKind::PureSdf { item_idx, .. } => match phase {
                OpPhase::PreSdf | OpPhase::PostSdf => {
                    scratch.vello_actions[*item_idx as usize] = HybridVelloAction::Skip;
                }
                OpPhase::Vello => {
                    if item_selected(*item_idx) {
                        any_vello_work = true;
                    }
                }
            },
            PlannedOpKind::PureSdfOpacityGroup {
                item_start,
                item_end,
                ..
            } => match phase {
                OpPhase::PreSdf | OpPhase::PostSdf => {
                    for idx in *item_start..*item_end {
                        scratch.vello_actions[idx as usize] = HybridVelloAction::Skip;
                    }
                }
                OpPhase::Vello => {
                    if range_selected(*item_start, *item_end) {
                        any_vello_work = true;
                    }
                }
            },
            PlannedOpKind::SplitSdfAndVello { item_idx, .. } => {
                if phase == OpPhase::PreSdf {
                    scratch.vello_actions[*item_idx as usize] = HybridVelloAction::ForegroundOnly;
                }
                if item_selected(*item_idx) {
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

    let full_frame_pure_sdf =
        !any_vello_work && incremental::all_ops_pure_sdf(&scratch.ops, &scratch.phases);
    let shadow_skip_rects: Vec<[u32; 4]> = if allow_shadow_ring_skip
        && !any_vello_work
        && resolved_filters.is_empty()
        && let Some(plan) = partial
    {
        plan.clear_rects
            .iter()
            .filter_map(|r| {
                let w = u32::from(r.x1.saturating_sub(r.x0));
                let h = u32::from(r.y1.saturating_sub(r.y0));
                (w > 0 && h > 0).then_some([u32::from(r.x0), u32::from(r.y0), w, h])
            })
            .collect()
    } else {
        Vec::new()
    };
    let active_skip_rects = (!shadow_skip_rects.is_empty()).then_some(shadow_skip_rects.as_slice());
    let patched_items = frame
        .patch_manifest
        .as_deref()
        .map(|m| m.patched_items.as_slice());
    let mut culling_stats = CullingStats::default();
    let mut pure_sdf_glyph_fallbacks = 0_u64;

    for (op, &phase) in scratch.ops.iter().zip(scratch.phases.iter()) {
        match op {
            PlannedOpKind::PureSdf {
                item_idx,
                glyph_fallbacks,
                payload,
                ..
            } if phase == OpPhase::PreSdf && item_selected(*item_idx) => {
                pure_sdf_glyph_fallbacks += u64::from(*glyph_fallbacks);
                let item_patched = patched_items
                    .is_some_and(|items| items.iter().any(|p| p.item_idx == *item_idx));
                let rects = (!item_patched).then_some(active_skip_rects).flatten();
                stage_payload(
                    &mut scratch.pre_staged,
                    payload,
                    rects,
                    &mut culling_stats.shadow_ring_skipped,
                    &scratch.shadows_arena,
                    &scratch.quads_arena,
                    &scratch.affine_quads_arena,
                    &scratch.sprites_arena,
                    &scratch.images_arena,
                    &scratch.slugs_arena,
                    &scratch.backdrop_prims_arena,
                    &scratch.fg_prims_arena,
                    atlas,
                );
            }
            PlannedOpKind::PureSdfOpacityGroup {
                item_start,
                item_end,
                dst_rect,
                slot,
                opacity,
                children,
                ..
            } if phase == OpPhase::PreSdf && range_selected(*item_start, *item_end) => {
                for c in &scratch.opacity_children_arena[children.clone()] {
                    if item_selected(c.item_idx) {
                        pure_sdf_glyph_fallbacks += u64::from(c.glyph_fallbacks);
                    }
                }
                if let (Some(slot), Some(tex_size)) = (*slot, opacity_tex_size) {
                    stage_opacity_group(
                        &mut scratch.pre_staged,
                        &mut scratch.opacity_staged,
                        *dst_rect,
                        slot,
                        *opacity,
                        tex_size,
                        &scratch.opacity_children_arena[children.clone()],
                        &scratch.shadows_arena,
                        &scratch.quads_arena,
                        &scratch.affine_quads_arena,
                        &scratch.sprites_arena,
                        &scratch.images_arena,
                        &scratch.slugs_arena,
                        &scratch.backdrop_prims_arena,
                        &scratch.fg_prims_arena,
                        atlas,
                    );
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                item_idx, payload, ..
            } if phase == OpPhase::PreSdf && item_selected(*item_idx) => {
                stage_payload(
                    &mut scratch.pre_staged,
                    payload,
                    None,
                    &mut culling_stats.shadow_ring_skipped,
                    &scratch.shadows_arena,
                    &scratch.quads_arena,
                    &scratch.affine_quads_arena,
                    &scratch.sprites_arena,
                    &scratch.images_arena,
                    &scratch.slugs_arena,
                    &scratch.backdrop_prims_arena,
                    &scratch.fg_prims_arena,
                    atlas,
                );
            }
            PlannedOpKind::VelloOnly {
                item_idx,
                active,
                bounds,
            } if item_idx.map_or(*active, item_selected) => {
                scratch.pre_staged.push(StagedSdfDraw::Barrier {
                    readback_domain: *bounds,
                });
            }
            _ => {}
        }
    }

    for (op, &phase) in scratch.ops.iter().zip(scratch.phases.iter()) {
        if phase != OpPhase::PostSdf {
            continue;
        }
        match op {
            PlannedOpKind::PureSdf {
                item_idx,
                glyph_fallbacks,
                payload,
                ..
            } if item_selected(*item_idx) => {
                pure_sdf_glyph_fallbacks += u64::from(*glyph_fallbacks);
                let item_patched = patched_items
                    .is_some_and(|items| items.iter().any(|p| p.item_idx == *item_idx));
                let rects = (!item_patched).then_some(active_skip_rects).flatten();
                stage_payload(
                    &mut scratch.post_staged,
                    payload,
                    rects,
                    &mut culling_stats.shadow_ring_skipped,
                    &scratch.shadows_arena,
                    &scratch.quads_arena,
                    &scratch.affine_quads_arena,
                    &scratch.sprites_arena,
                    &scratch.images_arena,
                    &scratch.slugs_arena,
                    &scratch.backdrop_prims_arena,
                    &scratch.fg_prims_arena,
                    atlas,
                );
            }
            PlannedOpKind::PureSdfOpacityGroup {
                item_start,
                item_end,
                dst_rect,
                slot,
                opacity,
                children,
                ..
            } if range_selected(*item_start, *item_end) => {
                for c in &scratch.opacity_children_arena[children.clone()] {
                    if item_selected(c.item_idx) {
                        pure_sdf_glyph_fallbacks += u64::from(c.glyph_fallbacks);
                    }
                }
                if let (Some(slot), Some(tex_size)) = (*slot, opacity_tex_size) {
                    stage_opacity_group(
                        &mut scratch.post_staged,
                        &mut scratch.opacity_staged,
                        *dst_rect,
                        slot,
                        *opacity,
                        tex_size,
                        &scratch.opacity_children_arena[children.clone()],
                        &scratch.shadows_arena,
                        &scratch.quads_arena,
                        &scratch.affine_quads_arena,
                        &scratch.sprites_arena,
                        &scratch.images_arena,
                        &scratch.slugs_arena,
                        &scratch.backdrop_prims_arena,
                        &scratch.fg_prims_arena,
                        atlas,
                    );
                }
            }
            _ => {}
        }
    }

    // 经 CMDC（512 B 不透明支配剔除）与全影响域 CDBR 拓扑重排编译全部波次，并打包共享 ClipChain。
    scratch
        .clip_chain_arena
        .pack_bytes(&mut batches.clip_chain_bytes);
    culling_stats.cmdc_culled_draws += scratch.cdbr.compile_wave(
        &scratch.pre_staged,
        SdfPassTarget::Pre,
        (phys_w, phys_h),
        true,
        batches,
    );
    culling_stats.cmdc_culled_draws += scratch.cdbr.compile_wave(
        &scratch.post_staged,
        SdfPassTarget::Post,
        (phys_w, phys_h),
        true,
        batches,
    );
    if !scratch.opacity_staged.is_empty()
        && batches.total_layer_blits() > 0
        && let Some((ow, oh)) = opacity_tex_size
    {
        scratch.cdbr.compile_wave(
            &scratch.opacity_staged,
            SdfPassTarget::Opacity,
            (ow.max(1) as f32, oh.max(1) as f32),
            false,
            batches,
        );
    }

    // 重建 `item_to_op` 映射与 `max_sdf_overhang_phys`（涵盖 `PureSdfOpacityGroup` 内所有子项）。
    scratch.item_to_op.clear();
    scratch.item_to_op.resize(dl.items.len(), u32::MAX);
    let mut max_overhang_phys = 0.0_f32;
    let record_overhang = |max_oh: &mut f32, idx: u32, sb: [f32; 4]| {
        if !sb.iter().all(|v| v.is_finite()) {
            *max_oh = f32::INFINITY;
        } else if sb[2] > sb[0] && sb[3] > sb[1] {
            let wb = crate::scene::effective_paint_bounds(pt, &dl.items[idx as usize]);
            let wb_valid = wb.x.is_finite()
                && wb.y.is_finite()
                && wb.width.is_finite()
                && wb.height.is_finite()
                && wb.width > 0.0
                && wb.height > 0.0;
            let pb = scale_rect_to_phys(wb, scale, vp_rect);
            if wb_valid && pb[2] > pb[0] && pb[3] > pb[1] {
                *max_oh = max_oh
                    .max(pb[0] - sb[0])
                    .max(pb[1] - sb[1])
                    .max(sb[2] - pb[2])
                    .max(sb[3] - pb[3]);
            } else {
                *max_oh = f32::INFINITY;
            }
        }
    };

    scratch.opacity_group_ops.clear();
    for (op_idx, op) in scratch.ops.iter().enumerate() {
        match op {
            PlannedOpKind::PureSdf {
                item_idx, bounds, ..
            } => {
                scratch.item_to_op[*item_idx as usize] = op_idx as u32;
                record_overhang(&mut max_overhang_phys, *item_idx, *bounds);
            }
            PlannedOpKind::PureSdfOpacityGroup {
                item_start,
                item_end,
                dst_rect,
                ..
            } => {
                for idx in *item_start..*item_end {
                    scratch.item_to_op[idx as usize] = op_idx as u32;
                }
                if !dst_rect.iter().all(|v| v.is_finite()) {
                    max_overhang_phys = f32::INFINITY;
                } else if dst_rect[2] > dst_rect[0] && dst_rect[3] > dst_rect[1] {
                    scratch.opacity_group_ops.push(op_idx as u32);
                    max_overhang_phys = max_overhang_phys.max(2.0);
                }
            }
            PlannedOpKind::SplitSdfAndVello {
                item_idx,
                backdrop_bounds,
                ..
            } => {
                scratch.item_to_op[*item_idx as usize] = op_idx as u32;
                record_overhang(&mut max_overhang_phys, *item_idx, *backdrop_bounds);
            }
            PlannedOpKind::VelloOnly {
                item_idx: Some(idx),
                ..
            } => {
                scratch.item_to_op[*idx as usize] = op_idx as u32;
            }
            PlannedOpKind::VelloOnly { item_idx: None, .. } => {}
        }
    }
    scratch.max_sdf_overhang_phys = max_overhang_phys;
    let has_filters = !dl.filtered_span_indices.is_empty() || !resolved_filters.is_empty();
    let final_opacity_size = batches.has_opacity().then_some(opacity_tex_size).flatten();
    scratch.cached_omitted.clear();
    scratch
        .cached_omitted
        .extend_from_slice(&frame.omitted_items);
    scratch.cached_meta =
        (!has_filters && max_overhang_phys.is_finite()).then_some(CachedPlanMeta {
            scene_id: frame.scene_id,
            dl_len: dl.items.len(),
            scale_bits: scale.to_bits(),
            palette,
            viewport_phys,
            format,
            atlas_generation: atlas.generation(),
            slug_generation: slug_cache.generation(),
            caret_visible: frame.caret_visible,
            lcd_is_bgr,
            opacity_tex_size: opacity_tex_size.unwrap_or((0, 0)),
            has_filters: false,
            full_frame_pure_sdf,
        });

    Some(HybridPlan {
        any_vello_work,
        full_frame_pure_sdf,
        pure_sdf_ops_count,
        pure_sdf_glyph_fallbacks,
        opacity_tex_size: final_opacity_size,
        culling_stats,
    })
}

struct CollectCtx<'a> {
    frame: &'a PaintFrame,
    child_spans: &'a [Vec<u32>],
    span_output_bounds: Option<&'a [Rect]>,
    partial: Option<&'a PartialEncodePlan>,
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    max_tex_dim: u32,
    lcd_is_bgr: Option<bool>,
    is_linear_fp16: bool,
    resolved_filters: &'a HashMap<u32, ResolvedFilterSlot>,
    atlas: &'a mut SdfMaskAtlas,
    slug_cache: &'a mut SlugGlyphCache,
    opacity_scratch: &'a mut SdfOpacityScratch,
    clip_rect_cache: &'a mut [u8],
    ancestor_clips_tmp: &'a mut Vec<ClipChainNode>,
    clip_dedup_floor: usize,
    shadows_arena: &'a mut Vec<ShadowInstance>,
    quads_arena: &'a mut Vec<QuadInstance>,
    affine_quads_arena: &'a mut Vec<AffineQuadInstance>,
    sprites_arena: &'a mut Vec<SpriteInstance>,
    images_arena: &'a mut Vec<ImageInstance>,
    slugs_arena: &'a mut Vec<SlugGlyphInstance>,
    clip_chain_arena: &'a mut ClipChainArena,
    backdrop_prims_arena: &'a mut Vec<BackdropPrim>,
    fg_prims_arena: &'a mut Vec<ForegroundPrim>,
    opacity_children_arena: &'a mut Vec<OpacityChildItem>,
    ops: &'a mut Vec<PlannedOpKind>,
    pure_sdf_ops_count: &'a mut u64,
}

fn span_subtree_has_nested_layer(
    span_idx: u32,
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
) -> bool {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    for &child_idx in &child_spans[span_idx as usize] {
        let child = dl.effect_spans[child_idx as usize];
        let eff = pt.effects.get(child.effect_id);
        if eff.is_invisible() || child.item_start >= child.item_end {
            continue;
        }
        if eff.needs_offscreen_slot() || eff.needs_gpu_layer() || eff.clip_path.is_some() {
            return true;
        }
        if span_subtree_has_nested_layer(child_idx, frame, child_spans) {
            return true;
        }
    }
    false
}

fn collect_ops_in_span(span_idx: u32, ancestor_forces_vello: bool, ctx: &mut CollectCtx<'_>) {
    let dl = &ctx.frame.display_list;
    let pt = &ctx.frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];
    let eff = pt.effects.get(span.effect_id);
    if eff.is_invisible() || span.item_start >= span.item_end {
        return;
    }
    if eff.needs_offscreen_slot() {
        let clip_node = pt.clips.get(eff.clip_id);
        if !clip_node.is_empty {
            let raw_out = ctx
                .span_output_bounds
                .and_then(|v| v.get(span_idx as usize).copied())
                .map_or(span.world_bounds, |out| rect_union(span.world_bounds, out));
            let clipped_world = rect_intersect(raw_out, clip_node.world_aabb);
            let b = if clipped_world.width > 0.0 && clipped_world.height > 0.0 {
                intersect_rect4(
                    [
                        clipped_world.x * ctx.scale - 2.0,
                        clipped_world.y * ctx.scale - 2.0,
                        clipped_world.right() * ctx.scale + 2.0,
                        clipped_world.bottom() * ctx.scale + 2.0,
                    ],
                    ctx.vp_rect,
                )
            } else {
                [0.0; 4]
            };
            ctx.ops.push(PlannedOpKind::VelloOnly {
                item_idx: None,
                active: ctx.resolved_filters.contains_key(&span_idx),
                bounds: b,
            });
        }
        return;
    }

    // 非嵌套纯 `0 < opacity < 1` 效果组尝试整体降级为 `PureSdfOpacityGroup`（零 Vello）。
    let is_simple_opacity = !ancestor_forces_vello
        && eff.opacity > 0.0
        && eff.opacity < 1.0
        && eff.mix_blend_mode == BlendModeVal::Normal
        && eff.clip_path.is_none()
        && !span_subtree_has_nested_layer(span_idx, ctx.frame, ctx.child_spans);

    if is_simple_opacity && try_collect_opacity_group(span_idx, eff.opacity, ctx) {
        return;
    }

    let forces_vello = ancestor_forces_vello || eff.needs_gpu_layer() || eff.clip_path.is_some();

    let mut cursor = span.item_start;
    for &child_idx in &ctx.child_spans[span_idx as usize] {
        let child = dl.effect_spans[child_idx as usize];
        for idx in cursor..child.item_start {
            classify_display_item(idx, forces_vello, ctx);
        }
        collect_ops_in_span(child_idx, forces_vello, ctx);
        cursor = child.item_end;
    }
    for idx in cursor..span.item_end {
        classify_display_item(idx, forces_vello, ctx);
    }
}

enum ItemLowerResult {
    EmptyClip,
    PureSdf {
        bounds: [f32; 4],
        glyph_fallbacks: u32,
        payload: SdfPayload,
    },
    SplitSdfAndVello {
        backdrop_bounds: [f32; 4],
        payload: SdfPayload,
    },
    VelloOnly,
}

fn classify_display_item(idx: u32, forces_vello: bool, ctx: &mut CollectCtx<'_>) {
    if ctx.frame.is_omitted(idx) {
        return;
    }
    if ctx
        .partial
        .is_none_or(|p| !p.items_in_range(idx, idx + 1).is_empty())
    {
        *ctx.pure_sdf_ops_count += 1;
    }
    let pt = &ctx.frame.property_trees;
    let item = &ctx.frame.display_list.items[idx as usize];
    if pt.clips.get(item.clip_id).is_empty {
        return;
    }

    let fallback_bounds = scale_rect_to_phys(item.world_paint_bounds, ctx.scale, ctx.vp_rect);
    if forces_vello {
        ctx.ops.push(PlannedOpKind::VelloOnly {
            item_idx: Some(idx),
            active: true,
            bounds: fallback_bounds,
        });
        return;
    }

    match try_lower_item_to_sdf(idx, ctx) {
        ItemLowerResult::EmptyClip => {}
        ItemLowerResult::PureSdf {
            bounds,
            glyph_fallbacks,
            payload,
        } => {
            ctx.ops.push(PlannedOpKind::PureSdf {
                item_idx: idx,
                bounds,
                glyph_fallbacks,
                payload,
            });
        }
        ItemLowerResult::SplitSdfAndVello {
            backdrop_bounds,
            payload,
        } => {
            ctx.ops.push(PlannedOpKind::SplitSdfAndVello {
                item_idx: idx,
                backdrop_bounds,
                foreground_bounds: fallback_bounds,
                payload,
            });
        }
        ItemLowerResult::VelloOnly => {
            ctx.ops.push(PlannedOpKind::VelloOnly {
                item_idx: Some(idx),
                active: true,
                bounds: fallback_bounds,
            });
        }
    }
}

fn try_lower_item_to_sdf(idx: u32, ctx: &mut CollectCtx<'_>) -> ItemLowerResult {
    let pt = &ctx.frame.property_trees;
    let item = &ctx.frame.display_list.items[idx as usize];
    let clip_node = pt.clips.get(item.clip_id);
    if clip_node.is_empty {
        return ItemLowerResult::EmptyClip;
    }

    ctx.ancestor_clips_tmp.clear();
    if !collect_ancestor_clips(
        &pt.clips,
        &pt.transforms,
        item.clip_id,
        ctx.scale,
        ctx.clip_rect_cache,
        ctx.ancestor_clips_tmp,
    ) {
        return ItemLowerResult::VelloOnly;
    }

    let mut clip_phys = intersect_rect4(
        [
            clip_node.world_aabb.x * ctx.scale,
            clip_node.world_aabb.y * ctx.scale,
            clip_node.world_aabb.right() * ctx.scale,
            clip_node.world_aabb.bottom() * ctx.scale,
        ],
        ctx.vp_rect,
    );
    for node in ctx.ancestor_clips_tmp.iter() {
        clip_phys = intersect_rect4(clip_phys, node.rect);
    }
    if clip_phys[2] <= clip_phys[0] || clip_phys[3] <= clip_phys[1] {
        return ItemLowerResult::EmptyClip;
    }

    let world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let [ma, mb, mc, md, mtx, mty] = world.components();
    if !(ma.is_finite()
        && mb.is_finite()
        && mc.is_finite()
        && md.is_finite()
        && mtx.is_finite()
        && mty.is_finite())
    {
        return ItemLowerResult::VelloOnly;
    }
    let world_phys = [
        ma * ctx.scale,
        mb * ctx.scale,
        mc * ctx.scale,
        md * ctx.scale,
        mtx * ctx.scale,
        mty * ctx.scale,
    ];
    let is_axis_aligned_positive = mb.abs() < 1e-5 && mc.abs() < 1e-5 && ma > 1e-5 && md > 1e-5;

    match &item.payload {
        DisplayPayload::Scrollbar(bar) => {
            if !is_axis_aligned_positive {
                return ItemLowerResult::VelloOnly;
            }
            let sx = world_phys[0];
            let sy = world_phys[3];
            let tx = world_phys[4];
            let ty = world_phys[5];
            if (sx - sy).abs() > 1e-4 {
                return ItemLowerResult::VelloOnly;
            }
            let (thumb_rgba, track_rgba) = bar
                .colors()
                .unwrap_or((ctx.palette.scrollbar_thumb, ctx.palette.scrollbar_track));
            let r_phys = SCROLLBAR_RADIUS * sx;
            let cc_before = ctx.clip_chain_arena.len();
            let mut make_bar = |r: Rect, rgba: [u8; 4]| -> Result<Option<QuadInstance>, ()> {
                if rgba[3] == 0 || r.width <= 0.0 || r.height <= 0.0 {
                    return Ok(None);
                }
                let x0 = r.x * sx + tx;
                let y0 = r.y * sy + ty;
                let x1 = r.right() * sx + tx;
                let y1 = r.bottom() * sy + ty;
                let clamped_r = r_phys.min(0.5 * (x1 - x0)).min(0.5 * (y1 - y0)).max(0.0);
                let cp = if clamped_r > 1e-6 { [2.0; 4] } else { [0.0; 4] };
                let Some(cc_ref) = build_pruned_clip_chain(
                    ctx.ancestor_clips_tmp,
                    [x0, y0, x1, y1],
                    [clamped_r; 4],
                    [clamped_r; 4],
                    cp,
                    ctx.clip_dedup_floor,
                    ctx.clip_chain_arena,
                ) else {
                    return Err(());
                };
                Ok(Some(QuadInstance {
                    bounds: [x0, y0, x1, y1],
                    clip_rect: clip_phys,
                    radii: [clamped_r; 4],
                    border_widths: [0.0; 4],
                    bg_color: super::sdf_pipeline::rgba_to_target_f32(rgba, ctx.is_linear_fp16),
                    border_or_bg2: [0.0; 4],
                    extra: [0.0; 4],
                    radii_y: [clamped_r; 4],
                    shape_clip: [
                        cc_ref.start,
                        cc_ref.count,
                        pack_corner_p_pair(cp[0], cp[1]),
                        pack_corner_p_pair(cp[2], cp[3]),
                    ],
                }))
            };
            let (Ok(q_track), Ok(q_thumb)) = (
                make_bar(bar.track(), track_rgba),
                make_bar(bar.thumb(), thumb_rgba),
            ) else {
                ctx.clip_chain_arena.truncate(cc_before);
                return ItemLowerResult::VelloOnly;
            };
            let mut bounds = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            let q_start = ctx.quads_arena.len();
            for q in [q_track, q_thumb].into_iter().flatten() {
                bounds = union_rect4(bounds, intersect_rect4(q.bounds, clip_phys));
                ctx.quads_arena.push(q);
            }
            if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
                bounds = [0.0; 4];
            }
            ItemLowerResult::PureSdf {
                bounds,
                glyph_fallbacks: 0,
                payload: SdfPayload::Scrollbar {
                    quads: q_start..ctx.quads_arena.len(),
                },
            }
        }
        DisplayPayload::Element { element, part } => {
            if !is_axis_aligned_positive {
                if matches!(part, ElementPart::ForegroundOnly) {
                    let mut gf = 0_u64;
                    let Some((fg_prims, fg_bounds)) = try_build_element_sdf_foreground(
                        element,
                        ctx.frame.caret_visible,
                        ctx.lcd_is_bgr,
                        ctx.is_linear_fp16,
                        world_phys,
                        false,
                        clip_phys,
                        ctx.ancestor_clips_tmp,
                        ctx.clip_dedup_floor,
                        ctx.clip_chain_arena,
                        ctx.palette,
                        ctx.atlas,
                        ctx.slug_cache,
                        ctx.quads_arena,
                        ctx.sprites_arena,
                        ctx.images_arena,
                        ctx.slugs_arena,
                        ctx.fg_prims_arena,
                        &mut gf,
                    ) else {
                        return ItemLowerResult::VelloOnly;
                    };
                    return ItemLowerResult::PureSdf {
                        bounds: fg_bounds,
                        glyph_fallbacks: gf as u32,
                        payload: SdfPayload::Element {
                            backdrop_prims: 0..0,
                            fg_prims,
                        },
                    };
                }
                let (backdrop_prims, backdrop_bounds) =
                    if element_has_visible_backdrop(element, pt, item) {
                        let Some((aq_range, ab)) = try_build_element_affine_backdrop(
                            element,
                            world_phys,
                            ctx.is_linear_fp16,
                            clip_phys,
                            ctx.ancestor_clips_tmp,
                            ctx.clip_dedup_floor,
                            ctx.clip_chain_arena,
                            ctx.palette,
                            pt,
                            item,
                            ctx.affine_quads_arena,
                        ) else {
                            return ItemLowerResult::VelloOnly;
                        };
                        let bp_start = ctx.backdrop_prims_arena.len();
                        for ai in aq_range {
                            ctx.backdrop_prims_arena.push(BackdropPrim::AffineQuad(ai));
                        }
                        (bp_start..ctx.backdrop_prims_arena.len(), ab)
                    } else {
                        (0..0, [0.0; 4])
                    };
                let has_fg = matches!(part, ElementPart::Full) && element_has_foreground(element);
                if !has_fg {
                    return ItemLowerResult::PureSdf {
                        bounds: backdrop_bounds,
                        glyph_fallbacks: 0,
                        payload: SdfPayload::Element {
                            backdrop_prims,
                            fg_prims: 0..0,
                        },
                    };
                }
                let mut gf = 0_u64;
                if let Some((fg_prims, fg_bounds)) = try_build_element_sdf_foreground(
                    element,
                    ctx.frame.caret_visible,
                    ctx.lcd_is_bgr,
                    ctx.is_linear_fp16,
                    world_phys,
                    false,
                    clip_phys,
                    ctx.ancestor_clips_tmp,
                    ctx.clip_dedup_floor,
                    ctx.clip_chain_arena,
                    ctx.palette,
                    ctx.atlas,
                    ctx.slug_cache,
                    ctx.quads_arena,
                    ctx.sprites_arena,
                    ctx.images_arena,
                    ctx.slugs_arena,
                    ctx.fg_prims_arena,
                    &mut gf,
                ) {
                    return ItemLowerResult::PureSdf {
                        bounds: union_rect4(backdrop_bounds, fg_bounds),
                        glyph_fallbacks: gf as u32,
                        payload: SdfPayload::Element {
                            backdrop_prims,
                            fg_prims,
                        },
                    };
                }
                if !backdrop_prims.is_empty() {
                    return ItemLowerResult::SplitSdfAndVello {
                        backdrop_bounds,
                        payload: SdfPayload::Element {
                            backdrop_prims,
                            fg_prims: 0..0,
                        },
                    };
                }
                return ItemLowerResult::VelloOnly;
            }

            if matches!(part, ElementPart::ForegroundOnly) {
                let mut gf = 0_u64;
                let Some((fg_prims, fg_bounds)) = try_build_element_sdf_foreground(
                    element,
                    ctx.frame.caret_visible,
                    ctx.lcd_is_bgr,
                    ctx.is_linear_fp16,
                    world_phys,
                    true,
                    clip_phys,
                    ctx.ancestor_clips_tmp,
                    ctx.clip_dedup_floor,
                    ctx.clip_chain_arena,
                    ctx.palette,
                    ctx.atlas,
                    ctx.slug_cache,
                    ctx.quads_arena,
                    ctx.sprites_arena,
                    ctx.images_arena,
                    ctx.slugs_arena,
                    ctx.fg_prims_arena,
                    &mut gf,
                ) else {
                    return ItemLowerResult::VelloOnly;
                };
                return ItemLowerResult::PureSdf {
                    bounds: fg_bounds,
                    glyph_fallbacks: gf as u32,
                    payload: SdfPayload::Element {
                        backdrop_prims: 0..0,
                        fg_prims,
                    },
                };
            }

            let sx = world_phys[0];
            let sy = world_phys[3];
            let tx = world_phys[4];
            let ty = world_phys[5];
            let sh_before = ctx.shadows_arena.len();
            let q_before = ctx.quads_arena.len();
            let Some((backdrop_prims, backdrop_bounds)) = try_build_element_sdf_backdrop(
                element,
                sx,
                sy,
                tx,
                ty,
                clip_phys,
                ctx.ancestor_clips_tmp,
                ctx.clip_dedup_floor,
                ctx.clip_chain_arena,
                ctx.palette,
                pt,
                item,
                ctx.shadows_arena,
                ctx.quads_arena,
                ctx.backdrop_prims_arena,
            ) else {
                return ItemLowerResult::VelloOnly;
            };
            if ctx.is_linear_fp16 {
                for q in &mut ctx.quads_arena[q_before..] {
                    // Mode 2.0 2-stop `in srgb` 渐变在着色器内先做预乘 sRGB 插值再解码线性，确保与 Tier-1 严格一致。
                    if !(q.extra[0] > 1.5 && q.extra[0] < 2.5) {
                        super::sdf_pipeline::linearize_srgb_rgb_in_place(&mut q.bg_color);
                        super::sdf_pipeline::linearize_srgb_rgb_in_place(&mut q.border_or_bg2);
                    }
                }
                for sh in &mut ctx.shadows_arena[sh_before..] {
                    super::sdf_pipeline::linearize_srgb_rgb_in_place(&mut sh.color);
                }
            }

            let has_fg = matches!(part, ElementPart::Full) && element_has_foreground(element);
            if !has_fg {
                return ItemLowerResult::PureSdf {
                    bounds: backdrop_bounds,
                    glyph_fallbacks: 0,
                    payload: SdfPayload::Element {
                        backdrop_prims,
                        fg_prims: 0..0,
                    },
                };
            }

            let mut gf = 0_u64;
            if let Some((fg_prims, fg_bounds)) = try_build_element_sdf_foreground(
                element,
                ctx.frame.caret_visible,
                ctx.lcd_is_bgr,
                ctx.is_linear_fp16,
                world_phys,
                true,
                clip_phys,
                ctx.ancestor_clips_tmp,
                ctx.clip_dedup_floor,
                ctx.clip_chain_arena,
                ctx.palette,
                ctx.atlas,
                ctx.slug_cache,
                ctx.quads_arena,
                ctx.sprites_arena,
                ctx.images_arena,
                ctx.slugs_arena,
                ctx.fg_prims_arena,
                &mut gf,
            ) {
                let combined = union_rect4(backdrop_bounds, fg_bounds);
                ItemLowerResult::PureSdf {
                    bounds: combined,
                    glyph_fallbacks: gf as u32,
                    payload: SdfPayload::Element {
                        backdrop_prims,
                        fg_prims,
                    },
                }
            } else {
                ItemLowerResult::SplitSdfAndVello {
                    backdrop_bounds,
                    payload: SdfPayload::Element {
                        backdrop_prims,
                        fg_prims: 0..0,
                    },
                }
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

#[inline]
fn rect_union(a: Rect, b: Rect) -> Rect {
    if b.width <= 0.0 || b.height <= 0.0 {
        return a;
    }
    if a.width <= 0.0 || a.height <= 0.0 {
        return b;
    }
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

#[inline]
fn rect_intersect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

#[cfg(test)]
#[path = "sdf_planner_tests.rs"]
mod tests;
