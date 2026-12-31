//! 混合 SDF 规划器的 O(K) 增量局部规划、不透明度组收集与批次发射子模块。

use zenui_style::cascade::BlendModeVal;

use crate::layout::geometry::Rect;
use crate::paint::{PaintFrame, PartialEncodePlan};
use crate::scene::{
    DisplayItem, DisplayPayload, EffectId, ElementPart, PaintElement, PropertyTrees,
};

use super::super::RenderPalette;
use super::super::clip_chain::{ClipChainArena, ClipChainNode};
use super::super::sdf_atlas::SdfMaskAtlas;
use super::super::sdf_backdrop::BackdropPrim;
use super::super::sdf_culling::{
    CullingStats, StagedSdfDraw, should_skip_outer_shadow_for_clear_rects,
};
use super::super::sdf_foreground::{ForegroundPrim, try_build_element_sdf_foreground};
use super::super::sdf_image::ImageInstance;
use super::super::sdf_opacity::OpacitySlotAlloc;
use super::super::sdf_pipeline::{
    LayerBlitInstance, QuadInstance, SdfBatchBuffers, SdfPassTarget, ShadowInstance, SpriteInstance,
};
use super::super::sdf_quad_affine::AffineQuadInstance;
use super::super::slug_text::{SlugGlyphCache, SlugGlyphInstance};
use super::{
    CollectCtx, HybridPlan, ItemLowerResult, OpPhase, OpacityChildItem, PlannedOpKind, SdfPayload,
    SdfPlannerScratch, collect_ancestor_clips, intersect_rect4, scale_rect_to_phys,
    try_lower_item_to_sdf, union_rect4,
};

pub(super) fn all_ops_pure_sdf(ops: &[PlannedOpKind], phases: &[OpPhase]) -> bool {
    ops.iter().zip(phases).all(|(op, &ph)| {
        matches!(
            op,
            PlannedOpKind::PureSdf { .. } | PlannedOpKind::PureSdfOpacityGroup { .. }
        ) && ph != OpPhase::Vello
    })
}

pub(super) fn element_has_visible_backdrop(
    element: &PaintElement,
    pt: &PropertyTrees,
    item: &DisplayItem,
) -> bool {
    if pt.effects.get(item.effect_id).has_active_backdrop_filter() {
        return true;
    }
    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    if style.background().is_some() || style.shadow().is_some() {
        return true;
    }
    if crate::paint::effective_border_widths(element.visual, style, visuals)
        .iter()
        .any(|&w| w > 0.0)
    {
        return true;
    }
    if let Some(v) = visuals {
        if v.box_shadows.as_ref().is_some_and(|s| !s.is_empty()) {
            return true;
        }
        if v.bg_layers
            .as_ref()
            .and_then(|l| l.images.as_deref())
            .is_some_and(|i| !i.is_empty())
        {
            return true;
        }
    }
    false
}

#[inline]
fn aa_rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    if !(a[0].is_finite()
        && a[1].is_finite()
        && a[2].is_finite()
        && a[3].is_finite()
        && b[0].is_finite()
        && b[1].is_finite()
        && b[2].is_finite()
        && b[3].is_finite())
        || a[2] <= a[0]
        || a[3] <= a[1]
        || b[2] <= b[0]
        || b[3] <= b[1]
    {
        return false;
    }
    (a[0] - 1.0) < (b[2] + 1.0)
        && (a[2] + 1.0) > (b[0] - 1.0)
        && (a[1] - 1.0) < (b[3] + 1.0)
        && (a[3] + 1.0) > (b[1] - 1.0)
}

