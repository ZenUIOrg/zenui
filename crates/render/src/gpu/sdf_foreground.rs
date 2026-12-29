//! 元素前景（文字字形、彩色字形、2D 图像、矢量图标、选区/占位、装饰线、光标、原生复选框与外轮廓）的原生 GPU SDF 降级构建器。
//!
//! 严格按 `paint::paint_item`（CSS 2.2 Appendix E）的精确绘制顺序发射 `QuadInstance`、`ImageInstance` 与 `SpriteInstance`：
//! 1. 原生 `<checkbox checked />` 指示块；
//! 2. 单色矢量图标（支持 `animate-spin` 任意角度旋转与 `rtl:-scale-x-100` 水平镜像，图集按未旋转物理尺寸缓存一次）；
//! 3. 2D 图像叶节点（支持 `object-fit`、圆形四角精确解析圆角裁剪、`image-rendering` 与占位框）；
//! 4. 元素自身 `overflow` 内边距盒裁剪（纯矩形直接收窄 `text_clip_phys`；圆形圆角当全部前景严格包含于圆角内时零裁剪降级）；
//! 5. 选区高亮（经 `paint::disjoint_rect_union` 不相交分解）与 IME `PreeditUnderline`；
//! 6. `::placeholder` 背景与前景色；
//! 7. `Solid` / `Double` 文本装饰线（含 `propagated_decorations` 与 `AccessKey`）；
//! 8. `TextRun` 字形（多页格式分离 `MaskR8` 单色字形 + `FontEmbolden` + 确定性缺字豆腐块，`ColorRgba8` 原生 `CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1` 彩色字形）；
//! 9. 文本光标（仅在 `caret_visible == true` 时发射实例，但分类判断不依赖闪烁态）；
//! 10. 位于自身 `overflow` 裁剪之外的 `Solid` / `Auto` / `Dashed` 外轮廓。
//!
//! 任一不支持特性（`text-shadow`、`::selection` 覆写前景/装饰、非实/双装饰线、旋转图像、椭圆圆角图像、
//! 超限字号/瓦片、图集溢出或祖先圆角裁边）一律原子回滚并退回 Vello。

use std::ops::Range;

use vello_common::kurbo::Rect as KurboRect;
use zenui_style::cascade::{BorderStyleVal, TextDecorationStyleVal};

use crate::ColorGlyphFormat;
use crate::icon::{ICON_DESIGN_SIZE, IconElement};
use crate::paint::{
    CornerRadii, disjoint_rect_union, effective_border_widths, outline_outer_corners,
};
use crate::scene::{
    DecorationKind, DynamicColorOverride, IconPaint, PaintElement, PaintVisuals, PositionedGlyph,
    ResolvedStyle, SelectionDecorationPlan, TextRun, double_decoration_metrics,
    effective_decoration_flags, propagated_decoration_flags, resolve_selection_decoration_plan,
    scrollbar_gutter_insets,
};
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

use super::atlas_pool::MAX_TILE_DIM;
use super::sdf_atlas::{
    AtlasSlot, ColorGlyphSlot, GlyphSmoothingMode, MonoGlyphMiss, SdfMaskAtlas,
    push_atlas_glyph_sprite,
};
use super::sdf_backdrop::all_rounded_clips_contain;
use super::sdf_image::{ImageInstance, emit_image_foreground};
use super::sdf_pipeline::{QuadInstance, SpriteInstance, rgba_to_target_f32};
use super::sdf_planner::{circular_phys_radii, intersect_rect4, union_rect4};
use super::slug_text::{
    AxisSlugEmit, SLUG_PPEM_THRESHOLD, SLUG_VARIABLE_FONT_MIN_PPEM, SlugGlyphCache,
    SlugGlyphInstance, emit_rotated_slug_text, try_emit_axis_aligned_slug_glyph,
};
use super::{RenderPalette, resolve_color};

/// 单条有序前景 SDF 原语索引（指向规划器复用的 `quads_arena` / `sprites_arena` / `images_arena` / `slugs_arena`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ForegroundPrim {
    Quad(usize),
    Sprite(usize),
    Image(usize),
    SlugText(usize),
}

/// 尝试将元素的前景完整降级为原生 GPU SDF 原语序列；失败时无损回滚全部暂存槽位。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_build_element_sdf_foreground(
    element: &PaintElement,
    caret_visible: bool,
    lcd_is_bgr: Option<bool>,
    target_is_linear_fp16: bool,
    world_phys: [f32; 6],
    is_axis_aligned_positive: bool,
    clip_phys: [f32; 4],
    rounded_clips: &[([f32; 4], [f32; 4])],
    palette: RenderPalette,
    atlas: &mut SdfMaskAtlas,
    slug_cache: &mut SlugGlyphCache,
    quads_arena: &mut Vec<QuadInstance>,
    sprites_arena: &mut Vec<SpriteInstance>,
    images_arena: &mut Vec<ImageInstance>,
    slugs_arena: &mut Vec<SlugGlyphInstance>,
    prims_arena: &mut Vec<ForegroundPrim>,
    glyph_fallbacks: &mut u64,
) -> Option<(Range<usize>, [f32; 4])> {
    let q_start = quads_arena.len();
    let s_start = sprites_arena.len();
    let i_start = images_arena.len();
    let sl_start = slugs_arena.len();
    let p_start = prims_arena.len();
    let gf_start = *glyph_fallbacks;
    let Some(overall) = try_build_element_sdf_foreground_inner(
        element,
        caret_visible,
        lcd_is_bgr,
        target_is_linear_fp16,
        world_phys,
        is_axis_aligned_positive,
        clip_phys,
        rounded_clips,
        palette,
        atlas,
        slug_cache,
        quads_arena,
        sprites_arena,
        images_arena,
        slugs_arena,
        prims_arena,
        glyph_fallbacks,
    ) else {
        quads_arena.truncate(q_start);
        sprites_arena.truncate(s_start);
        images_arena.truncate(i_start);
        slugs_arena.truncate(sl_start);
        prims_arena.truncate(p_start);
        *glyph_fallbacks = gf_start;
        return None;
    };
    Some((p_start..prims_arena.len(), overall))
}

