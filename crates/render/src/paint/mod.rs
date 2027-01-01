//! 场景绘制入口：把保留的绘制记录编码进后端无关 [`PaintSink`]（由原生 Tier-1 `SparseStrips` 与隔离层引擎直绘消费）。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按每条记录的平移与
//! 有效裁剪编码一次（ADR-0010 / ADR-0048）。记录重建与 damage 的产出在
//! [`records`]；滚动条几何同时供宿主命中测试使用；圆角形状、边框与外轮廓、
//! 多层/内阴影及背景渐变原语分别位于 [`shape`]、[`border`]、[`shadow`] 与 [`gradient`]。

mod blend;
mod border;
mod clip_stack;
#[cfg(feature = "gradients")]
mod gradient;
#[cfg(feature = "gradients")]
mod gradient_avg;
#[cfg(feature = "gradients")]
mod gradient_bands;
#[cfg(feature = "gradients")]
mod gradient_build;
#[cfg(feature = "gradients")]
mod gradient_overlay;
#[cfg(feature = "gradients")]
mod gradient_project;
#[cfg(feature = "gradients")]
mod gradient_radial;
#[cfg(feature = "gradients")]
mod gradient_stops;
#[cfg(feature = "gradients")]
mod gradient_subdiv;
#[cfg(feature = "effects")]
mod mask;
mod partial;
mod records;
mod scale;
mod scrollbar;
#[cfg(feature = "shadows")]
mod shadow;
mod shape;
mod sink;
pub(crate) mod superellipse;
mod text_effects;

#[cfg(feature = "effects")]
pub(crate) use mask::encode_mask_layer_offscreen;
#[cfg(feature = "effects")]
pub(crate) use partial::encode_span_range;
pub(crate) use partial::{
    PartialEncodePlan, encode_partial, plan_partial_encode, plan_partial_encode_for_phys_rects,
};
pub use partial::{planned_encode_ops, planned_encode_ops_for_target};
pub use records::{PaintCache, PaintStats};
pub use scrollbar::Scrollbar;
pub(crate) use scrollbar::{INSET as SCROLLBAR_INSET, RADIUS as SCROLLBAR_RADIUS};
pub(crate) use sink::{
    GlyphDrawError, PaintBrush, PaintFilter, PaintGlyphRun, PaintSink, PaintTextureRegion,
    font_embolden_logical_amount,
};

use std::collections::HashMap;

use vello_common::color::{AlphaColor, Srgb};
use vello_common::kurbo::{
    Affine, BezPath, Cap, Join, Point as KurboPoint, Rect as KurboRect, RoundedRect, Shape, Stroke,
};
use vello_common::peniko::{Fill, ImageQuality};

use zenui_style::cascade::{FontSmoothingVal, ImageRenderingVal, TextDecorationStyleVal};

use crate::gpu::{RenderError, RenderPalette, resolve_color};
use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::Rect;
use crate::scene::{
    DecorationKind, DisplayItem, DisplayPayload, EffectGroupKey, EffectId, ElementPart,
    PaintElement, PaintMatrix, PaintVisuals, ResolvedStyle, TextRun,
};
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

#[cfg(not(feature = "shadows"))]
use self::blend::FilterBlurCtx;
#[cfg(feature = "shadows")]
use self::blend::{FilterBlurCtx, clamp_filter_blur_sigma};
pub(crate) use self::blend::{ResolvedFilterSlot, resolve_bg_box, resolve_bg_box_checked};
pub(crate) use self::border::{effective_border_widths, outline_outer_corners};
use self::clip_stack::{ActiveClipStack, RawClipKind};
/// 单帧全部背景/蒙版图层累计允许展开的最大平铺瓦片预算，防止恶意超大盒或极细周期触发 CPU/GPU DoS。
pub(crate) const MAX_FRAME_BG_TILES: usize = 65_536;
pub(crate) use self::records::PaintFrame;
use self::scale::PaintScale;
use self::scrollbar::RADIUS;
pub(crate) use self::shape::{CornerRadii, build_rounded_rect_path};
use self::sink::PaintExternalImage;
pub(crate) use self::text_effects::disjoint_rect_union;
#[cfg(feature = "shadows")]
use self::text_effects::{TextShadowMask, paint_text_shadows};
use self::text_effects::{
    build_cutout_path, build_union_path, paint_text_decorations_and_selection,
};

/// 后台失活窗口下聚焦输入的柔化选区底色（中性灰、低对比度，不反转字色）。
pub(crate) const INACTIVE_WINDOW_SELECTION_BG: [u8; 4] = [128, 128, 128, 56];

/// 将轴对齐光标矩形吸附到物理像素网格并在设备像素空间夹紧内容盒右缘（单源供 Tier-0 SDF 与回退绘制管线共享，保证 0-LSB 严格一致）。
pub(crate) fn snap_axis_aligned_caret(
    caret: Rect,
    clamp_x: Option<(f32, f32)>,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
) -> [f32; 4] {
    let mut x0 = (caret.x * sx + tx).round();
    let w = (caret.width * sx).round().max(1.0);
    if let Some((min_x, max_x)) = clamp_x {
        let min_phys = (min_x * sx + tx).floor();
        let max_phys = (max_x * sx + tx).floor();
        if max_phys - min_phys >= w && x0 + w > max_phys {
            x0 = (max_phys - w).max(min_phys);
        }
    }
    let y0 = (caret.y * sy + ty).round();
    let y1 = (caret.bottom() * sy + ty).round().max(y0 + 1.0);
    [x0, y0, x0 + w, y1]
}

/// 一次主场景编码的字形回退与实际编码条目计数。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EncodeStats {
    pub(crate) glyph_fallbacks: u64,
    pub(crate) ops_encoded: u64,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn encode(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    max_filter_dims: (u32, u32),
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    hybrid_actions: Option<&[crate::gpu::HybridVelloAction]>,
    tile_budget: &mut usize,
    target: &mut impl PaintSink,
) -> Result<EncodeStats, RenderError> {
    let dl = &frame.display_list;
    if dl.effect_spans.is_empty() {
        return Ok(EncodeStats::default());
    }
    let scene_w = u32::from(target.width());
    let scene_h = u32::from(target.height());
    let mut glyph_fallbacks = 0;
    let mut ops_encoded = 0;
    let mut child_spans: Vec<Vec<u32>> = vec![Vec::new(); dl.effect_spans.len()];
    for (idx, span) in dl.effect_spans.iter().enumerate() {
        if let Some(parent) = span.parent_span {
            child_spans[parent as usize].push(idx as u32);
        }
    }
    let mut clip_stack = ActiveClipStack::new();
    encode_span(
        0,
        frame,
        Some(&child_spans),
        None,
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
        &mut glyph_fallbacks,
        &mut ops_encoded,
        tile_budget,
    )?;
    clip_stack.clear(target);
    target.reset_transform();
    target.set_fill_rule(Fill::NonZero);
    Ok(EncodeStats {
        glyph_fallbacks,
        ops_encoded,
    })
}