/// 尝试将整个非嵌套 `0 < opacity < 1` 效果组降级为单个 `PureSdfOpacityGroup`。
/// 若组内任一可见项需要 Vello 或离屏槽位分配失败，则原子回滚全部暂存槽位并返回 `false`。
pub(super) fn try_collect_opacity_group(
    span_idx: u32,
    opacity: f32,
    ctx: &mut CollectCtx<'_>,
) -> bool {
    let dl = &ctx.frame.display_list;
    let span = dl.effect_spans[span_idx as usize];
    let sh_start = ctx.shadows_arena.len();
    let q_start = ctx.quads_arena.len();
    let aq_start = ctx.affine_quads_arena.len();
    let sp_start = ctx.sprites_arena.len();
    let img_start = ctx.images_arena.len();
    let sl_start = ctx.slugs_arena.len();
    let cc_start = ctx.clip_chain_arena.len();
    let bp_start = ctx.backdrop_prims_arena.len();
    let fg_start = ctx.fg_prims_arena.len();
    let child_start = ctx.opacity_children_arena.len();
    let ops_count_before = *ctx.pure_sdf_ops_count;

    let mut group_bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut all_pure = true;
    // `SdfOpacityScratch` 是带透明通道的 `AlphaBearing` 离屏目标，静态禁止 LCD 双源混合并路由单通道灰阶文本；
    // 同时抬高 `clip_dedup_floor = cc_start` 确保离屏不透明度组与主场景的 `ClipChain` 节点严格隔离无串扰。
    let saved_lcd = ctx.lcd_is_bgr.take();
    let saved_cc_floor = ctx.clip_dedup_floor;
    ctx.clip_dedup_floor = cc_start;
    collect_opacity_group_items(span_idx, ctx, &mut group_bounds, &mut all_pure);
    ctx.clip_dedup_floor = saved_cc_floor;
    ctx.lcd_is_bgr = saved_lcd;
    if !all_pure {
        ctx.shadows_arena.truncate(sh_start);
        ctx.quads_arena.truncate(q_start);
        ctx.affine_quads_arena.truncate(aq_start);
        ctx.sprites_arena.truncate(sp_start);
        ctx.images_arena.truncate(img_start);
        ctx.slugs_arena.truncate(sl_start);
        ctx.clip_chain_arena.truncate(cc_start);
        ctx.backdrop_prims_arena.truncate(bp_start);
        ctx.fg_prims_arena.truncate(fg_start);
        ctx.opacity_children_arena.truncate(child_start);
        *ctx.pure_sdf_ops_count = ops_count_before;
        return false;
    }

    if group_bounds[2] <= group_bounds[0] || group_bounds[3] <= group_bounds[1] {
        ctx.ops.push(PlannedOpKind::PureSdfOpacityGroup {
            effect_id: span.effect_id,
            item_start: span.item_start,
            item_end: span.item_end,
            dst_rect: [0.0; 4],
            slot: None,
            opacity,
            children: child_start..ctx.opacity_children_arena.len(),
        });
        return true;
    }

    let px0 = group_bounds[0].floor().max(0.0) as u32;
    let py0 = group_bounds[1].floor().max(0.0) as u32;
    let px1 = group_bounds[2].ceil().min(ctx.vp_rect[2]) as u32;
    let py1 = group_bounds[3].ceil().min(ctx.vp_rect[3]) as u32;
    let w = px1.saturating_sub(px0);
    let h = py1.saturating_sub(py0);
    if w == 0 || h == 0 {
        ctx.ops.push(PlannedOpKind::PureSdfOpacityGroup {
            effect_id: span.effect_id,
            item_start: span.item_start,
            item_end: span.item_end,
            dst_rect: [0.0; 4],
            slot: None,
            opacity,
            children: child_start..ctx.opacity_children_arena.len(),
        });
        return true;
    }

    let Some(slot) = ctx.opacity_scratch.alloc_slot(w, h, ctx.max_tex_dim) else {
        ctx.shadows_arena.truncate(sh_start);
        ctx.quads_arena.truncate(q_start);
        ctx.affine_quads_arena.truncate(aq_start);
        ctx.sprites_arena.truncate(sp_start);
        ctx.images_arena.truncate(img_start);
        ctx.slugs_arena.truncate(sl_start);
        ctx.clip_chain_arena.truncate(cc_start);
        ctx.backdrop_prims_arena.truncate(bp_start);
        ctx.fg_prims_arena.truncate(fg_start);
        ctx.opacity_children_arena.truncate(child_start);
        *ctx.pure_sdf_ops_count = ops_count_before;
        return false;
    };

    // 将本组全部原语与隔离 `ClipChain` 节点按精确整数像素偏移平移进离屏槽位 `[slot.x..slot.x+w, slot.y..slot.y+h]`。
    let dx = (slot.x as f32) - (px0 as f32);
    let dy = (slot.y as f32) - (py0 as f32);
    let slot_clip = [
        slot.x as f32,
        slot.y as f32,
        (slot.x + w) as f32,
        (slot.y + h) as f32,
    ];
    for cnode in &mut ctx.clip_chain_arena.nodes[cc_start..] {
        cnode.shift(dx, dy);
    }
    for aq in &mut ctx.affine_quads_arena[aq_start..] {
        aq.shift(dx, dy, slot_clip);
    }
    for s in &mut ctx.shadows_arena[sh_start..] {
        shift_rect4(&mut s.shadow_bounds, dx, dy);
        shift_rect4(&mut s.cutout_bounds, dx, dy);
        shift_rect4(&mut s.clip_rect, dx, dy);
        s.clip_rect = intersect_rect4(s.clip_rect, slot_clip);
    }
    for q in &mut ctx.quads_arena[q_start..] {
        shift_rect4(&mut q.bounds, dx, dy);
        shift_rect4(&mut q.clip_rect, dx, dy);
        q.clip_rect = intersect_rect4(q.clip_rect, slot_clip);
        // Mode 2.0 线性渐变常量 `s0 = p0·g`，平移 `(dx, dy)` 后须同步补偿 `dx*gx + dy*gy`，
        // 并在未使用的 `border_widths.xy` 中记录 `[-dx, -dy]`，使 TPDF 抖动相位严格保持场景空间不变性。
        if q.extra[0] > 1.5 && q.extra[0] < 2.5 {
            q.extra[3] += dx * q.extra[1] + dy * q.extra[2];
            q.border_widths[0] -= dx;
            q.border_widths[1] -= dy;
        }
    }
    for sp in &mut ctx.sprites_arena[sp_start..] {
        sp.origin_axis_x[0] += dx;
        sp.origin_axis_x[1] += dy;
        shift_rect4(&mut sp.clip_rect, dx, dy);
        sp.clip_rect = intersect_rect4(sp.clip_rect, slot_clip);
    }
    for img in &mut ctx.images_arena[img_start..] {
        shift_rect4(&mut img.bounds, dx, dy);
        shift_rect4(&mut img.clip_rect, dx, dy);
        shift_rect4(&mut img.content_bounds, dx, dy);
        img.clip_rect = intersect_rect4(img.clip_rect, slot_clip);
    }
    for sl in &mut ctx.slugs_arena[sl_start..] {
        sl.origin_axis_x[0] += dx;
        sl.origin_axis_x[1] += dy;
        shift_rect4(&mut sl.clip_rect, dx, dy);
        sl.clip_rect = intersect_rect4(sl.clip_rect, slot_clip);
    }

    ctx.ops.push(PlannedOpKind::PureSdfOpacityGroup {
        effect_id: span.effect_id,
        item_start: span.item_start,
        item_end: span.item_end,
        dst_rect: [px0 as f32, py0 as f32, px1 as f32, py1 as f32],
        slot: Some(slot),
        opacity,
        children: child_start..ctx.opacity_children_arena.len(),
    });
    true
}

fn collect_opacity_group_items(
    span_idx: u32,
    ctx: &mut CollectCtx<'_>,
    group_bounds: &mut [f32; 4],
    all_pure: &mut bool,
) {
    if !*all_pure {
        return;
    }
    let dl = &ctx.frame.display_list;
    let pt = &ctx.frame.property_trees;
    let span = dl.effect_spans[span_idx as usize];
    if pt.effects.get(span.effect_id).is_invisible() || span.item_start >= span.item_end {
        return;
    }
    let mut cursor = span.item_start;
    for &child_idx in &ctx.child_spans[span_idx as usize] {
        let child = dl.effect_spans[child_idx as usize];
        for idx in cursor..child.item_start {
            try_collect_one_opacity_item(idx, ctx, group_bounds, all_pure);
            if !*all_pure {
                return;
            }
        }
        collect_opacity_group_items(child_idx, ctx, group_bounds, all_pure);
        if !*all_pure {
            return;
        }
        cursor = child.item_end;
    }
    for idx in cursor..span.item_end {
        try_collect_one_opacity_item(idx, ctx, group_bounds, all_pure);
        if !*all_pure {
            return;
        }
    }
}