#[allow(clippy::too_many_arguments)]
fn try_build_element_sdf_foreground_inner(
    element: &PaintElement,
    caret_visible: bool,
    lcd_is_bgr: Option<bool>,
    target_is_linear_fp16: bool,
    world_phys: [f32; 6],
    is_axis_aligned_positive: bool,
    clip_phys: [f32; 4],
    rounded_clips: &[([f32; 4], [f32; 4])],
    palette: RenderPalette,
    atlas: &mut SdfMaskAtlas,
    slug_cache: &mut SlugGlyphCache,
    quads: &mut Vec<QuadInstance>,
    sprites: &mut Vec<SpriteInstance>,
    images: &mut Vec<ImageInstance>,
    slugs: &mut Vec<SlugGlyphInstance>,
    prims: &mut Vec<ForegroundPrim>,
    glyph_fallbacks: &mut u64,
) -> Option<[f32; 4]> {
    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let [a, _b, _c, d, tx, ty] = world_phys;
    let mut overall = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];

    // 旋转/斜切/镜像变换支持两类纯前景内联降级：
    // 1. 纯单色矢量图标叶节点（覆盖 `animate-spin` 与 `rtl:-scale-x-100`）；
    // 2. 纯单色矢量文本叶节点（经公有领域 `Slug` GPU 二次贝塞尔曲线管线内联绘制）。
    if !is_axis_aligned_positive {
        if element.checkbox_native_indicator
            || element.image.is_some()
            || !element.decorations.is_empty()
            || !element.propagated_decorations.is_empty()
            || element.caret.is_some()
            || has_active_outline(style, visuals)
        {
            return None;
        }
        if let Some(icon) = element.icon.as_ref() {
            if !element.text.is_empty() {
                return None;
            }
            return emit_icon_sprite(
                icon,
                world_phys,
                false,
                target_is_linear_fp16,
                clip_phys,
                rounded_clips,
                style,
                visuals,
                palette,
                atlas,
                sprites,
                prims,
            );
        }
        if !element.text.is_empty() {
            return emit_rotated_slug_text(
                element,
                style,
                visuals,
                world_phys,
                target_is_linear_fp16,
                clip_phys,
                rounded_clips,
                palette,
                slug_cache,
                slugs,
                prims,
            );
        }
        return None;
    }

    let sx = a;
    let sy = d;
    let uniform_scale = (sx - sy).abs() < 1e-4;
    let rect = KurboRect::new(
        f64::from(element.rect.x),
        f64::from(element.rect.y),
        f64::from(element.rect.right()),
        f64::from(element.rect.bottom()),
    );
    let corners = CornerRadii::resolve(style, visuals, rect);
    let border_widths = effective_border_widths(element.visual, style, visuals);

    let push_quad = |quads: &mut Vec<QuadInstance>,
                     prims: &mut Vec<ForegroundPrim>,
                     overall: &mut [f32; 4],
                     q: QuadInstance|
     -> Option<()> {
        if !rounded_clips.is_empty() && !all_rounded_clips_contain(rounded_clips, q.bounds, q.radii)
        {
            return None;
        }
        let clipped = intersect_rect4(q.bounds, q.clip_rect);
        if clipped[2] > clipped[0] && clipped[3] > clipped[1] {
            *overall = union_rect4(*overall, clipped);
            let qi = quads.len();
            quads.push(q);
            prims.push(ForegroundPrim::Quad(qi));
        }
        Some(())
    };

    // 5. 空 `<checkbox checked />` 原生指示块。
    if element.checkbox_native_indicator {
        let base_text = style.text_color().map_or(palette.text, resolve_color);
        let accent = visuals.map_or(palette.accent, |v| {
            v.accent_color
                .resolve_with_current(base_text, || palette.accent, resolve_color)
        });
        if accent[3] > 0 {
            let x0 = (element.rect.x + 4.0) * sx + tx;
            let y0 = (element.rect.y + 4.0) * sy + ty;
            let x1 = (element.rect.right() - 4.0) * sx + tx;
            let y1 = (element.rect.bottom() - 4.0) * sy + ty;
            if x1 > x0 && y1 > y0 {
                push_quad(
                    quads,
                    prims,
                    &mut overall,
                    QuadInstance {
                        bounds: [x0, y0, x1, y1],
                        clip_rect: clip_phys,
                        radii: [0.0; 4],
                        border_widths: [0.0; 4],
                        bg_color: rgba_to_target_f32(accent, target_is_linear_fp16),
                        border_or_bg2: [0.0; 4],
                        extra: [0.0; 4],
                    },
                )?;
            }
        }
    }

    // 6. 图标与图像叶节点（轴对齐场景）。
    if let Some(icon) = &element.icon {
        let icon_bounds = emit_icon_sprite(
            icon,
            world_phys,
            true,
            target_is_linear_fp16,
            clip_phys,
            rounded_clips,
            style,
            visuals,
            palette,
            atlas,
            sprites,
            prims,
        )?;
        overall = union_rect4(overall, icon_bounds);
    }
    if let Some(image) = &element.image {
        let img_bounds = emit_image_foreground(
            image,
            sx,
            sy,
            tx,
            ty,
            target_is_linear_fp16,
            clip_phys,
            rounded_clips,
            style,
            visuals,
            palette,
            quads,
            images,
            prims,
        )?;
        overall = union_rect4(overall, img_bounds);
    }

    // 7. 文本背景选区、占位、装饰线、字形与内联光标（受自身 `overflow` 内边距盒裁剪）。
    let placeholder_override = element
        .is_placeholder_text
        .then(|| visuals.and_then(|v| v.placeholder_visual.as_ref()))
        .flatten();
    let placeholder_opacity = placeholder_override.map_or(1.0, |ph| ph.opacity.clamp(0.0, 1.0));
    if placeholder_override.is_some() && placeholder_opacity > 0.0 && placeholder_opacity < 1.0 {
        return None;
    }
    let base_text_rgba = style.text_color().map_or(palette.text, resolve_color);
    let text_rgba = placeholder_override
        .and_then(|ph| ph.color)
        .map_or(base_text_rgba, resolve_color);
    let placeholder_bg = placeholder_override
        .and_then(|ph| ph.background_color.as_ref())
        .map(|bg| bg.resolve_with_current(text_rgba, || text_rgba, resolve_color));

    let has_text_stage = !element.decorations.is_empty()
        || !element.propagated_decorations.is_empty()
        || !element.text.is_empty()
        || placeholder_bg.is_some()
        || element.caret.is_some();

    if has_text_stage {
        let (text_clip_phys, self_rounded_clip) = resolve_self_overflow_clip(
            rect,
            border_widths,
            corners,
            style,
            visuals,
            sx,
            sy,
            tx,
            ty,
            clip_phys,
        )?;
        let mut text_stage_bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let text_stage_non_empty =
            text_clip_phys[2] > text_clip_phys[0] && text_clip_phys[3] > text_clip_phys[1];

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
        let mut selection_rects: Vec<KurboRect> = Vec::new();
        for (kind, dec) in &element.decorations {
            let dr = KurboRect::new(
                f64::from(dec.x),
                f64::from(dec.y),
                f64::from(dec.right()),
                f64::from(dec.bottom()),
            );
            match kind {
                DecorationKind::Selection
                    if sel_mode != crate::scene::SelectionPaintMode::Hidden =>
                {
                    selection_rects.push(dr);
                }
                DecorationKind::PreeditUnderline
                    if text_stage_non_empty && palette.accent[3] > 0 =>
                {
                    let b = map_kurbo_rect(dr, sx, sy, tx, ty);
                    text_stage_bounds = union_rect4(text_stage_bounds, b);
                    push_quad(
                        quads,
                        prims,
                        &mut overall,
                        solid_quad(b, text_clip_phys, palette.accent, target_is_linear_fp16),
                    )?;
                }
                _ => {}
            }
        }
        let active_sel = active_sel.filter(|_| !selection_rects.is_empty());
        if let Some(sel) = active_sel {
            if sel.color.is_some() || sel.text_shadows_explicit {
                return None;
            }
            let base_flags = effective_decoration_flags(
                style.text_decoration(),
                visuals,
                placeholder_override.and_then(|ph| ph.text_decoration_line),
            );
            let prop_flags = propagated_decoration_flags(&element.propagated_decorations);
            let primary_dec_tracks_cc = visuals.is_none_or(|v| {
                !matches!(v.text_decoration_color, DynamicColorOverride::Literal(_))
            });
            let sel_plan = resolve_selection_decoration_plan(
                base_flags,
                prop_flags,
                primary_dec_tracks_cc,
                sel,
            );
            if sel_plan != SelectionDecorationPlan::EMPTY {
                return None;
            }
        }
        let sel_text_rgba = active_sel
            .and_then(|s| s.color)
            .map_or(text_rgba, resolve_color);
        let selection_bg = match sel_mode {
            crate::scene::SelectionPaintMode::Hidden => [0, 0, 0, 0],
            crate::scene::SelectionPaintMode::InactiveWindow => {
                crate::paint::INACTIVE_WINDOW_SELECTION_BG
            }
            crate::scene::SelectionPaintMode::Active => active_sel
                .and_then(|s| s.background_color.as_ref())
                .map_or(palette.selection, |bg| {
                    bg.resolve_with_current(sel_text_rgba, || palette.selection, resolve_color)
                }),
        };
        if !selection_rects.is_empty() && selection_bg[3] > 0 && text_stage_non_empty {
            let pieces = disjoint_rect_union(&selection_rects);
            let mapped: Vec<[f32; 4]> = pieces
                .iter()
                .map(|&r| map_kurbo_rect(r, sx, sy, tx, ty))
                .collect();
            // 多段选区若存在非整数物理边界共享同一像素（如多行小数行高拼接），逐段预乘混合会在接缝处
            // 产生双混偏暗；此时退回 Vello 单路径 `NonZero` 并集填充，保证 0-LSB 严格一致。
            if mapped.len() > 1 {
                let is_int = |v: f32| (v - v.round()).abs() <= 1e-4;
                for i in 0..mapped.len() {
                    let a = mapped[i];
                    let a_int = is_int(a[0]) && is_int(a[1]) && is_int(a[2]) && is_int(a[3]);
                    if a_int {
                        continue;
                    }
                    for &b in &mapped[(i + 1)..] {
                        if a[0] < b[2] + 1.0
                            && a[2] > b[0] - 1.0
                            && a[1] < b[3] + 1.0
                            && a[3] > b[1] - 1.0
                        {
                            return None;
                        }
                    }
                }
            }
            for b in mapped {
                text_stage_bounds = union_rect4(text_stage_bounds, b);
                push_quad(
                    quads,
                    prims,
                    &mut overall,
                    solid_quad(b, text_clip_phys, selection_bg, target_is_linear_fp16),
                )?;
            }
        }

        if placeholder_override.is_none() || placeholder_opacity > 0.0 {
            if let Some(bg) = placeholder_bg
                && bg[3] > 0
                && text_stage_non_empty
            {
                let top = f64::from(border_widths[0]) + f64::from(element.padding[0]);
                let right = f64::from(border_widths[1]) + f64::from(element.padding[1]);
                let bottom = f64::from(border_widths[2]) + f64::from(element.padding[2]);
                let left = f64::from(border_widths[3]) + f64::from(element.padding[3]);
                let content = KurboRect::new(
                    (rect.x0 + left).min(rect.x1),
                    (rect.y0 + top).min(rect.y1),
                    (rect.x1 - right).max(rect.x0),
                    (rect.y1 - bottom).max(rect.y0),
                );
                if content.width() > 0.0 && content.height() > 0.0 {
                    let c_corners = corners
                        .inset(top, right, bottom, left)
                        .clamp_overlap(content.width(), content.height());
                    let c_radii = circular_phys_radii(c_corners, sx, sy)?;
                    let b = map_kurbo_rect(content, sx, sy, tx, ty);
                    text_stage_bounds = union_rect4(text_stage_bounds, b);
                    push_quad(
                        quads,
                        prims,
                        &mut overall,
                        QuadInstance {
                            bounds: b,
                            clip_rect: text_clip_phys,
                            radii: c_radii,
                            border_widths: [0.0; 4],
                            bg_color: rgba_to_target_f32(bg, target_is_linear_fp16),
                            border_or_bg2: [0.0; 4],
                            extra: [0.0; 4],
                        },
                    )?;
                }
            }

            // 祖先传播文本装饰线。
            for draw in &element.propagated_decorations {
                let dr = KurboRect::new(
                    f64::from(draw.rect.x),
                    f64::from(draw.rect.y),
                    f64::from(draw.rect.right()),
                    f64::from(draw.rect.bottom()),
                );
                let draw_rgba = draw.color.resolve(palette, resolve_color);
                emit_decoration_quads(
                    dr,
                    draw_rgba,
                    draw.style,
                    target_is_linear_fp16,
                    sx,
                    sy,
                    tx,
                    ty,
                    text_clip_phys,
                    rounded_clips,
                    text_stage_non_empty,
                    quads,
                    prims,
                    &mut overall,
                    &mut text_stage_bounds,
                )?;
            }

            // 元素自身文本装饰线与 AccessKey 下划线。
            for (kind, dec) in &element.decorations {
                let dr = KurboRect::new(
                    f64::from(dec.x),
                    f64::from(dec.y),
                    f64::from(dec.right()),
                    f64::from(dec.bottom()),
                );
                match kind {
                    DecorationKind::AccessKey => {
                        if text_stage_non_empty && text_rgba[3] > 0 {
                            let b = map_kurbo_rect(dr, sx, sy, tx, ty);
                            text_stage_bounds = union_rect4(text_stage_bounds, b);
                            push_quad(
                                quads,
                                prims,
                                &mut overall,
                                solid_quad(b, text_clip_phys, text_rgba, target_is_linear_fp16),
                            )?;
                        }
                    }
                    DecorationKind::Underline
                    | DecorationKind::Strikethrough
                    | DecorationKind::Overline => {
                        emit_decoration_quads(
                            dr,
                            dec_color,
                            dec_style,
                            target_is_linear_fp16,
                            sx,
                            sy,
                            tx,
                            ty,
                            text_clip_phys,
                            rounded_clips,
                            text_stage_non_empty,
                            quads,
                            prims,
                            &mut overall,
                            &mut text_stage_bounds,
                        )?;
                    }
                    DecorationKind::Caret
                    | DecorationKind::Selection
                    | DecorationKind::PreeditUnderline => {}
                }
            }

            // 文本阴影与双轨字形 run：
            // - Path A（`<= 64 ppem`）：多页格式分离 `MaskR8` / 能量守恒双源 `LcdRgba8`（极性 Stem Darkening LUT）
            //   + `ColorRgba8` 原生 `CBDT`/`CBLC`/`sbix`/`COLR`；
            // - Path B（`> 64 ppem`、可变字体 `>= 24 ppem` 或非等比缩放单色轮廓）：公有领域 `Slug` GPU 二次贝塞尔曲线。
            if !element.text.is_empty() {
                let active_shadows = if let Some(ph) = placeholder_override
                    && ph.text_shadows_explicit
                {
                    ph.text_shadows.as_deref()
                } else {
                    visuals.and_then(|v| v.text_shadows.as_deref())
                };
                if active_shadows.is_some_and(|sh| sh.iter().any(|layer| layer.color.0[3] > 0)) {
                    return None;
                }
                if text_rgba[3] > 0 {
                    let color_f32 = rgba_to_target_f32(text_rgba, target_is_linear_fp16);
                    for run in element.text.iter() {
                        if run.font_size() <= 0.0 {
                            continue;
                        }
                        let phys_size = run.font_size() * sx.max(sy);
                        if !(phys_size.is_finite() && phys_size > 0.0) {
                            return None;
                        }
                        let format = run.color_glyph_format();
                        let smoothing = GlyphSmoothingMode::from_style(run.font_smoothing());
                        let coords = run.normalized_coords();
                        let prefer_slug = format == ColorGlyphFormat::Monochrome
                            && smoothing != GlyphSmoothingMode::Aliased
                            && (!uniform_scale
                                || phys_size > SLUG_PPEM_THRESHOLD
                                || (!coords.is_empty()
                                    && phys_size >= SLUG_VARIABLE_FONT_MIN_PPEM));
                        if !uniform_scale && !prefer_slug {
                            return None;
                        }
                        if format == ColorGlyphFormat::Monochrome
                            && !prefer_slug
                            && phys_size > 256.0
                        {
                            return None;
                        }
                        let raw_skew = run.skew_degrees();
                        let skew_tan = if raw_skew.is_finite() && raw_skew != 0.0 {
                            let clamped = raw_skew
                                .clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG);
                            let tan = f64::from(clamped).to_radians().tan();
                            if tan.is_finite() { tan as f32 } else { 0.0 }
                        } else {
                            0.0
                        };
                        let embolden_amt_phys = if run.embolden() {
                            (crate::paint::font_embolden_logical_amount(run.font_size())
                                * f64::from(sx)) as f32
                        } else {
                            0.0
                        };
                        let embolden_em = if run.embolden() {
                            (crate::paint::font_embolden_logical_amount(run.font_size())
                                / f64::from(run.font_size())) as f32
                        } else {
                            0.0
                        };
                        for &glyph in run.glyphs() {
                            let px = f64::from(glyph.x) * f64::from(sx) + f64::from(tx);
                            let py = f64::from(glyph.y) * f64::from(sy) + f64::from(ty);
                            if !(px.is_finite() && py.is_finite()) {
                                return None;
                            }
                            let px_q = (px * 4.0).round();
                            let px_floor = (px_q * 0.25).floor();
                            let subpixel_x = ((px_q - px_floor * 4.0) as u8).min(3);
                            let py_base = match smoothing {
                                GlyphSmoothingMode::HintedSmooth => py.round(),
                                GlyphSmoothingMode::UnhintedSmooth
                                | GlyphSmoothingMode::Aliased => py.floor(),
                            };

                            if format == ColorGlyphFormat::Monochrome {
                                if prefer_slug {
                                    match try_emit_axis_aligned_slug_glyph(
                                        run,
                                        glyph,
                                        world_phys,
                                        skew_tan,
                                        embolden_em,
                                        coords,
                                        text_clip_phys,
                                        rounded_clips,
                                        color_f32,
                                        slug_cache,
                                        slugs,
                                        prims,
                                        &mut text_stage_bounds,
                                        &mut overall,
                                    ) {
                                        AxisSlugEmit::Handled => continue,
                                        AxisSlugEmit::NoOutline => {
                                            *glyph_fallbacks += 1;
                                            emit_tofu_sprite(
                                                run,
                                                glyph,
                                                sx,
                                                sy,
                                                tx,
                                                ty,
                                                text_clip_phys,
                                                rounded_clips,
                                                color_f32,
                                                atlas,
                                                sprites,
                                                prims,
                                                &mut text_stage_bounds,
                                                &mut overall,
                                            )?;
                                            continue;
                                        }
                                        AxisSlugEmit::BudgetThrottled => {
                                            if !uniform_scale || phys_size > 256.0 {
                                                return None;
                                            }
                                        }
                                        AxisSlugEmit::FallbackElement => return None,
                                    }
                                }

                                let use_lcd = lcd_is_bgr
                                    .filter(|_| smoothing == GlyphSmoothingMode::HintedSmooth);
                                let glyph_res = if use_lcd.is_some() {
                                    atlas.get_or_rasterize_lcd_glyph(
                                        run.font(),
                                        glyph.id,
                                        phys_size,
                                        smoothing,
                                        subpixel_x,
                                        skew_tan,
                                        embolden_amt_phys,
                                        coords,
                                    )
                                } else {
                                    atlas.get_or_rasterize_glyph(
                                        run.font(),
                                        glyph.id,
                                        phys_size,
                                        smoothing,
                                        subpixel_x,
                                        skew_tan,
                                        embolden_amt_phys,
                                        coords,
                                    )
                                };
                                match glyph_res {
                                    Ok(AtlasSlot::Empty) => continue,
                                    Ok(AtlasSlot::Occupied(ar)) => {
                                        // 3-bit LCD 模式编码：bit 0 = is_bgr, bit 1 = is_linear_fp16, bit 2 = stem_darkening_contrast。
                                        let mode_flag = if let Some(is_bgr) = use_lcd {
                                            4.0_f32
                                                + if is_bgr { 1.0 } else { 0.0 }
                                                + if target_is_linear_fp16 { 2.0 } else { 0.0 }
                                        } else {
                                            0.0_f32
                                        };
                                        push_atlas_glyph_sprite(
                                            ar,
                                            px_floor,
                                            py_base,
                                            mode_flag,
                                            text_clip_phys,
                                            rounded_clips,
                                            color_f32,
                                            sprites,
                                            prims,
                                            &mut text_stage_bounds,
                                            &mut overall,
                                        )?;
                                    }
                                    Err(MonoGlyphMiss::NoOutline) => {
                                        *glyph_fallbacks += 1;
                                        emit_tofu_sprite(
                                            run,
                                            glyph,
                                            sx,
                                            sy,
                                            tx,
                                            ty,
                                            text_clip_phys,
                                            rounded_clips,
                                            color_f32,
                                            atlas,
                                            sprites,
                                            prims,
                                            &mut text_stage_bounds,
                                            &mut overall,
                                        )?;
                                    }
                                    Err(MonoGlyphMiss::OversizedOrFull) => return None,
                                }
                            } else {
                                let slot = atlas.get_or_rasterize_color_glyph(
                                    run.font(),
                                    glyph.id,
                                    phys_size,
                                    smoothing,
                                    subpixel_x,
                                    skew_tan,
                                    embolden_amt_phys,
                                    text_rgba,
                                    coords,
                                )?;
                                match slot {
                                    ColorGlyphSlot::Empty => continue,
                                    ColorGlyphSlot::Mono(ar) => {
                                        push_atlas_glyph_sprite(
                                            ar,
                                            px_floor,
                                            py_base,
                                            0.0,
                                            text_clip_phys,
                                            rounded_clips,
                                            color_f32,
                                            sprites,
                                            prims,
                                            &mut text_stage_bounds,
                                            &mut overall,
                                        )?;
                                    }
                                    ColorGlyphSlot::Color {
                                        rect: ar,
                                        dest_rel_bounds,
                                        use_linear: base_linear,
                                        is_bitmap,
                                    } => {
                                        let gw = dest_rel_bounds[2] - dest_rel_bounds[0];
                                        let gh = dest_rel_bounds[3] - dest_rel_bounds[1];
                                        if !(gw.is_finite()
                                            && gh.is_finite()
                                            && gw > 0.0
                                            && gh > 0.0)
                                        {
                                            continue;
                                        }
                                        let gx0 = (px as f32) + dest_rel_bounds[0];
                                        let gy0 = (py as f32) + dest_rel_bounds[1];
                                        let has_bitmap_skew = is_bitmap && skew_tan != 0.0;
                                        let is_fractional = (gx0 - gx0.round()).abs() > 1e-3
                                            || (gy0 - gy0.round()).abs() > 1e-3;
                                        let use_linear =
                                            base_linear || is_fractional || has_bitmap_skew;
                                        let (origin_axis_x, axis_y_flags, uv_rect, gb) =
                                            if use_linear {
                                                // 向外各扩 1 个源纹素以对齐 `uv_padded()` 的透明保护环，避免双线性缩边或渗色。
                                                let pad_x = gw / f32::from(ar.w.max(1));
                                                let pad_y = gh / f32::from(ar.h.max(1));
                                                let aw = gw + 2.0 * pad_x;
                                                let ah = gh + 2.0 * pad_y;
                                                if has_bitmap_skew {
                                                    // 绕基线原点 `(px, py)` 施加与单色轮廓同向的水平斜切 `x' = x - skew_tan * y`。
                                                    let rx0 = dest_rel_bounds[0] - pad_x;
                                                    let ry0 = dest_rel_bounds[1] - pad_y;
                                                    let ox = (px as f32) + rx0 - skew_tan * ry0;
                                                    let oy = (py as f32) + ry0;
                                                    let ay_x = -skew_tan * ah;
                                                    let min_x = ox
                                                        .min(ox + aw)
                                                        .min(ox + ay_x)
                                                        .min(ox + aw + ay_x);
                                                    let max_x = ox
                                                        .max(ox + aw)
                                                        .max(ox + ay_x)
                                                        .max(ox + aw + ay_x);
                                                    (
                                                        [ox, oy, aw, 0.0],
                                                        [ay_x, ah, 1.0, 1.0],
                                                        ar.uv_padded(),
                                                        [min_x, oy, max_x, oy + ah],
                                                    )
                                                } else {
                                                    let ox = gx0 - pad_x;
                                                    let oy = gy0 - pad_y;
                                                    (
                                                        [ox, oy, aw, 0.0],
                                                        [0.0, ah, 1.0, 1.0],
                                                        ar.uv_padded(),
                                                        [ox, oy, ox + aw, oy + ah],
                                                    )
                                                }
                                            } else {
                                                let ox = gx0.round();
                                                let oy = gy0.round();
                                                (
                                                    [ox, oy, gw, 0.0],
                                                    [0.0, gh, 0.0, 1.0],
                                                    ar.uv_tight(),
                                                    [ox, oy, ox + gw, oy + gh],
                                                )
                                            };
                                        let clipped = intersect_rect4(gb, text_clip_phys);
                                        if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
                                            continue;
                                        }
                                        if !rounded_clips.is_empty()
                                            && !all_rounded_clips_contain(
                                                rounded_clips,
                                                gb,
                                                [0.0; 4],
                                            )
                                        {
                                            return None;
                                        }
                                        text_stage_bounds = union_rect4(text_stage_bounds, gb);
                                        overall = union_rect4(overall, clipped);
                                        let si = sprites.len();
                                        sprites.push(SpriteInstance {
                                            page_kind: ar.kind,
                                            page: ar.page,
                                            origin_axis_x,
                                            axis_y_flags,
                                            uv_rect,
                                            clip_rect: text_clip_phys,
                                            color: [1.0, 1.0, 1.0, 1.0],
                                        });
                                        prims.push(ForegroundPrim::Sprite(si));
                                    }
                                    ColorGlyphSlot::NeedsTofu => {
                                        *glyph_fallbacks += 1;
                                        emit_tofu_sprite(
                                            run,
                                            glyph,
                                            sx,
                                            sy,
                                            tx,
                                            ty,
                                            text_clip_phys,
                                            rounded_clips,
                                            color_f32,
                                            atlas,
                                            sprites,
                                            prims,
                                            &mut text_stage_bounds,
                                            &mut overall,
                                        )?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 内联光标：仅在 `caret_visible` 时发射绘制，但外接检测包含其静止槽位，避免闪烁切换管线归属。
        if let Some(caret) = element.caret
            && text_stage_non_empty
        {
            let caret_bounds =
                crate::paint::snap_axis_aligned_caret(caret, element.caret_clamp_x, sx, sy, tx, ty);
            if !rounded_clips.is_empty()
                && !all_rounded_clips_contain(rounded_clips, caret_bounds, [0.0; 4])
            {
                return None;
            }
            text_stage_bounds = union_rect4(text_stage_bounds, caret_bounds);
            if caret_visible {
                let caret_current = style
                    .text_color()
                    .map(resolve_color)
                    .unwrap_or(palette.caret);
                let caret_rgba = visuals.map_or(caret_current, |v| {
                    v.caret_color.resolve_with_current(
                        caret_current,
                        || caret_current,
                        resolve_color,
                    )
                });
                if caret_rgba[3] > 0 {
                    push_quad(
                        quads,
                        prims,
                        &mut overall,
                        solid_quad(
                            caret_bounds,
                            text_clip_phys,
                            caret_rgba,
                            target_is_linear_fp16,
                        ),
                    )?;
                }
            }
        }

        // 若自身存在圆角 `overflow: hidden`（如 `<Badge class="overflow-hidden rounded-4xl">`），
        // 确认全部文字/选区/装饰/光标图元均严格落在内边距圆角矩形内部；越界则回退 Vello。
        if let Some((sr_rect, sr_radii)) = self_rounded_clip
            && text_stage_bounds[2] > text_stage_bounds[0]
            && text_stage_bounds[3] > text_stage_bounds[1]
            && !all_rounded_clips_contain(&[(sr_rect, sr_radii)], text_stage_bounds, [0.0; 4])
        {
            return None;
        }
    }

    // 8. 外轮廓（位于自身 `overflow` 裁剪之外，使用外层 `clip_phys`）。
    let outline_w = style.outline_width();
    let outline_style = visuals.map_or(BorderStyleVal::Solid, |v| v.outline_style);
    if outline_w > 0.0 && !outline_style.suppresses_border_width() {
        let outline_rgba = style.outline_color().map_or(palette.ring, resolve_color);
        if outline_rgba[3] > 0 {
            let offset = f64::from(style.outline_offset());
            let w = f64::from(outline_w);
            let outer_rect = KurboRect::new(
                rect.x0 - offset - w,
                rect.y0 - offset - w,
                rect.x1 + offset + w,
                rect.y1 + offset + w,
            );
            if outer_rect.width() > 0.0 && outer_rect.height() > 0.0 {
                let outer_corners = outline_outer_corners(outer_rect, corners, offset, w);
                let out_radii = circular_phys_radii(outer_corners, sx, sy)?;
                let phys_w_x = outline_w * sx;
                let phys_w_y = outline_w * sy;
                let has_r = out_radii.iter().any(|&r| r > 0.0);
                if has_r && (phys_w_x - phys_w_y).abs() > 1e-4 {
                    return None;
                }
                let ob = map_kurbo_rect(outer_rect, sx, sy, tx, ty);
                let extra_mode = match outline_style {
                    BorderStyleVal::Solid | BorderStyleVal::Auto => 0.0_f32,
                    BorderStyleVal::Dashed => {
                        if !super::sdf_backdrop::can_lower_sdf_dashed_ring(
                            ob,
                            out_radii,
                            phys_w_x,
                            uniform_scale,
                        ) {
                            return None;
                        }
                        3.0_f32
                    }
                    _ => return None,
                };
                push_quad(
                    quads,
                    prims,
                    &mut overall,
                    QuadInstance {
                        bounds: ob,
                        clip_rect: clip_phys,
                        radii: out_radii,
                        border_widths: [phys_w_y, phys_w_x, phys_w_y, phys_w_x],
                        bg_color: [0.0; 4],
                        border_or_bg2: rgba_to_target_f32(outline_rgba, target_is_linear_fp16),
                        extra: [extra_mode, 0.0, 0.0, 0.0],
                    },
                )?;
            }
        }
    }

    if overall[2] <= overall[0] || overall[3] <= overall[1] {
        overall = [0.0; 4];
    }
    Some(overall)
}

/// 经单源图标着色规则解析后的单色矢量图标绘制参数（`emit_icon_sprite` 与合成器离载共用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedIconSpritePaint {
    pub(crate) rgba: [u8; 4],
    pub(crate) fill_explicit: bool,
    pub(crate) stroke_explicit: bool,
    pub(crate) has_fill: bool,
    pub(crate) has_stroke: bool,
}

/// 解析图标的单色精灵着色参数：
/// - `Ok(Some(paint))`：可作为单色矢量精灵光栅化；
/// - `Ok(None)`：全透明无可见像素；
/// - `Err(())`：多色或半透明多路径重叠，须回退 Vello。
pub(crate) fn resolve_icon_sprite_paint(
    icon: &IconElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
) -> Result<Option<ResolvedIconSpritePaint>, ()> {
    let base_color = style.text_color().map_or(palette.text, resolve_color);
    let fill_override = visuals.map_or(&IconPaint::Unset, |v| &v.fill);
    let stroke_override = visuals.map_or(&IconPaint::Unset, |v| &v.stroke);
    let fill_paint = fill_override.resolve_with_current(base_color, resolve_color);
    let stroke_paint = stroke_override.resolve_with_current(base_color, resolve_color);
    let fill_explicit = !matches!(fill_override, IconPaint::Unset);
    let stroke_explicit = !matches!(stroke_override, IconPaint::Unset);

    let mut active_color: Option<[u8; 4]> = None;
    let mut draw_ops = 0_u32;
    let mut has_fill = false;
    let mut has_stroke = false;
    for path in icon.shape().paths() {
        let should_fill = path.is_filled() || fill_explicit;
        let should_stroke = !path.is_filled() || stroke_explicit;
        if should_fill
            && let Some(fp) = fill_paint
            && fp[3] > 0
        {
            if let Some(prev) = active_color
                && prev != fp
            {
                return Err(());
            }
            active_color = Some(fp);
            has_fill = true;
            draw_ops += 1;
        }
        if should_stroke
            && icon.stroke() > 0.0
            && let Some(sp) = stroke_paint
            && sp[3] > 0
        {
            if let Some(prev) = active_color
                && prev != sp
            {
                return Err(());
            }
            active_color = Some(sp);
            has_stroke = true;
            draw_ops += 1;
        }
    }
    let Some(icon_rgba) = active_color else {
        return Ok(None);
    };
    if draw_ops > 1 && icon_rgba[3] < 255 {
        return Err(());
    }
    Ok(Some(ResolvedIconSpritePaint {
        rgba: icon_rgba,
        fill_explicit,
        stroke_explicit,
        has_fill,
        has_stroke,
    }))
}

#[allow(clippy::too_many_arguments)]
fn emit_icon_sprite(
    icon: &IconElement,
    world_phys: [f32; 6],
    is_axis_aligned_positive: bool,
    target_is_linear_fp16: bool,
    clip_phys: [f32; 4],
    rounded_clips: &[([f32; 4], [f32; 4])],
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
    atlas: &mut SdfMaskAtlas,
    sprites: &mut Vec<SpriteInstance>,
    prims: &mut Vec<ForegroundPrim>,
) -> Option<[f32; 4]> {
    let icon_scale = icon.scale();
    if !(icon_scale.is_finite() && icon_scale > 0.0) {
        return Some([0.0; 4]);
    }
    let [a, b, c, d, tx, ty] = world_phys;
    let scale_x_sq = a * a + b * b;
    let scale_y_sq = c * c + d * d;
    let dot_xy = a * c + b * d;
    if !(scale_x_sq.is_finite()
        && scale_y_sq.is_finite()
        && dot_xy.is_finite()
        && scale_x_sq > 1e-8
        && scale_y_sq > 1e-8)
    {
        return None;
    }
    // 要求正交各向同性缩放（允许任意旋转与镜像翻转，拒绝非等比缩放与斜切）。
    let phys_s = scale_x_sq.sqrt();
    let phys_sy = scale_y_sq.sqrt();
    if (phys_s - phys_sy).abs() > 1e-3 * phys_s.max(1.0) || dot_xy.abs() > 1e-3 * scale_x_sq {
        return None;
    }

    let paint = match resolve_icon_sprite_paint(icon, style, visuals, palette) {
        Ok(Some(p)) => p,
        Ok(None) => return Some([0.0; 4]),
        Err(()) => return None,
    };
    let icon_rgba = paint.rgba;

    let slot = atlas.get_or_rasterize_icon(
        icon,
        phys_s,
        paint.fill_explicit,
        paint.stroke_explicit,
        paint.has_fill,
        paint.has_stroke,
    )?;
    let AtlasSlot::Occupied(ar) = slot else {
        return Some([0.0; 4]);
    };

    let rect = icon.rect();
    let side = ICON_DESIGN_SIZE * icon_scale;
    let origin_x = rect.x + (rect.width - side) * 0.5;
    let origin_y = rect.y + (rect.height - side) * 0.5;
    let p_orig_x = a * origin_x + c * origin_y + tx;
    let p_orig_y = b * origin_x + d * origin_y + ty;

    let int_aligned = is_axis_aligned_positive
        && (p_orig_x - p_orig_x.round()).abs() < 1e-3
        && (p_orig_y - p_orig_y.round()).abs() < 1e-3;

    let (origin, axis_x, axis_y, uv_rect, use_linear) = if int_aligned {
        let ox = p_orig_x.round() + f32::from(ar.bearing_x);
        let oy = p_orig_y.round() + f32::from(ar.bearing_y);
        (
            [ox, oy],
            [f32::from(ar.w), 0.0],
            [0.0, f32::from(ar.h)],
            ar.uv_tight(),
            0.0_f32,
        )
    } else {
        let ux = [a / phys_s, b / phys_s];
        let uy = [c / phys_s, d / phys_s];
        let lx0 = f32::from(ar.bearing_x) - 1.0;
        let ly0 = f32::from(ar.bearing_y) - 1.0;
        let ew = f32::from(ar.w) + 2.0;
        let eh = f32::from(ar.h) + 2.0;
        let ox = p_orig_x + lx0 * ux[0] + ly0 * uy[0];
        let oy = p_orig_y + lx0 * ux[1] + ly0 * uy[1];
        (
            [ox, oy],
            [ew * ux[0], ew * ux[1]],
            [eh * uy[0], eh * uy[1]],
            ar.uv_padded(),
            1.0_f32,
        )
    };

    let c0 = origin;
    let c1 = [origin[0] + axis_x[0], origin[1] + axis_x[1]];
    let c2 = [origin[0] + axis_y[0], origin[1] + axis_y[1]];
    let c3 = [
        origin[0] + axis_x[0] + axis_y[0],
        origin[1] + axis_x[1] + axis_y[1],
    ];
    let sprite_aabb = [
        c0[0].min(c1[0]).min(c2[0]).min(c3[0]),
        c0[1].min(c1[1]).min(c2[1]).min(c3[1]),
        c0[0].max(c1[0]).max(c2[0]).max(c3[0]),
        c0[1].max(c1[1]).max(c2[1]).max(c3[1]),
    ];
    if !rounded_clips.is_empty() && !all_rounded_clips_contain(rounded_clips, sprite_aabb, [0.0; 4])
    {
        return None;
    }
    let clipped = intersect_rect4(sprite_aabb, clip_phys);
    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
        return Some([0.0; 4]);
    }

    let si = sprites.len();
    sprites.push(SpriteInstance {
        page_kind: ar.kind,
        page: ar.page,
        origin_axis_x: [origin[0], origin[1], axis_x[0], axis_x[1]],
        axis_y_flags: [axis_y[0], axis_y[1], use_linear, 0.0],
        uv_rect,
        clip_rect: clip_phys,
        color: rgba_to_target_f32(icon_rgba, target_is_linear_fp16),
    });
    prims.push(ForegroundPrim::Sprite(si));
    Some(clipped)
}

#[allow(clippy::too_many_arguments)]
fn emit_tofu_sprite(
    run: &TextRun,
    glyph: PositionedGlyph,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    text_clip_phys: [f32; 4],
    rounded_clips: &[([f32; 4], [f32; 4])],
    color_f32: [f32; 4],
    atlas: &mut SdfMaskAtlas,
    sprites: &mut Vec<SpriteInstance>,
    prims: &mut Vec<ForegroundPrim>,
    text_stage_bounds: &mut [f32; 4],
    overall: &mut [f32; 4],
) -> Option<()> {
    let size = run.font_size().max(1.0);
    let advance = glyph.advance.max(size * 0.25);
    let inset = (advance * 0.12).min(size * 0.12);
    let left = (glyph.x + inset) * sx + tx;
    let right = (glyph.x + advance - inset) * sx + tx;
    let top = (run.baseline() - size * 0.72) * sy + ty;
    let bottom = (run.baseline() + size * 0.12) * sy + ty;
    if !(left.is_finite() && right.is_finite() && top.is_finite() && bottom.is_finite()) {
        return None;
    }
    if right <= left || bottom <= top {
        return Some(());
    }
    let stroke_w = ((size * 0.08).clamp(1.0, 2.0) * sx).clamp(0.5, 4.0);
    let half_pad = (stroke_w * 0.5).ceil();
    let gx0 = (left - half_pad).floor();
    let gy0 = (top - half_pad).floor();
    let gx1 = (right + half_pad).ceil();
    let gy1 = (bottom + half_pad).ceil();
    let tw = (gx1 - gx0) as i64;
    let th = (gy1 - gy0) as i64;
    if tw <= 0 || th <= 0 {
        return Some(());
    }
    if tw > i64::from(MAX_TILE_DIM) || th > i64::from(MAX_TILE_DIM) {
        return None;
    }
    let ar = atlas.get_or_rasterize_tofu(tw as u16, th as u16, stroke_w)?;
    let gw = f32::from(ar.w);
    let gh = f32::from(ar.h);
    let gb = [gx0, gy0, gx0 + gw, gy0 + gh];
    let clipped = intersect_rect4(gb, text_clip_phys);
    if clipped[2] <= clipped[0] || clipped[3] <= clipped[1] {
        return Some(());
    }
    if !rounded_clips.is_empty() && !all_rounded_clips_contain(rounded_clips, gb, [0.0; 4]) {
        return None;
    }
    *text_stage_bounds = union_rect4(*text_stage_bounds, gb);
    *overall = union_rect4(*overall, clipped);
    let si = sprites.len();
    sprites.push(SpriteInstance {
        page_kind: ar.kind,
        page: ar.page,
        origin_axis_x: [gx0, gy0, gw, 0.0],
        axis_y_flags: [0.0, gh, 0.0, 0.0],
        uv_rect: ar.uv_tight(),
        clip_rect: text_clip_phys,
        color: color_f32,
    });
    prims.push(ForegroundPrim::Sprite(si));
    Some(())
}

type RoundedClipPhys = ([f32; 4], [f32; 4]);

#[allow(clippy::too_many_arguments)]
fn resolve_self_overflow_clip(
    rect: KurboRect,
    border_widths: [f32; 4],
    corners: CornerRadii,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    clip_phys: [f32; 4],
) -> Option<([f32; 4], Option<RoundedClipPhys>)> {
    let clip_x = style.effective_overflow_x().clips();
    let clip_y = style.effective_overflow_y().clips();
    if !clip_x && !clip_y {
        return Some((clip_phys, None));
    }
    let (gl, gr) = scrollbar_gutter_insets(style, visuals);
    let b_top = f64::from(border_widths[0]);
    let b_right = f64::from(border_widths[1] + gr);
    let b_bottom = f64::from(border_widths[2]);
    let b_left = f64::from(border_widths[3] + gl);
    let pad_box = KurboRect::new(
        (rect.x0 + b_left).min(rect.x1),
        (rect.y0 + b_top).min(rect.y1),
        (rect.x1 - b_right).max(rect.x0),
        (rect.y1 - b_bottom).max(rect.y0),
    );
    let px0 = (pad_box.x0 as f32) * sx + tx;
    let py0 = (pad_box.y0 as f32) * sy + ty;
    let px1 = (pad_box.x1 as f32) * sx + tx;
    let py1 = (pad_box.y1 as f32) * sy + ty;
    if clip_x && clip_y {
        let pad_corners = corners
            .inset(b_top, b_right, b_bottom, b_left)
            .clamp_overlap(pad_box.width(), pad_box.height());
        let pad_phys = [px0, py0, px1, py1];
        let eff_clip = intersect_rect4(clip_phys, pad_phys);
        if pad_corners.is_zero() {
            Some((eff_clip, None))
        } else {
            let sr = circular_phys_radii(pad_corners, sx, sy)?;
            Some((eff_clip, Some((pad_phys, sr))))
        }
    } else if clip_x {
        Some((
            intersect_rect4(clip_phys, [px0, clip_phys[1], px1, clip_phys[3]]),
            None,
        ))
    } else {
        Some((
            intersect_rect4(clip_phys, [clip_phys[0], py0, clip_phys[2], py1]),
            None,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_decoration_quads(
    dec_rect: KurboRect,
    paint: [u8; 4],
    dec_style: TextDecorationStyleVal,
    target_is_linear_fp16: bool,
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
    text_clip_phys: [f32; 4],
    rounded_clips: &[([f32; 4], [f32; 4])],
    text_stage_non_empty: bool,
    quads: &mut Vec<QuadInstance>,
    prims: &mut Vec<ForegroundPrim>,
    overall: &mut [f32; 4],
    text_stage_bounds: &mut [f32; 4],
) -> Option<()> {
    if paint[3] == 0
        || !dec_rect.width().is_finite()
        || !dec_rect.height().is_finite()
        || dec_rect.width() <= 0.0
        || dec_rect.height() <= 0.0
    {
        return Some(());
    }
    let mut emit_rect = |r: KurboRect| -> Option<()> {
        if !text_stage_non_empty {
            return Some(());
        }
        let b = map_kurbo_rect(r, sx, sy, tx, ty);
        if !rounded_clips.is_empty() && !all_rounded_clips_contain(rounded_clips, b, [0.0; 4]) {
            return None;
        }
        *text_stage_bounds = union_rect4(*text_stage_bounds, b);
        let clipped = intersect_rect4(b, text_clip_phys);
        if clipped[2] > clipped[0] && clipped[3] > clipped[1] {
            *overall = union_rect4(*overall, clipped);
            let qi = quads.len();
            quads.push(solid_quad(b, text_clip_phys, paint, target_is_linear_fp16));
            prims.push(ForegroundPrim::Quad(qi));
        }
        Some(())
    };
    match dec_style {
        TextDecorationStyleVal::Solid => emit_rect(dec_rect),
        TextDecorationStyleVal::Double => {
            let (stripe, gap) = double_decoration_metrics(dec_rect.height());
            emit_rect(KurboRect::new(
                dec_rect.x0,
                dec_rect.y0,
                dec_rect.x1,
                dec_rect.y0 + stripe,
            ))?;
            emit_rect(KurboRect::new(
                dec_rect.x0,
                dec_rect.y0 + stripe + gap,
                dec_rect.x1,
                dec_rect.y0 + stripe * 2.0 + gap,
            ))
        }
        TextDecorationStyleVal::Dashed
        | TextDecorationStyleVal::Dotted
        | TextDecorationStyleVal::Wavy => None,
    }
}

#[inline]
fn has_active_outline(style: ResolvedStyle, visuals: Option<&PaintVisuals>) -> bool {
    let width = style.outline_width();
    let outline_style = visuals.map_or(BorderStyleVal::Solid, |v| v.outline_style);
    width > 0.0 && !outline_style.suppresses_border_width()
}

#[inline]
fn map_kurbo_rect(r: KurboRect, sx: f32, sy: f32, tx: f32, ty: f32) -> [f32; 4] {
    [
        (r.x0 as f32) * sx + tx,
        (r.y0 as f32) * sy + ty,
        (r.x1 as f32) * sx + tx,
        (r.y1 as f32) * sy + ty,
    ]
}

#[inline]
fn solid_quad(
    bounds: [f32; 4],
    clip_rect: [f32; 4],
    rgba: [u8; 4],
    target_is_linear_fp16: bool,
) -> QuadInstance {
    QuadInstance {
        bounds,
        clip_rect,
        radii: [0.0; 4],
        border_widths: [0.0; 4],
        bg_color: rgba_to_target_f32(rgba, target_is_linear_fp16),
        border_or_bg2: [0.0; 4],
        extra: [0.0; 4],
    }
}