/// 将单个活跃 CSS `filter` 效果组的内部内容光栅化到离屏图集 slot 中（跳过祖先裁剪与本组 `clip-path`/`opacity`/`mix-blend-mode`）。
#[cfg(feature = "effects")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_filtered_span_offscreen(
    frame: &PaintFrame,
    child_spans: &[Vec<u32>],
    span_idx: u32,
    scale: f32,
    palette: RenderPalette,
    max_filter_dims: (u32, u32),
    slot_base_transform: Affine,
    slot_atlas_clip: KurboRect,
    resolved_filters: &HashMap<u32, ResolvedFilterSlot>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    tile_budget: &mut usize,
    target: &mut impl PaintSink,
) -> Result<u64, RenderError> {
    let dl = &frame.display_list;
    let span = dl.effect_spans[span_idx as usize];
    let eff = frame.property_trees.effects.get(span.effect_id);
    if eff.is_invisible() || span.item_start >= span.item_end {
        return Ok(0);
    }
    let scene_w = u32::from(target.width());
    let scene_h = u32::from(target.height());
    let mut glyph_fallbacks = 0;

    // 1. 通过 `ActiveClipStack` 固定底层硬矩形裁剪隔离本 slot：既跨 `clear()` 保持同图集相邻 slot 零串绘，
    //    又自动纳入 `with_filter_layer` 裁剪屏障，杜绝 S03 模糊阴影跨 slot 渗色或预模糊裁切。
    let mut clip_stack = ActiveClipStack::new();
    clip_stack.push_pinned_rect(target, slot_atlas_clip);

    // 2. 跳过祖先裁剪链（`<= eff.clip_id`）与本组自身 `clip-path`（`owner_effect == eff`）：
    //    自身 `overflow` 与全部后代裁剪在滤波前生效，本组 `clip-path`/`opacity`/`mix-blend-mode` 与祖先裁剪在滤波后施加。
    clip_stack.ignore_clip_ancestors(&frame.property_trees.clips, eff.clip_id);
    clip_stack.push_baked_effect(span.effect_id);

    // 3. 若本组内部存在未隔离的 `mix-blend-mode` 子树，`filter` 建立的层叠上下文已是隔离根，
    //    整张离屏 slot 初始为透明，天然满足 CSS Compositing 1 隔离语义。
    let mut ops_encoded = 0;
    encode_span_body(
        span_idx,
        frame,
        Some(child_spans),
        None,
        None,
        scale,
        palette,
        scene_w,
        scene_h,
        max_filter_dims,
        slot_base_transform,
        Some(slot_atlas_clip),
        resolved_filters,
        resolved_backdrops,
        &mut clip_stack,
        target,
        &mut glyph_fallbacks,
        &mut ops_encoded,
        tile_budget,
    )?;

    clip_stack.clear(target);
    clip_stack.pop_baked_effect(span.effect_id);
    clip_stack.pop_pinned(target);
    target.reset_transform();
    target.set_fill_rule(Fill::NonZero);
    Ok(glyph_fallbacks)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn encode_span(
    span_idx: u32,
    frame: &PaintFrame,
    child_spans: Option<&[Vec<u32>]>,
    partial: Option<&PartialEncodePlan>,
    hybrid_actions: Option<&[crate::gpu::HybridVelloAction]>,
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
    target: &mut impl PaintSink,
    glyph_fallbacks: &mut u64,
    ops_encoded: &mut u64,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    if partial.is_some_and(|p| !p.includes_span(span_idx)) {
        return Ok(());
    }
    let dl = &frame.display_list;
    let span = dl.effect_spans[span_idx as usize];
    let eff = frame.property_trees.effects.get(span.effect_id);
    if eff.is_invisible() || span.item_start >= span.item_end {
        return Ok(());
    }

    // 若本组已由 Render-Graph 离线滤波，直接在父场景贴回产物纹理并依次施加 `clip-path -> opacity -> mix-blend-mode` 与祖先裁剪。
    if let Some(slot) = resolved_filters.get(&span_idx) {
        let pt = &frame.property_trees;
        if offscreen_slot_clip.is_some() || !pt.clips.get(eff.clip_id).is_empty {
            *ops_encoded += 1;
            clip_stack.sync_to(
                target,
                &pt.clips,
                &pt.transforms,
                scale,
                base_transform,
                eff.clip_id,
            );
            let blend = blend::blend_mode_to_vello(eff.mix_blend_mode);
            let alpha = (eff.opacity < 1.0).then_some(eff.opacity);
            let need_layer = blend.is_some() || alpha.is_some();
            let mut pushed_clip_path = false;
            if need_layer {
                if let Some(cp) = &eff.clip_path {
                    let world = pt
                        .transforms
                        .world_with_offset(eff.transform_id, eff.local_offset);
                    let phys = base_transform * Affine::scale(f64::from(scale)) * world.to_kurbo();
                    target.set_transform(phys);
                    target.set_fill_rule(cp.fill_rule);
                    target.push_layer(Some(&cp.path), blend, alpha);
                    target.reset_transform();
                    target.set_fill_rule(Fill::NonZero);
                } else {
                    target.push_layer(None, blend, alpha);
                }
            } else if let Some(cp) = &eff.clip_path {
                let world = pt
                    .transforms
                    .world_with_offset(eff.transform_id, eff.local_offset);
                let phys = base_transform * Affine::scale(f64::from(scale)) * world.to_kurbo();
                target.set_transform(phys);
                target.set_fill_rule(cp.fill_rule);
                target.push_clip_path(&cp.path);
                target.reset_transform();
                target.set_fill_rule(Fill::NonZero);
                pushed_clip_path = true;
            }

            target.set_transform(base_transform * slot.composite_transform);
            target.reset_paint_transform();
            target.set_paint(PaintExternalImage {
                texture_id: slot.texture_id,
                region: PaintTextureRegion::Rect(slot.region),
                has_transparency: true,
                alpha: 1.0,
                quality: slot.quality,
            });
            target.fill_rect(&KurboRect::new(
                0.0,
                0.0,
                f64::from(slot.width),
                f64::from(slot.height),
            ));
            target.reset_transform();

            if need_layer {
                target.pop_layer();
            } else if pushed_clip_path {
                target.pop_clip();
            }
        }
        return Ok(());
    }

    // 处于视口外被 Render-Graph 剔除的离屏滤镜/蒙版/嵌套 Backdrop Root 组不直接回退未处理内容。
    if eff.needs_offscreen_slot() {
        return Ok(());
    }

    let pushed_layer = eff.needs_gpu_layer();
    let baked_clip = eff.clip_path_baked_by_layer();
    if pushed_layer {
        // 进入隔离图层前清空全部 `raw_clips`，防止祖先 `overflow` 误裁组内 `position: fixed` 后代。
        clip_stack.clear(target);
        let blend = blend::blend_mode_to_vello(eff.mix_blend_mode);
        let alpha = (eff.opacity < 1.0).then_some(eff.opacity);
        if let Some(cp) = &eff.clip_path {
            let world = frame
                .property_trees
                .transforms
                .world_with_offset(eff.transform_id, eff.local_offset);
            let phys = base_transform * Affine::scale(f64::from(scale)) * world.to_kurbo();
            target.set_transform(phys);
            target.set_fill_rule(cp.fill_rule);
            target.push_layer(Some(&cp.path), blend, alpha);
            target.reset_transform();
            target.set_fill_rule(Fill::NonZero);
        } else {
            target.push_layer(None, blend, alpha);
        }
        if baked_clip {
            clip_stack.push_baked_effect(span.effect_id);
        }
    }

    encode_span_body(
        span_idx,
        frame,
        child_spans,
        partial,
        hybrid_actions,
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
        glyph_fallbacks,
        ops_encoded,
        tile_budget,
    )?;

    if pushed_layer {
        clip_stack.clear(target);
        target.pop_layer();
        if baked_clip {
            clip_stack.pop_baked_effect(span.effect_id);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn encode_span_body(
    span_idx: u32,
    frame: &PaintFrame,
    child_spans: Option<&[Vec<u32>]>,
    partial: Option<&PartialEncodePlan>,
    hybrid_actions: Option<&[crate::gpu::HybridVelloAction]>,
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
    target: &mut impl PaintSink,
    glyph_fallbacks: &mut u64,
    ops_encoded: &mut u64,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let dl = &frame.display_list;
    let span = dl.effect_spans[span_idx as usize];
    let children: &[u32] = match (partial, child_spans) {
        (Some(p), _) => p.child_spans_of(span_idx),
        (None, Some(cs)) => &cs[span_idx as usize],
        (None, None) => &[],
    };
    let mut cursor = span.item_start;
    for &child_idx in children {
        let child = dl.effect_spans[child_idx as usize];
        partial::encode_item_range(
            cursor,
            child.item_start,
            frame,
            partial,
            hybrid_actions,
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
            glyph_fallbacks,
            ops_encoded,
            tile_budget,
        )?;
        encode_span(
            child_idx,
            frame,
            child_spans,
            partial,
            hybrid_actions,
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
            glyph_fallbacks,
            ops_encoded,
            tile_budget,
        )?;
        cursor = child.item_end;
    }
    partial::encode_item_range(
        cursor,
        span.item_end,
        frame,
        partial,
        hybrid_actions,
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
        glyph_fallbacks,
        ops_encoded,
        tile_budget,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn encode_item(
    item: &DisplayItem,
    force_foreground_only: bool,
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    scene_w: u32,
    scene_h: u32,
    max_filter_dims: (u32, u32),
    base_transform: Affine,
    offscreen_slot_clip: Option<KurboRect>,
    resolved_backdrops: &HashMap<EffectId, ResolvedFilterSlot>,
    clip_stack: &mut ActiveClipStack,
    target: &mut impl PaintSink,
    glyph_fallbacks: &mut u64,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let pt = &frame.property_trees;
    let clip_node = pt.clips.get(item.clip_id);
    // 离屏滤镜渲染期间由 `offscreen_slot_clip` 控制反向输入可见域，不被提前截断的祖先/视口裁剪短路。
    if offscreen_slot_clip.is_none() && clip_node.is_empty {
        return Ok(());
    }
    clip_stack.sync_to(
        target,
        &pt.clips,
        &pt.transforms,
        scale,
        base_transform,
        item.clip_id,
    );
    let world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let item_transform = base_transform * world_physical_transform(world, scale);
    if item_transform == Affine::IDENTITY {
        target.reset_transform();
    } else {
        target.set_transform(item_transform);
    }
    match &item.payload {
        DisplayPayload::Element { element, part } => {
            let blur_ctx = FilterBlurCtx::from_physical_affine(
                item_transform,
                scene_w,
                scene_h,
                max_filter_dims,
            );
            let visible_local_clip = match offscreen_slot_clip {
                Some(slot_rect) => inverse_map_rect_affine(item_transform, slot_rect),
                None => {
                    local_visible_clip_from_components(world.components(), clip_node.world_aabb)
                }
            };
            let effective_part = if force_foreground_only {
                ElementPart::ForegroundOnly
            } else {
                *part
            };
            let backdrop_slot = matches!(
                effective_part,
                ElementPart::Full | ElementPart::BackdropOnly
            )
            .then(|| {
                (pt.effects.get(item.effect_id).group_key
                    == EffectGroupKey::Element(element.paint_key))
                .then(|| resolved_backdrops.get(&item.effect_id))
                .flatten()
            })
            .flatten();
            paint_item(
                target,
                element,
                effective_part,
                frame.caret_visible,
                palette,
                glyph_fallbacks,
                glyph_scale_from_affine(item_transform),
                blur_ctx,
                clip_stack,
                base_transform,
                item_transform,
                visible_local_clip,
                backdrop_slot,
                tile_budget,
            )?;
        }
        DisplayPayload::Scrollbar(bar) => {
            paint_scrollbar_local(target, **bar, palette);
        }
    }
    target.reset_transform();
    Ok(())
}

/// glifo 会把无斜切的等比正缩放吸收进字号；彩色字形的能力判断使用同一
/// 个有效字号，图集上限与位图选择才不会在 DPI 缩放下错位。
fn glyph_scale_from_affine(phys: Affine) -> f32 {
    let [a, b, c, d, _, _] = phys.as_coeffs();
    let uniform = a > 0.0 && (a - d).abs() < 1e-6 && b.abs() < 1e-6 && c.abs() < 1e-6;
    if uniform { a as f32 } else { 1.0 }
}

/// 计算元素自身非 `visible` 的 `overflow-x`/`overflow-y` 内边距盒裁剪几何（含 `scrollbar-gutter` 槽宽扣除）。
fn self_overflow_clip_kind(
    rect: KurboRect,
    border_widths: [f32; 4],
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&crate::scene::PaintVisuals>,
) -> Option<(Option<RawClipKind>, RawClipKind)> {
    let clip_x = style.effective_overflow_x().clips();
    let clip_y = style.effective_overflow_y().clips();
    if !clip_x && !clip_y {
        return None;
    }
    let (gl, gr) = crate::scene::scrollbar_gutter_insets(style, visuals);
    let b_right = border_widths[1] + gr;
    let b_left = border_widths[3] + gl;
    let pad_box = shape::inset_rect(
        rect,
        f64::from(border_widths[0]),
        f64::from(b_right),
        f64::from(border_widths[2]),
        f64::from(b_left),
    );
    Some(if clip_x && clip_y {
        let (pad_corners, pad_clamped) = corners.inset_clamped(
            f64::from(border_widths[0]),
            f64::from(b_right),
            f64::from(border_widths[2]),
            f64::from(b_left),
            pad_box.width(),
            pad_box.height(),
        );
        let outer = (pad_clamped && !corners.is_zero())
            .then(|| RawClipKind::Path(shape::build_rounded_rect_path(rect, corners)));
        let inner = if pad_corners.is_zero() {
            RawClipKind::Rect(pad_box)
        } else {
            RawClipKind::Path(shape::build_rounded_rect_path(pad_box, pad_corners))
        };
        (outer, inner)
    } else {
        let r = if clip_x {
            KurboRect::new(pad_box.x0, pad_box.y0 - 1e6, pad_box.x1, pad_box.y1 + 1e6)
        } else {
            KurboRect::new(pad_box.x0 - 1e6, pad_box.y0, pad_box.x1 + 1e6, pad_box.y1)
        };
        (None, RawClipKind::Rect(r))
    })
}

/// 供 `gradient.rs` 与纯色 `background-clip: text` 直接压入元素自身内边距盒裁剪，返回压入层数。
pub(super) fn push_self_overflow_clip(
    target: &mut impl PaintSink,
    rect: KurboRect,
    border_widths: [f32; 4],
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&crate::scene::PaintVisuals>,
) -> usize {
    let Some((outer, inner)) =
        self_overflow_clip_kind(rect, border_widths, corners, style, visuals)
    else {
        return 0;
    };
    let mut pushed = 0usize;
    for kind in outer.into_iter().chain(std::iter::once(inner)) {
        match &kind {
            RawClipKind::Rect(r) => target.push_clip_rect(r),
            RawClipKind::Path(p) => target.push_clip_path(p),
        }
        pushed += 1;
    }
    pushed
}

#[allow(clippy::too_many_arguments)]
fn paint_item(
    target: &mut impl PaintSink,
    element: &PaintElement,
    part: ElementPart,
    caret_visible: bool,
    palette: RenderPalette,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
    blur_ctx: FilterBlurCtx,
    clip_stack: &mut ActiveClipStack,
    base_transform: Affine,
    item_transform: Affine,
    visible_local_clip: Option<KurboRect>,
    backdrop_slot: Option<&ResolvedFilterSlot>,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let rect = logical_rect(element.rect);
    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let corners = CornerRadii::resolve(style, visuals, rect);
    let border_widths = border::effective_border_widths(element.visual, style, visuals);
    let paint_scale = PaintScale::from_affine(item_transform);

    let draw_backdrop = matches!(part, ElementPart::Full | ElementPart::BackdropOnly);
    let draw_foreground = matches!(part, ElementPart::Full | ElementPart::ForegroundOnly);

    if draw_backdrop {
        // 1. 外阴影（位于背景与 backdrop-filter 之下，边框盒内挖空）
        #[cfg(feature = "shadows")]
        shadow::paint_outer_shadows(
            target,
            rect,
            corners,
            style,
            visuals,
            blur_ctx,
            clip_stack,
            item_transform,
        );
        #[cfg(not(feature = "shadows"))]
        let _ = blur_ctx;

        // 1b. CSS `backdrop-filter`（位于外阴影之后、自身背景之前，裁剪至圆角边框盒）
        #[cfg(feature = "effects")]
        if let Some(bd_slot) = backdrop_slot {
            mask::paint_backdrop_slot(
                target,
                rect,
                corners,
                base_transform,
                item_transform,
                bd_slot,
            );
        }
        #[cfg(not(feature = "effects"))]
        let _ = (backdrop_slot, base_transform);

        // 2. 背景底色与多图层渐变
        let bg_color = resolve_background_color(element, style, palette);
        #[cfg(feature = "gradients")]
        {
            let text_mask_bounds = logical_rect(element.bounds);
            gradient::paint_background_layers(
                target,
                rect,
                border_widths,
                element.padding,
                corners,
                bg_color,
                style,
                visuals,
                visible_local_clip,
                paint_scale,
                item_transform,
                !element.text.is_empty(),
                text_mask_bounds,
                tile_budget,
                |mask_scene| {
                    mask_scene.set_paint(AlphaColor::<Srgb>::WHITE);
                    for run in element.text.iter() {
                        glyphs_offset(
                            mask_scene,
                            run,
                            0.0,
                            0.0,
                            glyph_fallbacks,
                            glyph_scale,
                            item_transform,
                        );
                    }
                },
            );
        }
        #[cfg(not(feature = "gradients"))]
        {
            let _ = tile_budget;
            let text_mask_bounds = logical_rect(element.bounds);
            paint_solid_background_only(
                target,
                rect,
                border_widths,
                element.padding,
                corners,
                bg_color,
                style,
                visuals,
                visible_local_clip,
                paint_scale,
                item_transform,
                !element.text.is_empty(),
                text_mask_bounds,
                |mask_scene| {
                    mask_scene.set_paint(AlphaColor::<Srgb>::WHITE);
                    for run in element.text.iter() {
                        glyphs_offset(
                            mask_scene,
                            run,
                            0.0,
                            0.0,
                            glyph_fallbacks,
                            glyph_scale,
                            item_transform,
                        );
                    }
                },
            );
        }

        // 3. `inset` 内阴影（位于背景之上、边框之下，裁剪至 padding box）
        #[cfg(feature = "shadows")]
        shadow::paint_inset_shadows(
            target,
            rect,
            border_widths,
            corners,
            style,
            visuals,
            blur_ctx,
            clip_stack,
            item_transform,
        );

        // 4. CSS 标准内缩边框
        border::paint_border(
            target,
            rect,
            element.visual,
            corners,
            style,
            visuals,
            visible_local_clip,
            paint_scale,
            item_transform,
            palette,
        );
    }

    if !draw_foreground {
        return Ok(());
    }

    // 5. 空 `<checkbox checked />` 的原生 `accent-color` 勾选指示块（携带子元素时由子元素自行渲染）。
    if element.checkbox_native_indicator {
        let accent = visuals.map_or(palette.accent, |v| {
            v.accent_color.resolve_with_current(
                text_paint(element, style, palette),
                || palette.accent,
                resolve_color,
            )
        });
        let inset = 4.0;
        fill(
            target,
            KurboRect::new(
                rect.x0 + inset,
                rect.y0 + inset,
                rect.x1 - inset,
                rect.y1 - inset,
            ),
            accent,
        );
    }

    // 6. 图标与图像叶节点
    if let Some(icon) = &element.icon {
        paint_icon(
            target,
            item_transform,
            icon,
            element,
            style,
            visuals,
            palette,
        );
    }
    if let Some(image) = &element.image {
        paint_image(target, image, style, visuals, palette);
    }

    // 7. 文本背景选区、装饰线、阴影、字形与内联 caret（在元素自身内边距盒裁剪下绘制）。
    let placeholder_override = element
        .is_placeholder_text
        .then(|| visuals.and_then(|v| v.placeholder_visual.as_ref()))
        .flatten();
    let placeholder_opacity = placeholder_override.map_or(1.0, |ph| ph.opacity.clamp(0.0, 1.0));
    let base_text_rgba = text_paint(element, style, palette);
    let text_rgba = placeholder_override
        .and_then(|ph| ph.color)
        .map_or(base_text_rgba, resolve_color);
    let placeholder_bg = placeholder_override
        .and_then(|ph| ph.background_color.as_ref())
        .map(|bg| bg.resolve_with_current(text_rgba, || text_rgba, resolve_color));
    let active_caret = caret_visible.then_some(element.caret).flatten();
    let pushed_self_clips = if (!element.decorations.is_empty()
        || !element.propagated_decorations.is_empty()
        || !element.text.is_empty()
        || placeholder_bg.is_some()
        || active_caret.is_some())
        && let Some((outer, inner)) =
            self_overflow_clip_kind(rect, border_widths, corners, style, visuals)
    {
        let mut n = 0usize;
        for kind in outer.into_iter().chain(std::iter::once(inner)) {
            clip_stack.push_ephemeral(target, item_transform, kind, Fill::NonZero);
            n += 1;
        }
        target.set_transform(item_transform);
        n
    } else {
        0
    };
    let resolve_primary_dec_color = |cur_text: [u8; 4]| -> [u8; 4] {
        visuals.map_or(cur_text, |v| {
            v.text_decoration_color
                .resolve_with_current(cur_text, || cur_text, resolve_color)
        })
    };
    let dec_color = placeholder_override.map_or_else(
        || resolve_primary_dec_color(text_rgba),
        |ph| {
            ph.text_decoration_color.resolve_with_current(
                text_rgba,
                || resolve_primary_dec_color(text_rgba),
                resolve_color,
            )
        },
    );
    let dec_style = placeholder_override
        .and_then(|ph| ph.text_decoration_style)
        .unwrap_or_else(|| {
            visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style)
        });
    let sel_mode = element.selection_paint;
    let active_sel = (!element.is_placeholder_text
        && sel_mode == crate::scene::SelectionPaintMode::Active)
        .then(|| visuals.and_then(|v| v.selection_visual.as_ref()))
        .flatten();
    let sel_text_rgba = active_sel
        .and_then(|s| s.color)
        .map_or(text_rgba, resolve_color);
    let selection_bg = match sel_mode {
        crate::scene::SelectionPaintMode::Hidden => [0, 0, 0, 0],
        crate::scene::SelectionPaintMode::InactiveWindow => INACTIVE_WINDOW_SELECTION_BG,
        crate::scene::SelectionPaintMode::Active => active_sel
            .and_then(|s| s.background_color.as_ref())
            .map_or(palette.selection, |bg| {
                bg.resolve_with_current(sel_text_rgba, || palette.selection, resolve_color)
            }),
    };
    let mut selection_rects: Vec<KurboRect> = Vec::new();
    for (kind, decoration) in &element.decorations {
        let dec_rect = logical_rect(*decoration);
        match kind {
            DecorationKind::Selection if sel_mode != crate::scene::SelectionPaintMode::Hidden => {
                selection_rects.push(dec_rect);
            }
            DecorationKind::PreeditUnderline => fill(target, dec_rect, palette.accent),
            _ => {}
        }
    }
    let visible_sel_clip = visible_local_clip.map(|vc| vc.inflate(2.0, 2.0));
    let visible_selection_rects: Vec<KurboRect> = match visible_sel_clip {
        Some(vc) => selection_rects
            .iter()
            .filter_map(|&r| {
                let inter = r.intersect(vc);
                (inter.width() > 0.0 && inter.height() > 0.0).then_some(inter)
            })
            .collect(),
        None => selection_rects.clone(),
    };
    if selection_bg[3] > 0
        && let Some(sel_bg_union) = build_union_path(&visible_selection_rects)
    {
        target.set_paint(color(selection_bg));
        target.fill_path(&sel_bg_union);
    }
    let active_sel = active_sel.filter(|_| !selection_rects.is_empty());

    let ph_layer =
        placeholder_override.is_some() && placeholder_opacity > 0.0 && placeholder_opacity < 1.0;
    if placeholder_override.is_none() || placeholder_opacity > 0.0 {
        if ph_layer {
            target.push_opacity_layer(placeholder_opacity);
        }
        if let Some(bg) = placeholder_bg
            && bg[3] > 0
        {
            let top = f64::from(border_widths[0]) + f64::from(element.padding[0]);
            let right = f64::from(border_widths[1]) + f64::from(element.padding[1]);
            let bottom = f64::from(border_widths[2]) + f64::from(element.padding[2]);
            let left = f64::from(border_widths[3]) + f64::from(element.padding[3]);
            let content = shape::inset_rect(rect, top, right, bottom, left);
            if content.width() > 0.0 && content.height() > 0.0 {
                let (c_corners, c_clamped) = corners.inset_clamped(
                    top,
                    right,
                    bottom,
                    left,
                    content.width(),
                    content.height(),
                );
                blend::fill_bg_box_checked(
                    target, rect, corners, content, c_corners, c_clamped, bg,
                );
            }
        }
        paint_text_decorations_and_selection(
            target,
            element,
            style,
            visuals,
            placeholder_override,
            active_sel,
            &selection_rects,
            text_rgba,
            sel_text_rgba,
            dec_color,
            dec_style,
            visible_local_clip,
            paint_scale,
            palette,
        );

        // 8. 文本阴影与字形 run（支持 `background-clip: text`、`::placeholder` 与 `::selection` 覆写）
        if !element.text.is_empty() {
            #[cfg(feature = "shadows")]
            {
                let active_shadows = if let Some(ph) = placeholder_override
                    && ph.text_shadows_explicit
                {
                    ph.text_shadows.as_deref()
                } else {
                    visuals.and_then(|v| v.text_shadows.as_deref())
                };
                let sel_shadow_override = active_sel.is_some_and(|s| s.text_shadows_explicit);
                let base_shadow_mask = if sel_shadow_override {
                    TextShadowMask::Exclude(&selection_rects, logical_rect(element.bounds))
                } else {
                    TextShadowMask::All
                };
                paint_text_shadows(
                    target,
                    &element.text,
                    active_shadows,
                    base_shadow_mask,
                    visible_local_clip,
                    blur_ctx,
                    clip_stack,
                    item_transform,
                    glyph_fallbacks,
                    glyph_scale,
                );
                if let Some(sel_shadows) = active_sel
                    .filter(|s| s.text_shadows_explicit)
                    .and_then(|s| s.text_shadows.as_deref())
                {
                    paint_text_shadows(
                        target,
                        &element.text,
                        Some(sel_shadows),
                        TextShadowMask::Include(&selection_rects),
                        visible_local_clip,
                        blur_ctx,
                        clip_stack,
                        item_transform,
                        glyph_fallbacks,
                        glyph_scale,
                    );
                }
            }
            let selection_fg = active_sel.and_then(|s| s.color);
            let sel_cutout = selection_fg.and_then(|_| {
                // `Fill::EvenOdd` 镂空不相交分解后的选区矩形，避免正常字形留下抗锯齿暗边或重叠区奇偶回翻。
                build_cutout_path(logical_rect(element.bounds), &visible_selection_rects)
            });
            if let Some(inverse) = &sel_cutout {
                target.set_fill_rule(Fill::EvenOdd);
                target.push_clip_path(inverse);
                target.set_fill_rule(Fill::NonZero);
            }
            if text_rgba[3] > 0 {
                target.set_paint(color(text_rgba));
                for run in element.text.iter() {
                    glyphs_offset(
                        target,
                        run,
                        0.0,
                        0.0,
                        glyph_fallbacks,
                        glyph_scale,
                        item_transform,
                    );
                }
            }
            if sel_cutout.is_some() {
                target.pop_clip();
            }
            if let Some(sel_fg) = selection_fg
                && let Some(sel_union) = build_union_path(&visible_selection_rects)
            {
                let sel_rgba = resolve_color(sel_fg);
                if sel_rgba[3] > 0 {
                    target.push_clip_path(&sel_union);
                    target.set_paint(color(sel_rgba));
                    for run in element.text.iter() {
                        glyphs_offset(
                            target,
                            run,
                            0.0,
                            0.0,
                            glyph_fallbacks,
                            glyph_scale,
                            item_transform,
                        );
                    }
                    target.pop_clip();
                }
            }
        }
        if ph_layer {
            target.pop_layer();
        }
    }
    // 内联 caret：位于自身 `overflow` 裁剪与所属 `EffectNode` 组内，随变换与层叠顺序自然参与合成；
    // 轴对齐变换下与 SDF 管线共用物理像素吸附，保证任意 DPI 下边缘锐利且 0-LSB 一致。
    if let Some(caret) = active_caret {
        let caret_current = style
            .text_color()
            .map(resolve_color)
            .unwrap_or(palette.caret);
        let caret_rgba = visuals.map_or(caret_current, |v| {
            v.caret_color
                .resolve_with_current(caret_current, || caret_current, resolve_color)
        });
        if caret_rgba[3] > 0 {
            target.set_paint(color(caret_rgba));
            let [a, b, c, d, tx, ty] = item_transform.as_coeffs();
            if b.abs() <= 1e-5 && c.abs() <= 1e-5 && a > 0.0 && d > 0.0 {
                let snapped = snap_axis_aligned_caret(
                    caret,
                    element.caret_clamp_x,
                    a as f32,
                    d as f32,
                    tx as f32,
                    ty as f32,
                );
                let snapped_local = KurboRect::new(
                    (f64::from(snapped[0]) - tx) / a,
                    (f64::from(snapped[1]) - ty) / d,
                    (f64::from(snapped[2]) - tx) / a,
                    (f64::from(snapped[3]) - ty) / d,
                );
                target.fill_rect(&snapped_local);
            } else {
                target.fill_rect(&logical_rect(caret));
            }
        }
    }
    for _ in 0..pushed_self_clips {
        clip_stack.pop_ephemeral(target);
    }

    // 8. 外轮廓（CSS 2.2 Appendix E 末步，不受自身内边距盒 `overflow` 裁剪）。
    border::paint_outline(
        target,
        rect,
        corners,
        style,
        visuals,
        visible_local_clip,
        paint_scale,
        item_transform,
        palette,
    );
    Ok(())
}

fn local_visible_clip_from_components(
    [a, b, c, d, tx, ty]: [f32; 6],
    clip: Rect,
) -> Option<KurboRect> {
    let xf = Affine::new([
        f64::from(a),
        f64::from(b),
        f64::from(c),
        f64::from(d),
        f64::from(tx),
        f64::from(ty),
    ]);
    let det = xf.determinant();
    if !det.is_finite() || det == 0.0 {
        return None;
    }
    let inv = xf.inverse();
    if !inv.is_finite() {
        return None;
    }
    let c_rect = logical_rect(clip);
    let pts = [
        inv * KurboPoint::new(c_rect.x0, c_rect.y0),
        inv * KurboPoint::new(c_rect.x1, c_rect.y0),
        inv * KurboPoint::new(c_rect.x0, c_rect.y1),
        inv * KurboPoint::new(c_rect.x1, c_rect.y1),
    ];
    let min_x = pts.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let min_y = pts.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let max_x = pts.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let max_y = pts.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    if min_x.is_finite()
        && min_y.is_finite()
        && max_x.is_finite()
        && max_y.is_finite()
        && (max_x - min_x).is_finite()
        && (max_y - min_y).is_finite()
    {
        Some(KurboRect::new(min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

fn world_physical_transform(world: PaintMatrix, scale: f32) -> Affine {
    if world.is_identity() && (scale - 1.0).abs() < f32::EPSILON {
        return Affine::IDENTITY;
    }
    let [a, b, c, d, tx, ty] = world.components().map(f64::from);
    let s = f64::from(scale);
    Affine::new([a * s, b * s, c * s, d * s, tx * s, ty * s])
}

fn paint_scrollbar_local(target: &mut impl PaintSink, bar: Scrollbar, palette: RenderPalette) {
    let (thumb_rgba, track_rgba) = bar
        .colors()
        .unwrap_or((palette.scrollbar_thumb, palette.scrollbar_track));
    if track_rgba[3] > 0 {
        target.set_paint(color(track_rgba));
        target.fill_path(&rounded_path(logical_rect(bar.track()), RADIUS));
    }
    if thumb_rgba[3] > 0 {
        target.set_paint(color(thumb_rgba));
        target.fill_path(&rounded_path(logical_rect(bar.thumb()), RADIUS));
    }
}

fn text_paint(_element: &PaintElement, style: ResolvedStyle, palette: RenderPalette) -> [u8; 4] {
    style.text_color().map_or(palette.text, resolve_color)
}

fn resolve_background_color(
    _element: &PaintElement,
    style: ResolvedStyle,
    _palette: RenderPalette,
) -> Option<[u8; 4]> {
    style.background().map(resolve_color)
}

/// 绘制一个图标叶节点：路径按内容盒等比放置，支持显式 `fill`/`stroke` 覆盖，默认继承文本色。
fn paint_icon(
    target: &mut impl PaintSink,
    item_transform: Affine,
    icon: &IconElement,
    _element: &PaintElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
) {
    let scale = icon.scale();
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let base_color = style.text_color().map_or(palette.text, resolve_color);
    let fill_override = visuals.map_or(&super::scene::IconPaint::Unset, |v| &v.fill);
    let stroke_override = visuals.map_or(&super::scene::IconPaint::Unset, |v| &v.stroke);
    let fill_paint = fill_override.resolve_with_current(base_color, resolve_color);
    let stroke_paint = stroke_override.resolve_with_current(base_color, resolve_color);
    let fill_explicit = !matches!(fill_override, super::scene::IconPaint::Unset);
    let stroke_explicit = !matches!(stroke_override, super::scene::IconPaint::Unset);
    let stroke_width = icon.stroke_width();
    let design_stroke = f64::from(icon.stroke());
    let stroke_style = Stroke::new(design_stroke)
        .with_caps(Cap::Round)
        .with_join(Join::Round);
    let rect = icon.rect();
    let side = crate::icon::ICON_DESIGN_SIZE * scale;
    let origin_x = rect.x + (rect.width - side) / 2.0;
    let origin_y = rect.y + (rect.height - side) / 2.0;
    let icon_transform = item_transform
        * Affine::translate((f64::from(origin_x), f64::from(origin_y)))
        * Affine::scale(f64::from(scale));
    let half = stroke_width / 2.0;
    target.push_clip_rect(&logical_rect(Rect::new(
        rect.x - half,
        rect.y - half,
        rect.width + half * 2.0,
        rect.height + half * 2.0,
    )));
    target.set_transform(icon_transform);
    for path in icon.shape().paths() {
        let bezier = path.design_bez_path();
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        if should_fill
            && let Some(fp) = fill_paint
            && fp[3] > 0
        {
            target.set_paint(color(fp));
            target.fill_path(bezier);
        }
        if should_stroke
            && design_stroke > 0.0
            && let Some(sp) = stroke_paint
            && sp[3] > 0
        {
            target.set_paint(color(sp));
            target.set_stroke(stroke_style.clone());
            target.stroke_path(bezier);
        }
    }
    target.set_transform(item_transform);
    target.pop_clip();
}

/// 绘制一个图像叶节点：裁剪到内容盒与逐角/椭圆圆角，并遵循 `image-rendering` 采样策略。
fn paint_image(
    target: &mut impl PaintSink,
    image: &ImageElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
) {
    let content = image.content_rect();
    let clip = logical_rect(content);
    let corners = CornerRadii::resolve(style, visuals, clip);
    let has_radius = !corners.is_zero();
    if has_radius {
        target.push_clip_path(&build_rounded_rect_path(clip, corners));
    } else {
        target.push_clip_rect(&clip);
    }
    if let Some(asset) = image.asset()
        && !image.is_placeholder()
    {
        let handle = asset.handle();
        let dest = image.rect();
        let geometry = intersect_rect(dest, content);
        if geometry.width > 0.0 && geometry.height > 0.0 {
            let transform = Affine::translate((f64::from(dest.x), f64::from(dest.y)))
                * Affine::scale_non_uniform(
                    f64::from(dest.width) / f64::from(handle.width()),
                    f64::from(dest.height) / f64::from(handle.height()),
                );
            let quality = match visuals.map_or(ImageRenderingVal::Auto, |v| v.image_rendering) {
                ImageRenderingVal::Pixelated | ImageRenderingVal::CrispEdges => ImageQuality::Low,
                ImageRenderingVal::Auto => ImageQuality::Medium,
            };
            target.set_paint_transform(transform);
            target.set_paint(PaintExternalImage {
                texture_id: handle.id(),
                region: PaintTextureRegion::Full,
                has_transparency: asset.has_transparency(),
                alpha: 1.0,
                quality,
            });
            target.fill_rect(&logical_rect(geometry));
            target.reset_paint_transform();
        }
    } else {
        let paint = palette.control;
        if has_radius {
            target.set_paint(color(paint));
            target.fill_path(&build_rounded_rect_path(clip, corners));
        } else {
            fill(target, clip, paint);
        }
        target.set_paint(color(palette.border));
        target.set_stroke(Stroke::new(1.0));
        if has_radius {
            target.stroke_path(&build_rounded_rect_path(clip, corners));
        } else {
            target.stroke_rect(&clip);
        }
    }
    target.pop_clip();
}

fn intersect_rect(left: Rect, right: Rect) -> Rect {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let right_edge = left.right().min(right.right());
    let bottom = left.bottom().min(right.bottom());
    Rect::new(x, y, (right_edge - x).max(0.0), (bottom - y).max(0.0))
}

fn glyph_run_params(run: &TextRun) -> PaintGlyphRun<'_> {
    let (hint, aliased) = match run.font_smoothing() {
        FontSmoothingVal::Auto | FontSmoothingVal::SubpixelAntialiased => (true, false),
        FontSmoothingVal::Antialiased => (false, false),
        FontSmoothingVal::None => (false, true),
    };
    let raw_skew = run.skew_degrees();
    let skew_tan = if raw_skew.is_finite() && raw_skew != 0.0 {
        let clamped = raw_skew.clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG);
        let tan = f64::from(clamped).to_radians().tan();
        tan.is_finite().then_some(tan)
    } else {
        None
    };
    PaintGlyphRun {
        font: run.font(),
        font_size: run.font_size(),
        normalized_coords: run.normalized_coords(),
        hint,
        skew_tan,
        embolden: run.embolden(),
        aliased,
    }
}

/// 在批量 `fill_glyphs` 报 [`GlyphDrawError`] 时仅对跳过字形补确定性占位标记，避免重绘正常字形产生二次叠加。
#[allow(clippy::too_many_arguments)]
fn paint_skipped_glyph_fallbacks(
    target: &mut impl PaintSink,
    run: &TextRun,
    slice: &[crate::scene::PositionedGlyph],
    positioned: &[glifo::Glyph],
    offset_x: f32,
    offset_y: f32,
    item_transform: Affine,
    params: &PaintGlyphRun<'_>,
    error: GlyphDrawError,
    glyph_fallbacks: &mut u64,
) {
    let first = error.first_skipped_index;
    if let Some(glyph) = slice.get(first) {
        paint_glyph_fallback(target, run, *glyph, offset_x, offset_y);
    }
    if error.skipped_count > 1 && first + 1 < positioned.len() {
        let mut skipped_rel = Vec::new();
        target.probe_skipped_glyphs(
            item_transform,
            params,
            &positioned[first + 1..],
            error.skipped_count - 1,
            &mut skipped_rel,
        );
        for rel in skipped_rel {
            if let Some(glyph) = slice.get(first + 1 + rel) {
                paint_glyph_fallback(target, run, *glyph, offset_x, offset_y);
            }
        }
    }
    *glyph_fallbacks += error.skipped_count as u64;
}

/// 绘制一个字形 run（可附加阴影偏移），并把无法绘制的字形替换成确定性标记。
#[allow(clippy::too_many_arguments)]
pub(super) fn glyphs_offset(
    target: &mut impl PaintSink,
    run: &TextRun,
    offset_x: f32,
    offset_y: f32,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
    item_transform: Affine,
) {
    if run.font_size() <= 0.0 {
        return;
    }
    let to_glifo = |glyph: &crate::scene::PositionedGlyph| glifo::Glyph {
        id: glyph.id,
        x: glyph.x + offset_x,
        y: glyph.y + offset_y,
    };
    let format = run.color_glyph_format();
    if format == crate::ColorGlyphFormat::Monochrome {
        let glyphs: Vec<glifo::Glyph> = run.glyphs().iter().map(to_glifo).collect();
        let params = glyph_run_params(run);
        if let Err(error) = target.fill_glyphs(&params, &glyphs) {
            paint_skipped_glyph_fallbacks(
                target,
                run,
                run.glyphs(),
                &glyphs,
                offset_x,
                offset_y,
                item_transform,
                &params,
                error,
                glyph_fallbacks,
            );
        }
        return;
    }
    let capabilities =
        crate::text::ColorGlyphCapabilities::new(run.font(), run.font_size() * glyph_scale);
    let slice = run.glyphs();
    let params = glyph_run_params(run);
    let mut start = 0usize;
    while start < slice.len() {
        if let Some(capabilities) = capabilities.as_ref()
            && capabilities.replace_with_marker(slice[start].id)
        {
            paint_glyph_fallback(target, run, slice[start], offset_x, offset_y);
            *glyph_fallbacks += 1;
            start += 1;
            continue;
        }
        let mut end = start + 1;
        if let Some(capabilities) = capabilities.as_ref() {
            while end < slice.len() && !capabilities.replace_with_marker(slice[end].id) {
                end += 1;
            }
        } else {
            end = slice.len();
        }
        let batch: Vec<glifo::Glyph> = slice[start..end].iter().map(to_glifo).collect();
        if let Err(error) = target.fill_glyphs(&params, &batch) {
            paint_skipped_glyph_fallbacks(
                target,
                run,
                &slice[start..end],
                &batch,
                offset_x,
                offset_y,
                item_transform,
                &params,
                error,
                glyph_fallbacks,
            );
        }
        start = end;
    }
}

fn paint_glyph_fallback(
    target: &mut impl PaintSink,
    run: &TextRun,
    glyph: crate::scene::PositionedGlyph,
    offset_x: f32,
    offset_y: f32,
) {
    let size = run.font_size().max(1.0);
    let advance = glyph.advance.max(size * 0.25);
    let inset = (advance * 0.12).min(size * 0.12);
    let left = glyph.x + offset_x + inset;
    let right = glyph.x + offset_x + advance - inset;
    let top = run.baseline() + offset_y - size * 0.72;
    let bottom = run.baseline() + offset_y + size * 0.12;
    if right <= left || bottom <= top {
        return;
    }
    let rect = KurboRect::new(
        f64::from(left),
        f64::from(top),
        f64::from(right),
        f64::from(bottom),
    );
    target.set_stroke(Stroke::new(f64::from((size * 0.08).clamp(1.0, 2.0))));
    target.stroke_rect(&rect);
    let mut diagonal = BezPath::new();
    diagonal.move_to((rect.x0, rect.y1));
    diagonal.line_to((rect.x1, rect.y0));
    target.stroke_path(&diagonal);
}

pub(super) fn fill(target: &mut impl PaintSink, rect: KurboRect, paint: [u8; 4]) {
    target.set_paint(color(paint));
    target.fill_rect(&rect);
}

fn rounded_path(rect: KurboRect, radius: f32) -> BezPath {
    RoundedRect::from_rect(rect, f64::from(radius)).to_path(0.1)
}

pub(super) fn with_opacity(paint: [u8; 4], opacity: f32) -> [u8; 4] {
    let alpha = (f32::from(paint[3]) * opacity).clamp(0.0, 255.0).round() as u8;
    [paint[0], paint[1], paint[2], alpha]
}

pub(super) fn logical_rect(rect: Rect) -> KurboRect {
    KurboRect::new(
        f64::from(rect.x),
        f64::from(rect.y),
        f64::from(rect.right()),
        f64::from(rect.bottom()),
    )
}

/// 将离屏 slot 矩形经 `item_transform.inverse()` 映射回元素本地空间，用于避免渐变瓦片被视口提前裁掉。
pub(super) fn inverse_map_rect_affine(
    item_transform: Affine,
    rect: KurboRect,
) -> Option<KurboRect> {
    let inv = item_transform.inverse();
    if !inv.is_finite() {
        return None;
    }
    let corners = [
        inv * KurboPoint::new(rect.x0, rect.y0),
        inv * KurboPoint::new(rect.x1, rect.y0),
        inv * KurboPoint::new(rect.x0, rect.y1),
        inv * KurboPoint::new(rect.x1, rect.y1),
    ];
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for p in corners {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    (x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite())
        .then(|| KurboRect::new(x0, y0, x1, y1))
}

/// RGBA 字节到 vello 颜色；清屏与绘制共享同一份转换。
pub(crate) fn color(rgba: [u8; 4]) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
}

#[cfg(not(feature = "gradients"))]
#[allow(clippy::too_many_arguments)]
fn paint_solid_background_only<S, F>(
    target: &mut S,
    border_rect: KurboRect,
    border_widths: [f32; 4],
    padding_widths: [f32; 4],
    corners: CornerRadii,
    bg_color: Option<[u8; 4]>,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    visible_local_clip: Option<KurboRect>,
    paint_scale: PaintScale,
    item_transform: Affine,
    has_text: bool,
    text_mask_bounds: KurboRect,
    mut draw_glyph_mask: F,
) where
    S: PaintSink,
    F: FnMut(&mut S),
{
    use vello_common::peniko::{BlendMode, Compose, Mix};
    use zenui_style::cascade::BackgroundBoxVal;

    if !paint_scale.is_invertible() || !item_transform.inverse().is_finite() {
        return;
    }
    let Some(rgba) = bg_color else {
        return;
    };
    if rgba[3] == 0 {
        return;
    }
    let layers = visuals.and_then(|v| v.bg_layers.as_deref());
    let images = layers
        .and_then(|l| l.images.as_deref())
        .filter(|s| !s.is_empty());
    let clip_slice = layers
        .and_then(|l| l.clips.as_deref())
        .filter(|s| !s.is_empty());
    let fallback_clip = visuals.map_or(BackgroundBoxVal::BorderBox, |v| v.bg_clip);
    // CSS Backgrounds 3：背景底色沿用最底层图像（索引 `N - 1`）经循环取模后的 `background-clip`。
    let bottom_idx = images.map_or(0, |imgs| imgs.len().saturating_sub(1));
    let bottom_clip = clip_slice
        .map(|s| s[bottom_idx % s.len()])
        .unwrap_or(fallback_clip);

    if bottom_clip == BackgroundBoxVal::Text {
        if !has_text {
            return;
        }
        let text_cull = visible_local_clip
            .map(|vc| text_mask_bounds.intersect(vc))
            .unwrap_or(text_mask_bounds);
        if text_cull.width() <= 0.0 || text_cull.height() <= 0.0 {
            return;
        }
        let self_clipped =
            push_self_overflow_clip(target, border_rect, border_widths, corners, style, visuals);
        target.push_layer(None, None, None);
        draw_glyph_mask(target);
        target.push_blend_layer(BlendMode::new(Mix::Normal, Compose::SrcIn));
        target.set_paint(color(rgba));
        target.fill_rect(&text_cull);
        target.pop_layer();
        target.pop_layer();
        for _ in 0..self_clipped {
            target.pop_clip();
        }
        return;
    }

    let (clip_rect, clip_corners, clamped) = resolve_bg_box_checked(
        border_rect,
        border_widths,
        padding_widths,
        corners,
        bottom_clip,
    );
    if clip_rect.width() <= 0.0 || clip_rect.height() <= 0.0 {
        return;
    }
    blend::fill_bg_box_checked(
        target,
        border_rect,
        corners,
        clip_rect,
        clip_corners,
        clamped,
        rgba,
    );
}

#[cfg(all(test, feature = "shadows"))]
#[path = "tests/blur_budget_tests.rs"]
mod blur_budget_tests;

#[cfg(all(test, not(feature = "gradients")))]
mod solid_bg_clip_text_tests {
    use super::*;
    use crate::paint::sink::RecordingPaintSink;
    use std::sync::Arc;
    use zenui_style::cascade::{BackgroundBoxVal, BackgroundImageLayer, BackgroundLayers};

    #[test]
    fn solid_background_clip_text_uses_src_in_glyph_mask_and_skips_empty_text() {
        let rect = KurboRect::new(0.0, 0.0, 120.0, 32.0);
        let style = ResolvedStyle::initial();
        let mut visuals = PaintVisuals::default();
        visuals.bg_clip = BackgroundBoxVal::BorderBox;
        // 即使标量 `bg_clip` 为 `BorderBox`，两层 `background-image: none, none` 与
        // `background-clip: padding-box, text` 的最底层索引（`N - 1 = 1`）仍须解析为 `Text`。
        visuals.bg_layers = Some(Arc::new(BackgroundLayers {
            images: Some(Arc::from([
                BackgroundImageLayer::None,
                BackgroundImageLayer::None,
            ])),
            clips: Some(Arc::from([
                BackgroundBoxVal::PaddingBox,
                BackgroundBoxVal::Text,
            ])),
            ..BackgroundLayers::default()
        }));

        // 1. 无文本时严禁退化为整盒实色矩形。
        let mut empty_sink = RecordingPaintSink::new(120, 32);
        let mut mask_calls = 0usize;
        paint_solid_background_only(
            &mut empty_sink,
            rect,
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
            Some([255, 0, 0, 255]),
            style,
            Some(&visuals),
            None,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            false,
            rect,
            |_| mask_calls += 1,
        );
        assert_eq!(mask_calls, 0);
        assert_eq!(empty_sink.fill_rects, 0);
        assert_eq!(empty_sink.max_layer_depth, 0);
        assert!(empty_sink.is_balanced());

        // 2. 有文本时经隔离层 + `Compose::SrcIn` 字形蒙版裁剪绘制。
        let mut text_sink = RecordingPaintSink::new(120, 32);
        paint_solid_background_only(
            &mut text_sink,
            rect,
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
            Some([255, 0, 0, 255]),
            style,
            Some(&visuals),
            None,
            PaintScale::IDENTITY,
            Affine::IDENTITY,
            true,
            rect,
            |_| mask_calls += 1,
        );
        assert_eq!(mask_calls, 1);
        assert_eq!(text_sink.fill_rects, 1);
        assert_eq!(text_sink.max_layer_depth, 2);
        assert!(text_sink.is_balanced());
    }
}