fn try_collect_one_opacity_item(
    idx: u32,
    ctx: &mut CollectCtx<'_>,
    group_bounds: &mut [f32; 4],
    all_pure: &mut bool,
) {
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
    match try_lower_item_to_sdf(idx, ctx) {
        ItemLowerResult::EmptyClip => {}
        ItemLowerResult::PureSdf {
            bounds,
            glyph_fallbacks,
            payload,
        } => {
            *group_bounds = union_rect4(*group_bounds, bounds);
            ctx.opacity_children_arena.push(OpacityChildItem {
                item_idx: idx,
                glyph_fallbacks,
                payload,
            });
        }
        ItemLowerResult::SplitSdfAndVello { .. } | ItemLowerResult::VelloOnly => {
            *all_pure = false;
        }
    }
}

fn ancestor_has_gpu_layer(pt: &PropertyTrees, start: EffectId) -> bool {
    let mut eid = start;
    loop {
        let eff = pt.effects.get(eid);
        if eff.needs_offscreen_slot()
            || eff.mix_blend_mode != BlendModeVal::Normal
            || eff.clip_path.is_some()
            || eff.opacity < 1.0
        {
            return true;
        }
        match eff.parent {
            Some(p) => eid = p,
            None => return false,
        }
    }
}

pub(super) fn item_forces_vello_direct(pt: &PropertyTrees, item: &DisplayItem) -> bool {
    let mut eid = item.effect_id;
    loop {
        let eff = pt.effects.get(eid);
        if eff.needs_offscreen_slot()
            || eff.mix_blend_mode != BlendModeVal::Normal
            || eff.clip_path.is_some()
        {
            return true;
        }
        match eff.parent {
            Some(p) => eid = p,
            None => break,
        }
    }
    let world = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let [ma, mb, mc, md, _, _] = world.components();
    let is_axis_pos = mb.is_finite()
        && mc.is_finite()
        && ma.is_finite()
        && md.is_finite()
        && mb.abs() < 1e-5
        && mc.abs() < 1e-5
        && ma > 1e-5
        && md > 1e-5;
    if !is_axis_pos {
        match &item.payload {
            DisplayPayload::Element { element, .. } => {
                // 旋转/斜切卡片现已由 `sdf_quad_affine` 原生降级；仅当携带明确不可降级特性
                // （如多图层/多色标渐变、阴影或奇异矩阵）时才保证恒留在 `VelloOnly`。
                let det = f64::from(ma) * f64::from(md) - f64::from(mb) * f64::from(mc);
                if !det.is_finite() || det.abs() <= 1e-8 {
                    return true;
                }
                let visuals = element.paint_visuals.as_deref();
                let has_shadow = element.resolved.shadow().is_some()
                    || visuals
                        .and_then(|v| v.box_shadows.as_deref())
                        .is_some_and(|s| s.iter().any(|l| l.color.0[3] > 0));
                let has_complex_bg = visuals
                    .and_then(|v| v.bg_layers.as_deref())
                    .and_then(|l| l.images.as_deref())
                    .is_some_and(|imgs| {
                        imgs.len() > 1
                            || imgs.iter().any(|img| {
                                !matches!(
                                    img,
                                    zenui_style::cascade::BackgroundImageLayer::LinearGradient {
                                        repeating: false,
                                        stops,
                                        ..
                                    } if stops.len() == 2
                                )
                            })
                    });
                if has_shadow || has_complex_bg {
                    return true;
                }
            }
            DisplayPayload::Scrollbar(_) => return true,
        }
    }
    false
}

/// O(K) 局部增量混合规划：支持三类原地动画补丁（`VelloOnly`、独立 `PureSdf` 单精灵图标、
/// 以及 `PureSdfOpacityGroup` 内的单精灵旋转图标），其余情况退回全量规划刷新缓存。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_plan_partial_incremental(
    frame: &PaintFrame,
    plan: &PartialEncodePlan,
    manifest: &crate::scene::ScenePatchManifest,
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    opacity_tex_size: (u32, u32),
    target_is_linear_fp16: bool,
    allow_shadow_ring_skip: bool,
    atlas: &mut SdfMaskAtlas,
    slug_cache: &mut SlugGlyphCache,
    scratch: &mut SdfPlannerScratch,
    batches: &mut SdfBatchBuffers,
) -> Option<HybridPlan> {
    let dl = &frame.display_list;
    let pt = &frame.property_trees;
    let inv_scale = 1.0 / scale;
    if manifest.patched_items.is_empty()
        || scratch.item_to_op.len() != dl.items.len()
        || !dl
            .spatial_grid
            .covers_logical(vp_rect[2] * inv_scale, vp_rect[3] * inv_scale)
    {
        return None;
    }

    let pad_logical = (2.0 + scratch.max_sdf_overhang_phys) * inv_scale + 1e-3;
    scratch.neighbor_query_rects.clear();
    scratch.patched_bounds_updates.clear();
    scratch.patched_sprite_updates.clear();
    scratch.incremental_tmp_quads.clear();
    scratch.incremental_tmp_sprites.clear();
    scratch.incremental_tmp_images.clear();
    scratch.incremental_tmp_slugs.clear();
    scratch.incremental_tmp_prims.clear();

    // 在重建补丁图标分配图集瓦片前，先预钉本帧全部缓存精灵所引用的图集页并快照图集代数，
    // 防止同帧 LRU 驱逐仍被缓存精灵引用的活跃页导致 UV 失效。
    pin_cached_sprites_for_included_items(plan, scratch, atlas);
    let atlas_gen_before = atlas.generation();

    for patch in &manifest.patched_items {
        let idx = patch.item_idx;
        if frame.is_omitted(idx) {
            continue;
        }
        let op_idx = *scratch.item_to_op.get(idx as usize)?;
        if op_idx == u32::MAX {
            return None;
        }
        let item = dl.items.get(idx as usize)?;
        if pt.clips.get(item.clip_id).is_empty
            || pt.effects.is_effectively_invisible(item.effect_id)
        {
            return None;
        }

        match &scratch.ops[op_idx as usize] {
            PlannedOpKind::VelloOnly {
                item_idx: Some(rec_idx),
                bounds: old_b,
                ..
            } => {
                if *rec_idx != idx || !item_forces_vello_direct(pt, item) {
                    return None;
                }
                let wb = crate::scene::effective_paint_bounds(pt, item);
                if !(wb.x.is_finite()
                    && wb.y.is_finite()
                    && wb.width.is_finite()
                    && wb.height.is_finite())
                {
                    return None;
                }
                let new_b = scale_rect_to_phys(wb, scale, vp_rect);
                if *old_b != new_b {
                    push_query_rect(
                        &mut scratch.neighbor_query_rects,
                        *old_b,
                        inv_scale,
                        pad_logical,
                    );
                    push_query_rect(
                        &mut scratch.neighbor_query_rects,
                        new_b,
                        inv_scale,
                        pad_logical,
                    );
                    scratch.patched_bounds_updates.push((op_idx, new_b));
                }
            }
            PlannedOpKind::PureSdf {
                item_idx: rec_idx,
                bounds: old_b,
                payload:
                    SdfPayload::Element {
                        backdrop_prims,
                        fg_prims,
                    },
                ..
            } => {
                if *rec_idx != idx
                    || ancestor_has_gpu_layer(pt, item.effect_id)
                    || !backdrop_prims.is_empty()
                    || fg_prims.len() != 1
                {
                    return None;
                }
                let ForegroundPrim::Sprite(sprite_idx) = scratch.fg_prims_arena[fg_prims.start]
                else {
                    return None;
                };
                let (new_sprite, new_b) = rebuild_single_icon_sprite(
                    item,
                    frame,
                    scale,
                    palette,
                    vp_rect,
                    target_is_linear_fp16,
                    atlas,
                    slug_cache,
                    &mut scratch.clip_rect_cache,
                    &mut scratch.ancestor_clips_tmp,
                    &mut scratch.incremental_tmp_quads,
                    &mut scratch.incremental_tmp_sprites,
                    &mut scratch.incremental_tmp_images,
                    &mut scratch.incremental_tmp_slugs,
                    &mut scratch.incremental_tmp_prims,
                )?;
                scratch
                    .patched_sprite_updates
                    .push((sprite_idx, new_sprite));
                if *old_b != new_b {
                    push_query_rect(
                        &mut scratch.neighbor_query_rects,
                        *old_b,
                        inv_scale,
                        pad_logical,
                    );
                    push_query_rect(
                        &mut scratch.neighbor_query_rects,
                        new_b,
                        inv_scale,
                        pad_logical,
                    );
                    scratch.patched_bounds_updates.push((op_idx, new_b));
                }
            }
            PlannedOpKind::PureSdfOpacityGroup {
                effect_id,
                dst_rect,
                slot: Some(slot),
                opacity,
                children,
                ..
            } => {
                // Tier-1B 实时变更了效果组不透明度、组内嵌套子效果或祖先出现新 GPU 图层时退回全量规划，杜绝过期透明度。
                let eff = pt.effects.get(*effect_id);
                if eff.needs_offscreen_slot()
                    || eff.mix_blend_mode != BlendModeVal::Normal
                    || eff.clip_path.is_some()
                    || eff.opacity <= 0.0
                    || eff.opacity >= 1.0
                    || (eff.opacity - *opacity).abs() > 1e-6
                    || eff.parent.is_some_and(|p| ancestor_has_gpu_layer(pt, p))
                {
                    return None;
                }
                let mut sub_eid = item.effect_id;
                while sub_eid != *effect_id {
                    let sub_eff = pt.effects.get(sub_eid);
                    if sub_eff.needs_offscreen_slot()
                        || sub_eff.mix_blend_mode != BlendModeVal::Normal
                        || sub_eff.clip_path.is_some()
                        || sub_eff.opacity < 1.0
                    {
                        return None;
                    }
                    sub_eid = sub_eff.parent?;
                }
                let child = scratch.opacity_children_arena[children.clone()]
                    .iter()
                    .find(|c| c.item_idx == idx)?;
                let SdfPayload::Element {
                    backdrop_prims,
                    fg_prims,
                } = &child.payload
                else {
                    return None;
                };
                if !backdrop_prims.is_empty() || fg_prims.len() != 1 {
                    return None;
                }
                let ForegroundPrim::Sprite(sprite_idx) = scratch.fg_prims_arena[fg_prims.start]
                else {
                    return None;
                };
                let (mut new_sprite, new_b) = rebuild_single_icon_sprite(
                    item,
                    frame,
                    scale,
                    palette,
                    vp_rect,
                    target_is_linear_fp16,
                    atlas,
                    slug_cache,
                    &mut scratch.clip_rect_cache,
                    &mut scratch.ancestor_clips_tmp,
                    &mut scratch.incremental_tmp_quads,
                    &mut scratch.incremental_tmp_sprites,
                    &mut scratch.incremental_tmp_images,
                    &mut scratch.incremental_tmp_slugs,
                    &mut scratch.incremental_tmp_prims,
                )?;
                // 新旋转外接框必须仍落在既有离屏槽位边界内，避免改变组尺寸或邻居重叠。
                if new_b[2] > new_b[0]
                    && new_b[3] > new_b[1]
                    && (new_b[0] < dst_rect[0]
                        || new_b[1] < dst_rect[1]
                        || new_b[2] > dst_rect[2]
                        || new_b[3] > dst_rect[3])
                {
                    return None;
                }
                let dx = (slot.x as f32) - dst_rect[0];
                let dy = (slot.y as f32) - dst_rect[1];
                let slot_clip = [
                    slot.x as f32,
                    slot.y as f32,
                    (slot.x + slot.w) as f32,
                    (slot.y + slot.h) as f32,
                ];
                new_sprite.origin_axis_x[0] += dx;
                new_sprite.origin_axis_x[1] += dy;
                shift_rect4(&mut new_sprite.clip_rect, dx, dy);
                new_sprite.clip_rect = intersect_rect4(new_sprite.clip_rect, slot_clip);
                scratch
                    .patched_sprite_updates
                    .push((sprite_idx, new_sprite));
            }
            _ => return None,
        }
    }

    // 若补丁图标光栅化仍触发了跨页 LRU 驱逐（图集代数递增），立即回退冷全量规划重光栅化，绝不提交过期 UV。
    if atlas.generation() != atlas_gen_before {
        return None;
    }

    // 2. 仅当存在包围盒变化的补丁项时，校验邻域、全部不透明度组与多补丁两两配对无任何阶段翻转。
    if !scratch.neighbor_query_rects.is_empty() {
        dl.spatial_grid.query_rects(
            &scratch.neighbor_query_rects,
            dl.items.len(),
            &mut scratch.neighbor_candidates,
        );

        let validate_pair_against_static = |op_idx: u32,
                                            is_patched_vello: bool,
                                            old_b: [f32; 4],
                                            new_b: [f32; 4],
                                            other_op_idx: u32|
         -> bool {
            if other_op_idx == u32::MAX || other_op_idx == op_idx {
                return true;
            }
            let other_phase = scratch.phases[other_op_idx as usize];
            if is_patched_vello {
                match &scratch.ops[other_op_idx as usize] {
                    PlannedOpKind::VelloOnly { .. } => true,
                    PlannedOpKind::PureSdf { bounds: ob, .. }
                    | PlannedOpKind::PureSdfOpacityGroup { dst_rect: ob, .. } => {
                        if other_op_idx < op_idx && other_phase == OpPhase::PreSdf {
                            return true;
                        }
                        aa_rects_overlap(*ob, old_b) == aa_rects_overlap(*ob, new_b)
                    }
                    PlannedOpKind::SplitSdfAndVello {
                        backdrop_bounds: ob,
                        ..
                    } => {
                        if other_op_idx < op_idx {
                            return true;
                        }
                        aa_rects_overlap(*ob, old_b) == aa_rects_overlap(*ob, new_b)
                    }
                }
            } else {
                // 补丁项为 `PureSdf`：同阶段（Pre/Pre 或 Post/Post）天然保持展示序，
                // 其余任意跨阶段（含 Pre↔Post 与 Vello）或混合拆分邻居重叠翻转一律退回全量规划。
                let patched_phase = scratch.phases[op_idx as usize];
                match &scratch.ops[other_op_idx as usize] {
                    PlannedOpKind::PureSdf { bounds: ob, .. }
                    | PlannedOpKind::PureSdfOpacityGroup { dst_rect: ob, .. } => {
                        if other_phase == patched_phase && patched_phase != OpPhase::Vello {
                            return true;
                        }
                        aa_rects_overlap(*ob, old_b) == aa_rects_overlap(*ob, new_b)
                    }
                    PlannedOpKind::VelloOnly { bounds: ob, .. } => {
                        aa_rects_overlap(*ob, old_b) == aa_rects_overlap(*ob, new_b)
                    }
                    PlannedOpKind::SplitSdfAndVello {
                        backdrop_bounds,
                        foreground_bounds,
                        ..
                    } => {
                        aa_rects_overlap(*backdrop_bounds, old_b)
                            == aa_rects_overlap(*backdrop_bounds, new_b)
                            && aa_rects_overlap(*foreground_bounds, old_b)
                                == aa_rects_overlap(*foreground_bounds, new_b)
                    }
                }
            }
        };

        for &(op_idx, new_b) in &scratch.patched_bounds_updates {
            let (is_patched_vello, old_b) = match scratch.ops[op_idx as usize] {
                PlannedOpKind::VelloOnly { bounds, .. } => (true, bounds),
                PlannedOpKind::PureSdf { bounds, .. } => (false, bounds),
                _ => return None,
            };
            // 2a. 核验 `SpatialGrid` 邻域内全部未同帧移动的邻居。
            for &other_item_idx in &scratch.neighbor_candidates {
                let other_op_idx = scratch.item_to_op[other_item_idx as usize];
                if scratch
                    .patched_bounds_updates
                    .iter()
                    .any(|&(p_idx, _)| p_idx == other_op_idx)
                {
                    continue;
                }
                if !validate_pair_against_static(
                    op_idx,
                    is_patched_vello,
                    old_b,
                    new_b,
                    other_op_idx,
                ) {
                    return None;
                }
            }
            // 2b. 直接核验全部非空 `PureSdfOpacityGroup` 的组外接盒（绕过子项阴影外扩与多子项网格空洞）。
            for &group_op_idx in &scratch.opacity_group_ops {
                if !validate_pair_against_static(
                    op_idx,
                    is_patched_vello,
                    old_b,
                    new_b,
                    group_op_idx,
                ) {
                    return None;
                }
            }
        }

        // 2c. 核验同帧同时移动的任意两项 `(i, j)` 在旧/新包围盒下的两两重叠关系，杜绝相互靠近产生 Z-order 反转。
        let n_patched = scratch.patched_bounds_updates.len();
        for i in 0..n_patched {
            let (op_i, new_i) = scratch.patched_bounds_updates[i];
            let old_i = match scratch.ops[op_i as usize] {
                PlannedOpKind::VelloOnly { bounds, .. } | PlannedOpKind::PureSdf { bounds, .. } => {
                    bounds
                }
                _ => return None,
            };
            let phase_i = scratch.phases[op_i as usize];
            for j in (i + 1)..n_patched {
                let (op_j, new_j) = scratch.patched_bounds_updates[j];
                if op_i == op_j {
                    continue;
                }
                let old_j = match scratch.ops[op_j as usize] {
                    PlannedOpKind::VelloOnly { bounds, .. }
                    | PlannedOpKind::PureSdf { bounds, .. } => bounds,
                    _ => return None,
                };
                let phase_j = scratch.phases[op_j as usize];
                if phase_i == phase_j && phase_i != OpPhase::Vello {
                    continue;
                }
                if aa_rects_overlap(old_i, old_j) != aa_rects_overlap(new_i, new_j) {
                    return None;
                }
            }
        }
    }

    // 3. 验证全部通过：提交原地精灵矩阵与包围盒更新，按 `plan.included_items` O(K) 发射实例。
    for &(sprite_idx, new_sprite) in &scratch.patched_sprite_updates {
        scratch.sprites_arena[sprite_idx] = new_sprite;
    }
    for &(op_idx, new_b) in &scratch.patched_bounds_updates {
        match &mut scratch.ops[op_idx as usize] {
            PlannedOpKind::VelloOnly { bounds, .. } => {
                *bounds = new_b;
            }
            PlannedOpKind::PureSdf {
                item_idx, bounds, ..
            } => {
                *bounds = new_b;
                if new_b[2] > new_b[0] && new_b[3] > new_b[1] {
                    let item = &dl.items[*item_idx as usize];
                    let wb = crate::scene::effective_paint_bounds(pt, item);
                    let wb_valid = wb.x.is_finite()
                        && wb.y.is_finite()
                        && wb.width.is_finite()
                        && wb.height.is_finite();
                    if wb_valid {
                        let item_phys = scale_rect_to_phys(wb, scale, vp_rect);
                        let overhang = (item_phys[0] - new_b[0])
                            .max(item_phys[1] - new_b[1])
                            .max(new_b[2] - item_phys[2])
                            .max(new_b[3] - item_phys[3])
                            .max(0.0);
                        scratch.max_sdf_overhang_phys = scratch.max_sdf_overhang_phys.max(overhang);
                    } else {
                        scratch.max_sdf_overhang_phys = f32::INFINITY;
                    }
                }
            }
            _ => {}
        }
    }

    let mut any_vello_work = false;
    let mut pure_sdf_ops_count = 0_u64;
    scratch.pre_staged.clear();
    scratch.post_staged.clear();
    scratch.opacity_staged.clear();
    let tex_opt = (opacity_tex_size.0 > 0 && opacity_tex_size.1 > 0).then_some(opacity_tex_size);

    for &item_idx in &plan.included_items {
        let item = &dl.items[item_idx as usize];
        if !pt.effects.is_effectively_invisible(item.effect_id) {
            pure_sdf_ops_count += 1;
        }
        let op_idx = scratch.item_to_op[item_idx as usize];
        if op_idx == u32::MAX {
            continue;
        }
        let phase = scratch.phases[op_idx as usize];
        match &scratch.ops[op_idx as usize] {
            PlannedOpKind::PureSdf { .. } | PlannedOpKind::PureSdfOpacityGroup { .. } => {
                if phase == OpPhase::Vello {
                    any_vello_work = true;
                }
            }
            PlannedOpKind::SplitSdfAndVello { .. } | PlannedOpKind::VelloOnly { .. } => {
                any_vello_work = true;
            }
        }
    }

    let shadow_skip_rects: Vec<[u32; 4]> = if allow_shadow_ring_skip && !any_vello_work {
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
    let mut culling_stats = CullingStats::default();
    let mut pure_sdf_glyph_fallbacks = 0_u64;

    scratch.emitted_group_ops.clear();
    for &item_idx in &plan.included_items {
        let op_idx = scratch.item_to_op[item_idx as usize];
        if op_idx == u32::MAX {
            continue;
        }
        let phase = scratch.phases[op_idx as usize];
        match &scratch.ops[op_idx as usize] {
            PlannedOpKind::PureSdf {
                glyph_fallbacks,
                payload,
                ..
            } if phase == OpPhase::PreSdf => {
                pure_sdf_glyph_fallbacks += u64::from(*glyph_fallbacks);
                let item_patched = manifest
                    .patched_items
                    .iter()
                    .any(|p| p.item_idx == item_idx);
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
                dst_rect,
                slot,
                opacity,
                children,
                ..
            } if phase == OpPhase::PreSdf => {
                if let Some(c) = scratch.opacity_children_arena[children.clone()]
                    .iter()
                    .find(|c| c.item_idx == item_idx)
                {
                    pure_sdf_glyph_fallbacks += u64::from(c.glyph_fallbacks);
                }
                if scratch.emitted_group_ops.contains(&op_idx) {
                    continue;
                }
                scratch.emitted_group_ops.push(op_idx);
                if let (Some(slot), Some(tex_size)) = (*slot, tex_opt) {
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
            PlannedOpKind::SplitSdfAndVello { payload, .. } if phase == OpPhase::PreSdf => {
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
            PlannedOpKind::VelloOnly { bounds, .. } => {
                scratch.pre_staged.push(StagedSdfDraw::Barrier {
                    readback_domain: *bounds,
                });
            }
            _ => {}
        }
    }

    scratch.emitted_group_ops.clear();
    for &item_idx in &plan.included_items {
        let op_idx = scratch.item_to_op[item_idx as usize];
        if op_idx == u32::MAX || scratch.phases[op_idx as usize] != OpPhase::PostSdf {
            continue;
        }
        match &scratch.ops[op_idx as usize] {
            PlannedOpKind::PureSdf {
                glyph_fallbacks,
                payload,
                ..
            } => {
                pure_sdf_glyph_fallbacks += u64::from(*glyph_fallbacks);
                let item_patched = manifest
                    .patched_items
                    .iter()
                    .any(|p| p.item_idx == item_idx);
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
                dst_rect,
                slot,
                opacity,
                children,
                ..
            } => {
                if let Some(c) = scratch.opacity_children_arena[children.clone()]
                    .iter()
                    .find(|c| c.item_idx == item_idx)
                {
                    pure_sdf_glyph_fallbacks += u64::from(c.glyph_fallbacks);
                }
                if scratch.emitted_group_ops.contains(&op_idx) {
                    continue;
                }
                scratch.emitted_group_ops.push(op_idx);
                if let (Some(slot), Some(tex_size)) = (*slot, tex_opt) {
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

    scratch
        .clip_chain_arena
        .pack_bytes(&mut batches.clip_chain_bytes);
    let vp_size = (vp_rect[2].max(1.0), vp_rect[3].max(1.0));
    culling_stats.cmdc_culled_draws += scratch.cdbr.compile_wave(
        &scratch.pre_staged,
        SdfPassTarget::Pre,
        vp_size,
        true,
        batches,
    );
    culling_stats.cmdc_culled_draws += scratch.cdbr.compile_wave(
        &scratch.post_staged,
        SdfPassTarget::Post,
        vp_size,
        true,
        batches,
    );
    if !scratch.opacity_staged.is_empty()
        && batches.total_layer_blits() > 0
        && let Some((ow, oh)) = tex_opt
    {
        scratch.cdbr.compile_wave(
            &scratch.opacity_staged,
            SdfPassTarget::Opacity,
            (ow.max(1) as f32, oh.max(1) as f32),
            false,
            batches,
        );
    }

    let full_frame_pure_sdf =
        !any_vello_work && scratch.cached_meta.is_some_and(|m| m.full_frame_pure_sdf);
    Some(HybridPlan {
        any_vello_work,
        full_frame_pure_sdf,
        pure_sdf_ops_count,
        pure_sdf_glyph_fallbacks,
        opacity_tex_size: batches.has_opacity().then_some(tex_opt).flatten(),
        culling_stats,
    })
}

#[allow(clippy::too_many_arguments)]
fn rebuild_single_icon_sprite(
    item: &DisplayItem,
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    vp_rect: [f32; 4],
    target_is_linear_fp16: bool,
    atlas: &mut SdfMaskAtlas,
    slug_cache: &mut SlugGlyphCache,
    clip_rect_cache: &mut [u8],
    ancestor_clips_tmp: &mut Vec<ClipChainNode>,
    tmp_quads: &mut Vec<QuadInstance>,
    tmp_sprites: &mut Vec<SpriteInstance>,
    tmp_images: &mut Vec<ImageInstance>,
    tmp_slugs: &mut Vec<SlugGlyphInstance>,
    tmp_prims: &mut Vec<ForegroundPrim>,
) -> Option<(SpriteInstance, [f32; 4])> {
    let pt = &frame.property_trees;
    let DisplayPayload::Element { element, part } = &item.payload else {
        return None;
    };
    if matches!(part, ElementPart::BackdropOnly)
        || element.icon.is_none()
        || (matches!(part, ElementPart::Full) && element_has_visible_backdrop(element, pt, item))
    {
        return None;
    }
    ancestor_clips_tmp.clear();
    if !collect_ancestor_clips(
        &pt.clips,
        &pt.transforms,
        item.clip_id,
        scale,
        clip_rect_cache,
        ancestor_clips_tmp,
    ) {
        return None;
    }
    let clip_node = pt.clips.get(item.clip_id);
    let mut clip_phys = intersect_rect4(
        [
            clip_node.world_aabb.x * scale,
            clip_node.world_aabb.y * scale,
            clip_node.world_aabb.right() * scale,
            clip_node.world_aabb.bottom() * scale,
        ],
        vp_rect,
    );
    for node in ancestor_clips_tmp.iter() {
        clip_phys = intersect_rect4(clip_phys, node.rect);
    }
    if clip_phys[2] <= clip_phys[0] || clip_phys[3] <= clip_phys[1] {
        return None;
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
        return None;
    }
    let world_phys = [
        ma * scale,
        mb * scale,
        mc * scale,
        md * scale,
        mtx * scale,
        mty * scale,
    ];
    let is_axis_pos = mb.abs() < 1e-5 && mc.abs() < 1e-5 && ma > 1e-5 && md > 1e-5;
    tmp_quads.clear();
    tmp_sprites.clear();
    tmp_images.clear();
    tmp_slugs.clear();
    tmp_prims.clear();
    let mut tmp_cc = ClipChainArena::default();
    let mut tmp_gf = 0_u64;
    let (range, bounds) = try_build_element_sdf_foreground(
        element,
        frame.caret_visible,
        None,
        target_is_linear_fp16,
        world_phys,
        is_axis_pos,
        clip_phys,
        ancestor_clips_tmp,
        0,
        &mut tmp_cc,
        palette,
        atlas,
        slug_cache,
        tmp_quads,
        tmp_sprites,
        tmp_images,
        tmp_slugs,
        tmp_prims,
        &mut tmp_gf,
    )?;
    // 若动画补丁精灵命中活跃 `ClipChain` 角区，回退完整规划以避免跨帧无界追加裁剪节点。
    if !tmp_cc.nodes.is_empty()
        || range.len() != 1
        || tmp_sprites.len() != 1
        || !tmp_quads.is_empty()
        || !tmp_images.is_empty()
        || !tmp_slugs.is_empty()
        || tmp_gf != 0
    {
        return None;
    }
    Some((tmp_sprites[0], bounds))
}

#[inline]
fn push_query_rect(out: &mut Vec<Rect>, b: [f32; 4], inv_scale: f32, pad_logical: f32) {
    if b.iter().all(|v| v.is_finite()) && b[2] > b[0] && b[3] > b[1] {
        out.push(Rect::new(
            b[0] * inv_scale - pad_logical,
            b[1] * inv_scale - pad_logical,
            (b[2] - b[0]) * inv_scale + 2.0 * pad_logical,
            (b[3] - b[1]) * inv_scale + 2.0 * pad_logical,
        ));
    }
}

#[inline]
fn shift_rect4(r: &mut [f32; 4], dx: f32, dy: f32) {
    r[0] += dx;
    r[1] += dy;
    r[2] += dx;
    r[3] += dy;
}

fn pin_payload_sprites(
    payload: &SdfPayload,
    fg_prims_arena: &[ForegroundPrim],
    sprites_arena: &[SpriteInstance],
    atlas: &mut SdfMaskAtlas,
) {
    if let SdfPayload::Element { fg_prims, .. } = payload {
        for &prim in &fg_prims_arena[fg_prims.clone()] {
            if let ForegroundPrim::Sprite(si) = prim {
                let sp = sprites_arena[si];
                atlas.pin_page(sp.page_kind, sp.page);
            }
        }
    }
}

fn pin_cached_sprites_for_included_items(
    plan: &PartialEncodePlan,
    scratch: &SdfPlannerScratch,
    atlas: &mut SdfMaskAtlas,
) {
    for &item_idx in &plan.included_items {
        let Some(&op_idx) = scratch.item_to_op.get(item_idx as usize) else {
            continue;
        };
        if op_idx == u32::MAX {
            continue;
        }
        match &scratch.ops[op_idx as usize] {
            PlannedOpKind::PureSdf { payload, .. }
            | PlannedOpKind::SplitSdfAndVello { payload, .. } => {
                pin_payload_sprites(
                    payload,
                    &scratch.fg_prims_arena,
                    &scratch.sprites_arena,
                    atlas,
                );
            }
            PlannedOpKind::PureSdfOpacityGroup { children, .. } => {
                for child in &scratch.opacity_children_arena[children.clone()] {
                    pin_payload_sprites(
                        &child.payload,
                        &scratch.fg_prims_arena,
                        &scratch.sprites_arena,
                        atlas,
                    );
                }
            }
            PlannedOpKind::VelloOnly { .. } => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stage_payload(
    out: &mut Vec<StagedSdfDraw>,
    payload: &SdfPayload,
    persistent_clear_rects: Option<&[[u32; 4]]>,
    shadow_ring_skipped: &mut u32,
    shadows_arena: &[ShadowInstance],
    quads_arena: &[QuadInstance],
    affine_quads_arena: &[AffineQuadInstance],
    sprites_arena: &[SpriteInstance],
    images_arena: &[ImageInstance],
    slugs_arena: &[SlugGlyphInstance],
    backdrop_prims_arena: &[BackdropPrim],
    fg_prims_arena: &[ForegroundPrim],
    atlas: &mut SdfMaskAtlas,
) {
    match payload {
        SdfPayload::Element {
            backdrop_prims,
            fg_prims,
        } => {
            for &prim in &backdrop_prims_arena[backdrop_prims.clone()] {
                match prim {
                    BackdropPrim::Shadow(si) => {
                        let s = shadows_arena[si];
                        if let Some(rects) = persistent_clear_rects
                            && should_skip_outer_shadow_for_clear_rects(&s, rects)
                        {
                            *shadow_ring_skipped += 1;
                            continue;
                        }
                        out.push(StagedSdfDraw::Shadow(s));
                    }
                    BackdropPrim::Quad(qi) => out.push(StagedSdfDraw::Quad(quads_arena[qi])),
                    BackdropPrim::AffineQuad(ai) => {
                        out.push(StagedSdfDraw::AffineQuad(affine_quads_arena[ai]));
                    }
                }
            }
            for &prim in &fg_prims_arena[fg_prims.clone()] {
                match prim {
                    ForegroundPrim::Quad(qi) => out.push(StagedSdfDraw::Quad(quads_arena[qi])),
                    ForegroundPrim::Sprite(si) => {
                        let sp = sprites_arena[si];
                        atlas.pin_page(sp.page_kind, sp.page);
                        out.push(StagedSdfDraw::Sprite(sp));
                    }
                    ForegroundPrim::Image(ii) => out.push(StagedSdfDraw::Image(images_arena[ii])),
                    ForegroundPrim::SlugText(sli) => {
                        out.push(StagedSdfDraw::SlugText(slugs_arena[sli]));
                    }
                }
            }
        }
        SdfPayload::Scrollbar { quads } => {
            for &q in &quads_arena[quads.clone()] {
                out.push(StagedSdfDraw::Quad(q));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stage_opacity_group(
    main_out: &mut Vec<StagedSdfDraw>,
    opacity_out: &mut Vec<StagedSdfDraw>,
    dst_rect: [f32; 4],
    slot: OpacitySlotAlloc,
    opacity: f32,
    tex_size: (u32, u32),
    children: &[OpacityChildItem],
    shadows_arena: &[ShadowInstance],
    quads_arena: &[QuadInstance],
    affine_quads_arena: &[AffineQuadInstance],
    sprites_arena: &[SpriteInstance],
    images_arena: &[ImageInstance],
    slugs_arena: &[SlugGlyphInstance],
    backdrop_prims_arena: &[BackdropPrim],
    fg_prims_arena: &[ForegroundPrim],
    atlas: &mut SdfMaskAtlas,
) {
    let mut ignored_skips = 0_u32;
    for child in children {
        // 离屏不透明度槽位每次重绘均以 `LoadOp::Clear(TRANSPARENT)` 清空，严禁跳过外阴影。
        stage_payload(
            opacity_out,
            &child.payload,
            None,
            &mut ignored_skips,
            shadows_arena,
            quads_arena,
            affine_quads_arena,
            sprites_arena,
            images_arena,
            slugs_arena,
            backdrop_prims_arena,
            fg_prims_arena,
            atlas,
        );
    }
    let tw = tex_size.0.max(1) as f32;
    let th = tex_size.1.max(1) as f32;
    let uv_rect = [
        slot.x as f32 / tw,
        slot.y as f32 / th,
        (slot.x + slot.w) as f32 / tw,
        (slot.y + slot.h) as f32 / th,
    ];
    main_out.push(StagedSdfDraw::LayerBlit(LayerBlitInstance {
        dst_rect,
        uv_rect,
        clip_rect: dst_rect,
        params: [opacity, 0.0, 0.0, 0.0],
    }));
}
