//! 场景绘制入口：把保留的绘制记录编码进 `vello_gpu::Scene`。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按每条记录的平移与
//! 有效裁剪编码一次（ADR-0010 / ADR-0048）。记录重建与 damage 的产出在
//! [`records`]；滚动条几何同时供宿主命中测试使用；圆角形状、边框与外轮廓、
//! 多层/内阴影及背景渐变原语分别位于 [`shape`]、[`border`]、[`shadow`] 与 [`gradient`]。

mod border;
mod gradient;
mod gradient_avg;
mod gradient_bands;
mod gradient_build;
mod gradient_overlay;
mod gradient_project;
mod gradient_radial;
mod gradient_stops;
mod gradient_subdiv;
mod records;
mod scale;
mod scrollbar;
mod shadow;
mod shape;
mod text_effects;

use std::borrow::Cow;

pub use records::{PaintCache, PaintStats};
pub use scrollbar::Scrollbar;

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::filter_effects::Filter;
use vello_gpu::kurbo::{
    Affine, BezPath, Point as KurboPoint, Rect as KurboRect, RoundedRect, Shape, Stroke,
};
use vello_gpu::peniko::{Fill, ImageBrush, ImageQuality, ImageSampler};
use vello_gpu::{ImageSource, TextureId, TextureRegion};

use zenui_style::cascade::{
    ImageRenderingVal, LengthPercentageOrAuto, TextDecorationLineFlags, TextDecorationStyleVal,
    TextDecorationThicknessVal,
};

use crate::gpu::{RenderError, RenderPalette, resolve_color};
use crate::icon::{IconCommand, IconElement};
use crate::image::ImageElement;
use crate::layout::geometry::Rect;
use crate::scene::{
    DecorationKind, DynamicColorOverride, PaintElement, PaintVisuals, ResolvedStyle, TextRun,
    Visual, VisualLineIndex, effective_decoration_flags, resolve_decoration_thickness,
};
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

pub(crate) use self::records::PaintFrame;
use self::records::PaintItem;
use self::scale::PaintScale;
use self::scrollbar::RADIUS;
use self::shape::{CornerRadii, build_rounded_rect_path};
use self::text_effects::{
    TextShadowMask, build_cutout_path, build_union_path, decoration_style_extents,
    filter_selection_rects_for_decorations, paint_text_decoration, paint_text_shadows,
};

/// 供高斯模糊阴影滤镜层共享的设备空间中间纹理预算上下文。
///
/// `vello_gpu` 按每轴中间纹理预算分配滤镜层纹理（默认上限 `max(4096, scene_dim + 512)` 并受设备
/// `max_texture_dimension_2d` 约束），并在两端各预留 `3σ` 滤波外扩、tile 对齐与 `FILTER_ATLAS_PADDING = 6`；
/// 在提交滤镜前统一夹紧 `std_deviation` 可防止超大合法 CSS `blur` 触发 `IntermediateTextureError::TooLarge`
/// 或过度膨胀常驻显存。
#[derive(Clone, Copy)]
pub(super) struct FilterBlurCtx {
    max_filter_w: u32,
    max_filter_h: u32,
    scene_w: u32,
    scene_h: u32,
    transform_coeffs: [f32; 4],
    window_scale: f32,
}

impl FilterBlurCtx {
    fn from_item(
        item: &PaintItem,
        window_scale: f32,
        scene_w: u32,
        scene_h: u32,
        max_filter_dims: (u32, u32),
    ) -> Self {
        let [a, b, c, d, _, _] = item.transform.components();
        Self {
            max_filter_w: max_filter_dims.0,
            max_filter_h: max_filter_dims.1,
            scene_w,
            scene_h,
            transform_coeffs: [a, b, c, d],
            window_scale: window_scale.max(1e-6),
        }
    }

    /// 变换矩阵双轴缩放均为零或非有限时返回 `true`（此时源几何本身已退化为零面积，不应绘制）。
    pub(super) fn is_degenerate(self) -> bool {
        let [a, b, c, d] = self.transform_coeffs;
        let sx = (a.abs() + c.abs()) * self.window_scale;
        let sy = (b.abs() + d.abs()) * self.window_scale;
        (!sx.is_finite() || sx <= 1e-6) && (!sy.is_finite() || sy <= 1e-6)
    }
}

/// 将请求的高斯标准差夹紧到当前每轴中间纹理尺寸预算内；若源几何或变换退化/无剩余滤镜预算则返回 `0.0`。
pub(super) fn clamp_filter_blur_sigma(
    ctx: FilterBlurCtx,
    requested_sigma: f32,
    src_local_rect: KurboRect,
    grows_with_blur: bool,
) -> f32 {
    if !requested_sigma.is_finite() || requested_sigma <= 0.0 {
        return 0.0;
    }
    let [a, b, c, d] = ctx.transform_coeffs;
    let w = src_local_rect.width().max(0.0) as f32;
    let h = src_local_rect.height().max(0.0) as f32;
    let src_dev_w = (w * a.abs() + h * c.abs()) * ctx.window_scale;
    let src_dev_h = (w * b.abs() + h * d.abs()) * ctx.window_scale;
    let scale_x = (a.abs() + c.abs()) * ctx.window_scale;
    let scale_y = (b.abs() + d.abs()) * ctx.window_scale;
    if (!scale_x.is_finite() || scale_x <= 1e-6) && (!scale_y.is_finite() || scale_y <= 1e-6) {
        return 0.0;
    }

    // `vello_common` 精确开销：`2 * FILTER_ATLAS_PADDING (12)` + 源盒 tile 向上取整（<= 8）
    // + `2 * pad` tile 向上取整（<= 8）= 28 物理像素。
    const EXACT_OVERHEAD_PX: f32 = 28.0;

    let axis_limit = |src_dev: f32, scene_dim: u32, max_dim: u32, axis_scale: f32| -> f32 {
        if !axis_scale.is_finite() || axis_scale <= 1e-6 {
            return f32::INFINITY;
        }
        let max_f = max_dim as f32;
        let scene_snapped = scene_dim.next_multiple_of(4) as f32;
        let by_scene = ((max_f - scene_snapped - EXACT_OVERHEAD_PX) / (12.0 * axis_scale)).max(0.0);
        let by_src = if !src_dev.is_finite() {
            0.0
        } else if grows_with_blur {
            // `inset` 阴影外包壳按 `3σ + 4` 双向外扩：源宽为 `src_dev + (6σ + 8) * axis_scale`，
            // 再加 `6σ * axis_scale` 滤镜外扩与 28px 精确对齐/图集开销。
            ((max_f - src_dev - 8.0 * axis_scale - EXACT_OVERHEAD_PX) / (12.0 * axis_scale))
                .max(0.0)
        } else {
            ((max_f - src_dev - EXACT_OVERHEAD_PX) / (6.0 * axis_scale)).max(0.0)
        };
        by_src.max(by_scene)
    };

    let max_x = axis_limit(src_dev_w, ctx.scene_w, ctx.max_filter_w, scale_x);
    let max_y = axis_limit(src_dev_h, ctx.scene_h, ctx.max_filter_h, scale_y);
    requested_sigma.min(max_x).min(max_y).max(0.0)
}

/// 元素自身已压入 `vello_gpu::Scene` 裁剪栈的 `overflow` 裁剪几何（逻辑坐标，位于 `item_transform` 下）。
#[derive(Clone)]
pub(super) enum SelfOverflowClip {
    Rect(KurboRect),
    Path(BezPath),
}

impl SelfOverflowClip {
    fn to_path(&self) -> BezPath {
        match self {
            Self::Rect(r) => r.to_path(0.1),
            Self::Path(p) => p.clone(),
        }
    }

    fn push_to(&self, target: &mut vello_gpu::Scene) {
        match self {
            Self::Rect(r) => target.push_clip_rect(r),
            Self::Path(p) => target.push_clip_path(p),
        }
    }
}

/// 当前绘制条目在 `vello_gpu::Scene` 上激活的非隔离裁剪栈状态，供滤镜层协调后置裁剪。
#[derive(Clone)]
pub(super) struct ActiveClips {
    /// 物理坐标下的条目视口/滚动裁剪（若激活，则以 `Affine::IDENTITY` 压在 `raw_clips` 栈底）。
    pub(super) item_clip: Option<KurboRect>,
    /// 逻辑坐标下的元素自身 `overflow` 裁剪（若激活，则以 `item_transform` 压在 `item_clip` 之上）。
    pub(super) self_clip: Option<SelfOverflowClip>,
    /// 当前条目的完整物理仿射变换（`item.transform * window_scale`）。
    pub(super) item_transform: Affine,
}

/// 在 `vello_gpu 0.4.0` 中以严格“未裁源输入 → 高斯模糊 → 后置裁剪输出”语义执行滤镜层。
///
/// `vello_gpu::Scene::push_clip_path`/`push_clip_rect` 是非隔离源裁剪，且会被 `push_filter_layer`
/// 在模糊前重放到滤镜视口、合成时不再裁剪输出；同时 `push_layer(Some(clip), ..., Some(filter))` 在
/// `raw_clips` 非空时存在上游平移坐标系错位。本协调器根据 `(item_clip, local_clip)` 组合临时清空
/// `raw_clips`、用 `push_clip_layer` 将后置裁剪烘焙到隔离图层后再压入滤镜层，结束时精确还原裁剪栈。
pub(super) fn with_clipped_filter_layer(
    target: &mut vello_gpu::Scene,
    clips: &ActiveClips,
    inner_clip: Option<(&BezPath, Fill)>,
    filter: Filter,
    draw_fn: impl FnOnce(&mut vello_gpu::Scene),
) {
    // 1. 临时弹出 `self_clip`，使 `raw_clips` 至多只剩 `item_clip`。
    debug_assert!(
        inner_clip.is_none() || clips.self_clip.is_none(),
        "inner_clip must not silently override an active self_overflow_clip"
    );
    if clips.self_clip.is_some() {
        target.pop_clip();
    }

    let local_clip: Option<(Cow<'_, BezPath>, Fill)> = if let Some((path, rule)) = inner_clip {
        Some((Cow::Borrowed(path), rule))
    } else {
        clips
            .self_clip
            .as_ref()
            .map(|sc| (Cow::Owned(sc.to_path()), Fill::NonZero))
    };

    match (clips.item_clip, local_clip) {
        (None, None) => {
            target.push_filter_layer(filter);
            draw_fn(target);
            target.pop_layer();
        }
        (None, Some((path, rule))) => {
            // `raw_clips` 为空：单层 `push_layer(Some(path), ..., Some(filter))` 零错位且零额外包裹层。
            target.set_fill_rule(rule);
            target.push_layer(Some(path.as_ref()), None, None, None, Some(filter));
            target.set_fill_rule(Fill::NonZero);
            draw_fn(target);
            target.pop_layer();
        }
        (Some(ic), None) => {
            target.pop_clip();
            target.reset_transform();
            target.set_fill_rule(Fill::NonZero);
            target.push_clip_layer(&ic.to_path(0.1));
            target.set_transform(clips.item_transform);
            target.push_filter_layer(filter);
            draw_fn(target);
            target.pop_layer();
            target.pop_layer();
            target.reset_transform();
            target.push_clip_rect(&ic);
            target.set_transform(clips.item_transform);
        }
        (Some(ic), Some((path, rule))) => {
            // `push_clip_layer` 不调用 `push_root_viewport`，在 `item_transform` 下将 `path ∩ ic`
            // 烘焙到 `L0.props.clip_path`；随后弹出 `ic` 使 `L1` 滤镜层输入完全无裁剪。
            target.set_fill_rule(rule);
            target.push_clip_layer(path.as_ref());
            target.set_fill_rule(Fill::NonZero);
            target.pop_clip();
            target.push_filter_layer(filter);
            draw_fn(target);
            target.pop_layer();
            target.pop_layer();
            target.reset_transform();
            target.push_clip_rect(&ic);
            target.set_transform(clips.item_transform);
        }
    }

    // 2. 精确还原 `self_clip`。
    if let Some(sc) = &clips.self_clip {
        sc.push_to(target);
    }
}

pub(crate) fn encode(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    max_filter_dims: (u32, u32),
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
) -> Result<u64, RenderError> {
    // 目标尺寸已经是物理像素；`physical_rect` 才把逻辑坐标乘以 scale。
    let scene_w = u32::from(target.width());
    let scene_h = u32::from(target.height());
    let viewport_clip = KurboRect::new(0.0, 0.0, f64::from(scene_w), f64::from(scene_h));
    let mut glyph_fallbacks = 0;
    let mut tile_budget = gradient::MAX_FRAME_BG_TILES;
    for item in &frame.items {
        let item_opacity = item.element.resolved.opacity().clamp(0.0, 1.0);
        if item_opacity <= 0.0 {
            continue;
        }
        let has_opacity_layer = item_opacity < 1.0;
        if has_opacity_layer {
            target.push_opacity_layer(item_opacity);
        }
        // 裁剪在场景坐标中保持稳定；绘制变换只作用于内容本身。
        let clip = physical_rect(item.clip, scale);
        let clipped = clip != viewport_clip;
        if clipped {
            target.push_clip_rect(&clip);
        }
        let item_transform = item_physical_transform(item, scale);
        set_item_transform(target, item, scale);
        let blur_ctx = FilterBlurCtx::from_item(item, scale, scene_w, scene_h, max_filter_dims);
        let active_clips = ActiveClips {
            item_clip: clipped.then_some(clip),
            self_clip: None,
            item_transform,
        };
        paint_item(
            target,
            item,
            palette,
            resources,
            &mut glyph_fallbacks,
            glyph_scale(item, scale),
            blur_ctx,
            active_clips,
            &mut tile_budget,
        )?;
        target.reset_transform();
        if clipped {
            target.pop_clip();
        }
        if has_opacity_layer {
            target.pop_layer();
        }
    }
    if frame.caret_visible {
        for item in &frame.items {
            let Some(caret) = item.element.caret else {
                continue;
            };
            let el_opacity = item.element.resolved.opacity().clamp(0.0, 1.0);
            if el_opacity <= 0.0 {
                continue;
            }
            let clip = physical_rect(item.clip, scale);
            let clipped = clip != viewport_clip;
            if clipped {
                target.push_clip_rect(&clip);
            }
            set_item_transform(target, item, scale);
            let el = &item.element;
            let el_rect = logical_rect(el.rect);
            let el_style = el.resolved;
            let el_visuals = el.paint_visuals.as_deref();
            let el_corners = CornerRadii::resolve(el_style, el_visuals, el_rect);
            let el_border_widths = border::effective_border_widths(el.visual, el_style, el_visuals);
            let self_clipped =
                push_self_overflow_clip(target, el_rect, el_border_widths, el_corners, el_style);
            let caret_rgba = el_visuals.map_or(palette.caret, |v| {
                v.caret_color.resolve_with_current(
                    text_paint(el, el_style, palette),
                    || palette.caret,
                    resolve_color,
                )
            });
            let mut c = color(caret_rgba);
            c.components[3] *= el_opacity;
            target.set_paint(c);
            target.fill_rect(&logical_rect(caret));
            if self_clipped.is_some() {
                target.pop_clip();
            }
            target.reset_transform();
            if clipped {
                target.pop_clip();
            }
        }
    }
    for bar in &frame.scrollbars {
        target.push_clip_rect(&physical_rect(bar.clip(), scale));
        paint_scrollbar(target, *bar, scale, palette);
        target.pop_clip();
    }
    Ok(glyph_fallbacks)
}

/// glifo 会把无斜切的等比正缩放吸收进字号；彩色字形的能力判断使用同一
/// 个有效字号，图集上限与位图选择才不会在 DPI 缩放下错位。
fn glyph_scale(item: &PaintItem, window_scale: f32) -> f32 {
    let [a, b, c, d, _, _] = item.transform.components();
    let uniform =
        a > 0.0 && (a - d).abs() < f32::EPSILON && b.abs() < f32::EPSILON && c.abs() < f32::EPSILON;
    if uniform { a * window_scale } else { 1.0 }
}

/// 若元素自身声明了非 `visible` 的 `overflow-x` / `overflow-y`，将其内容裁剪至内边距盒（供文本、
/// `background-clip: text`、装饰线与独立 caret 通道共享同一份裁剪几何），并返回已压入的裁剪描述。
pub(super) fn push_self_overflow_clip(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    border_widths: [f32; 4],
    corners: CornerRadii,
    style: ResolvedStyle,
) -> Option<SelfOverflowClip> {
    let clip_x = style.effective_overflow_x().clips();
    let clip_y = style.effective_overflow_y().clips();
    if !clip_x && !clip_y {
        return None;
    }
    let pad_box = shape::inset_rect(
        rect,
        f64::from(border_widths[0]),
        f64::from(border_widths[1]),
        f64::from(border_widths[2]),
        f64::from(border_widths[3]),
    );
    let clip = if clip_x && clip_y {
        let pad_corners = corners
            .inset(
                f64::from(border_widths[0]),
                f64::from(border_widths[1]),
                f64::from(border_widths[2]),
                f64::from(border_widths[3]),
            )
            .clamp_overlap(pad_box.width(), pad_box.height());
        if pad_corners.is_zero() {
            SelfOverflowClip::Rect(pad_box)
        } else {
            SelfOverflowClip::Path(shape::build_rounded_rect_path(pad_box, pad_corners))
        }
    } else if clip_x {
        SelfOverflowClip::Rect(KurboRect::new(
            pad_box.x0,
            pad_box.y0 - 1e6,
            pad_box.x1,
            pad_box.y1 + 1e6,
        ))
    } else {
        SelfOverflowClip::Rect(KurboRect::new(
            pad_box.x0 - 1e6,
            pad_box.y0,
            pad_box.x1 + 1e6,
            pad_box.y1,
        ))
    };
    clip.push_to(target);
    Some(clip)
}

#[allow(clippy::too_many_arguments)]
fn paint_item(
    target: &mut vello_gpu::Scene,
    item: &PaintItem,
    palette: RenderPalette,
    resources: &mut vello_gpu::Resources,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
    blur_ctx: FilterBlurCtx,
    mut clips: ActiveClips,
    tile_budget: &mut usize,
) -> Result<(), RenderError> {
    let element = &item.element;
    let rect = logical_rect(element.rect);
    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let corners = CornerRadii::resolve(style, visuals, rect);
    let border_widths = border::effective_border_widths(element.visual, style, visuals);

    // 1. 外阴影（位于背景之下，边框盒内挖空）
    shadow::paint_outer_shadows(target, rect, corners, style, visuals, blur_ctx, &clips);

    // 2. 背景底色与多图层渐变（单相按 CSS 声明逆序绘制全部盒裁剪与 `background-clip: text` 图层，
    //    `text` 图层经 `vello_gpu` 隔离 `SrcIn` 字形蒙版合成，保持严格层序与 O(glyphs) 单次字形提交）。
    let bg_color = resolve_background_color(element, style, palette);
    let visible_local_clip = local_visible_clip(item);
    let paint_scale = PaintScale::from_affine(clips.item_transform);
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
        clips.item_transform,
        !element.text.is_empty(),
        text_mask_bounds,
        tile_budget,
        |mask_scene| {
            mask_scene.set_paint(AlphaColor::<Srgb>::WHITE);
            for run in &element.text {
                glyphs_offset(
                    mask_scene,
                    resources,
                    run,
                    0.0,
                    0.0,
                    glyph_fallbacks,
                    glyph_scale,
                );
            }
        },
    );

    // 3. `inset` 内阴影（位于背景之上、边框之下，裁剪至 padding box）
    shadow::paint_inset_shadows(
        target,
        rect,
        border_widths,
        corners,
        style,
        visuals,
        blur_ctx,
        &clips,
    );

    // 4. Checkbox 勾选块（遵循显式 `accent-color` 或主题 `palette.accent`）
    if let Visual::Checkbox { checked: true } = element.visual {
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

    // 5. CSS 标准内缩边框与外轮廓
    border::paint_border(
        target,
        rect,
        element.visual,
        corners,
        style,
        visuals,
        visible_local_clip,
        paint_scale,
        palette,
    );
    border::paint_outline(
        target,
        rect,
        corners,
        style,
        visuals,
        visible_local_clip,
        paint_scale,
        palette,
    );

    // 6. 图标与图像叶节点
    if let Some(icon) = &element.icon {
        paint_icon(target, icon, element, style, visuals, palette);
    }
    if let Some(image) = &element.image {
        paint_image(target, image, style, visuals, palette);
    }

    // 7. 文本背景选区、下划线/上划线/删除线、preedit 与助记符装饰；若元素自身声明 `overflow` 裁剪
    //    （如 `::before`/`::after` 或 `<text>` 的 `overflow: hidden`），在此将内容裁剪至内边距盒，
    //    而不裁切元素自身的外阴影、边框与外轮廓。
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
    clips.self_clip = if !element.decorations.is_empty()
        || !element.text.is_empty()
        || placeholder_bg.is_some()
    {
        push_self_overflow_clip(target, rect, border_widths, corners, style)
    } else {
        None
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
    let active_sel = (!element.is_placeholder_text)
        .then(|| visuals.and_then(|v| v.selection_visual.as_ref()))
        .flatten();
    let sel_text_rgba = active_sel
        .and_then(|s| s.color)
        .map_or(text_rgba, resolve_color);
    let selection_bg = active_sel
        .and_then(|s| s.background_color.as_ref())
        .map_or(palette.selection, |bg| {
            bg.resolve_with_current(sel_text_rgba, || palette.selection, resolve_color)
        });
    let mut selection_rects: Vec<KurboRect> = Vec::new();
    let mut has_base_text_dec = false;
    for (kind, decoration) in &element.decorations {
        let dec_rect = logical_rect(*decoration);
        match kind {
            DecorationKind::Selection => {
                selection_rects.push(dec_rect);
            }
            DecorationKind::PreeditUnderline => fill(target, dec_rect, palette.accent),
            DecorationKind::Underline
            | DecorationKind::Overline
            | DecorationKind::Strikethrough => has_base_text_dec = true,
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
    let primary_dec_tracks_cc = visuals
        .is_none_or(|v| !matches!(v.text_decoration_color, DynamicColorOverride::Literal(_)));
    let sel_has_dec = active_sel.is_some_and(|s| {
        s.has_decoration_override() || (s.color.is_some() && primary_dec_tracks_cc)
    });
    let dec_underline_offset = f64::from(
        match placeholder_override
            .and_then(|ph| ph.text_underline_offset)
            .unwrap_or_else(|| {
                visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
            }) {
            LengthPercentageOrAuto::Auto => (style.font_size() * 0.1).max(1.0),
            LengthPercentageOrAuto::Value(lp) => lp.resolve_px(style.font_size()),
        },
    );
    let sel_flags = active_sel
        .filter(|_| sel_has_dec)
        .map_or(TextDecorationLineFlags::NONE, |s| {
            effective_decoration_flags(style.text_decoration(), visuals, s.text_decoration_line)
        });
    let sel_dec_style = active_sel
        .and_then(|s| s.text_decoration_style)
        .unwrap_or(dec_style);
    let sel_thick_spec = active_sel
        .and_then(|s| s.text_decoration_thickness)
        .unwrap_or_else(|| {
            visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                v.text_decoration_thickness
            })
        });
    let sel_off_spec = active_sel
        .and_then(|s| s.text_underline_offset)
        .unwrap_or_else(|| {
            visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
        });
    let need_dec_lines = sel_has_dec
        && !selection_rects.is_empty()
        && (has_base_text_dec || sel_flags != TextDecorationLineFlags::NONE);
    let line_index = if need_dec_lines {
        VisualLineIndex::build(&element.text)
    } else {
        VisualLineIndex::build(&[])
    };
    let mut dec_selection_rects: Vec<KurboRect> = Vec::new();
    let mut sel_line_indices: Vec<Option<usize>> = Vec::new();
    let mut sel_by_line: Vec<Vec<KurboRect>> = Vec::new();
    if need_dec_lines {
        let mut max_fs = style.font_size();
        let mut max_ul_font = 0.0_f32;
        for l in &line_index.lines {
            max_fs = max_fs.max(l.font_size);
            max_ul_font = max_ul_font.max(l.font_underline_thickness);
        }
        let base_thick_spec = placeholder_override
            .and_then(|ph| ph.text_decoration_thickness)
            .unwrap_or_else(|| {
                visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                    v.text_decoration_thickness
                })
            });
        let base_t = f64::from(resolve_decoration_thickness(
            base_thick_spec,
            max_fs,
            max_ul_font,
        ));
        let sel_t = f64::from(resolve_decoration_thickness(
            sel_thick_spec,
            max_fs,
            max_ul_font,
        ));
        let sel_u_off = f64::from(match sel_off_spec {
            LengthPercentageOrAuto::Auto => (max_fs * 0.1).max(1.0),
            LengthPercentageOrAuto::Value(lp) => lp.resolve_px(max_fs),
        });
        let (b_px, b_py) = decoration_style_extents(dec_style, base_t);
        let (s_px, s_py) = decoration_style_extents(sel_dec_style, sel_t);
        let max_t = base_t.max(sel_t);
        let max_py = b_py.max(s_py);
        let max_pos_off = dec_underline_offset.max(sel_u_off).max(0.0);
        let max_neg_off = (-dec_underline_offset).max(-sel_u_off).max(0.0);
        let reach_above = f64::from(max_fs) * 1.2 + max_neg_off + max_t + max_py + 4.0;
        let reach_below = f64::from(max_fs) * 0.5 + max_pos_off + max_t + max_py + 4.0;
        let pad_x = b_px.max(s_px) + 4.0;
        dec_selection_rects = filter_selection_rects_for_decorations(
            &selection_rects,
            visible_local_clip,
            reach_above,
            reach_below,
            pad_x,
        );
        sel_line_indices.reserve(dec_selection_rects.len());
        if !line_index.lines.is_empty() {
            sel_by_line.resize_with(line_index.lines.len(), Vec::new);
        }
        for &r in &dec_selection_rects {
            let li = line_index.nearest_by_mid_y(r.center().y);
            sel_line_indices.push(li);
            if let Some(i) = li {
                sel_by_line[i].push(r);
            }
        }
    }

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
                let c_corners = corners
                    .inset(top, right, bottom, left)
                    .clamp_overlap(content.width(), content.height());
                target.set_paint(color(bg));
                if c_corners.is_zero() {
                    target.fill_rect(&content);
                } else {
                    target.fill_path(&build_rounded_rect_path(content, c_corners));
                }
            }
        }
        for (kind, decoration) in &element.decorations {
            let dec_rect = logical_rect(*decoration);
            match kind {
                DecorationKind::AccessKey => fill(target, dec_rect, text_rgba),
                DecorationKind::Underline
                | DecorationKind::Overline
                | DecorationKind::Strikethrough => {
                    let pad = dec_rect.height().max(1.0) * 4.0 + 4.0;
                    if let Some(vc) = visible_local_clip
                        && (dec_rect.y1 + pad < vc.y0 || dec_rect.y0 - pad > vc.y1)
                    {
                        continue;
                    }
                    let cutout = if sel_has_dec && !dec_selection_rects.is_empty() {
                        let fs = f64::from(style.font_size());
                        let est_base = match kind {
                            DecorationKind::Underline => dec_rect.y0 - dec_underline_offset,
                            DecorationKind::Overline => dec_rect.y0 + fs * 0.85,
                            _ => dec_rect.y0 + fs * 0.3,
                        };
                        let matching: &[KurboRect] = match line_index.nearest_by_baseline(est_base)
                        {
                            Some(idx) => &sel_by_line[idx],
                            None => &dec_selection_rects,
                        };
                        if matching.is_empty() {
                            None
                        } else {
                            let holes: Vec<KurboRect> = matching
                                .iter()
                                .map(|sr| {
                                    KurboRect::new(
                                        sr.x0,
                                        dec_rect.y0 - pad,
                                        sr.x1,
                                        dec_rect.y1 + pad,
                                    )
                                })
                                .collect();
                            let outer = KurboRect::new(
                                dec_rect.x0 - pad,
                                dec_rect.y0 - pad,
                                dec_rect.x1 + pad,
                                dec_rect.y1 + pad,
                            );
                            build_cutout_path(outer, &holes)
                        }
                    } else {
                        None
                    };
                    if let Some(inv) = &cutout {
                        target.set_fill_rule(Fill::EvenOdd);
                        target.push_clip_path(inv);
                        target.set_fill_rule(Fill::NonZero);
                    }
                    paint_text_decoration(
                        target,
                        dec_rect,
                        dec_color,
                        dec_style,
                        visible_local_clip,
                        paint_scale,
                    );
                    if cutout.is_some() {
                        target.pop_clip();
                    }
                }
                DecorationKind::Selection
                | DecorationKind::PreeditUnderline
                | DecorationKind::Caret => {}
            }
        }
        if let Some(sel) = active_sel.filter(|_| sel_has_dec)
            && sel_flags != TextDecorationLineFlags::NONE
            && !dec_selection_rects.is_empty()
        {
            let sel_dec_color = sel.text_decoration_color.resolve_with_current(
                sel_text_rgba,
                || resolve_primary_dec_color(sel_text_rgba),
                resolve_color,
            );
            for (&sel_rect, &li) in dec_selection_rects.iter().zip(&sel_line_indices) {
                let (baseline, fs, font_ul) = li.and_then(|i| line_index.lines.get(i)).map_or(
                    (
                        sel_rect.y1 - f64::from(style.font_size()) * 0.2,
                        style.font_size(),
                        0.0,
                    ),
                    |l| (l.baseline, l.font_size, l.font_underline_thickness),
                );
                let thick = f64::from(resolve_decoration_thickness(sel_thick_spec, fs, font_ul));
                if !thick.is_finite() || thick <= 0.0 {
                    continue;
                }
                let u_off = f64::from(match sel_off_spec {
                    LengthPercentageOrAuto::Auto => (fs * 0.1).max(1.0),
                    LengthPercentageOrAuto::Value(lp) => lp.resolve_px(fs),
                });
                let (pad_x, pad_y) = decoration_style_extents(sel_dec_style, thick);
                let fs64 = f64::from(fs);
                for (flag, y0) in [
                    (TextDecorationLineFlags::UNDERLINE, baseline + u_off),
                    (TextDecorationLineFlags::OVERLINE, baseline - fs64 * 0.85),
                    (TextDecorationLineFlags::LINE_THROUGH, baseline - fs64 * 0.3),
                ] {
                    if !sel_flags.contains(flag) {
                        continue;
                    }
                    if let Some(vc) = visible_local_clip
                        && (y0 + thick + pad_y < vc.y0
                            || y0 - pad_y > vc.y1
                            || sel_rect.x1 + pad_x < vc.x0
                            || sel_rect.x0 - pad_x > vc.x1)
                    {
                        continue;
                    }
                    paint_text_decoration(
                        target,
                        KurboRect::new(sel_rect.x0, y0, sel_rect.x1, y0 + thick),
                        sel_dec_color,
                        sel_dec_style,
                        visible_local_clip,
                        paint_scale,
                    );
                }
            }
        }

        // 8. 文本阴影与字形 run（支持 `background-clip: text`、`::placeholder` 与 `::selection` 覆写）
        if !element.text.is_empty() {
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
                resources,
                &element.text,
                active_shadows,
                base_shadow_mask,
                visible_local_clip,
                blur_ctx,
                &clips,
                glyph_fallbacks,
                glyph_scale,
            );
            if let Some(sel_shadows) = active_sel
                .filter(|s| s.text_shadows_explicit)
                .and_then(|s| s.text_shadows.as_deref())
            {
                paint_text_shadows(
                    target,
                    resources,
                    &element.text,
                    Some(sel_shadows),
                    TextShadowMask::Include(&selection_rects),
                    visible_local_clip,
                    blur_ctx,
                    &clips,
                    glyph_fallbacks,
                    glyph_scale,
                );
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
                for run in &element.text {
                    glyphs_offset(
                        target,
                        resources,
                        run,
                        0.0,
                        0.0,
                        glyph_fallbacks,
                        glyph_scale,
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
                    for run in &element.text {
                        glyphs_offset(
                            target,
                            resources,
                            run,
                            0.0,
                            0.0,
                            glyph_fallbacks,
                            glyph_scale,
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
    if clips.self_clip.is_some() {
        target.pop_clip();
    }
    Ok(())
}

/// 将场景坐标下的 `item.clip` 在可逆仿射变换下反映射为局部包围盒，供平铺背景裁剪使用。
fn local_visible_clip(item: &PaintItem) -> Option<KurboRect> {
    local_visible_clip_from_components(item.transform.components(), item.clip)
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

/// 计算条目内容坐标到物理像素的完整仿射变换。
fn item_physical_transform(item: &PaintItem, scale: f32) -> Affine {
    if item.transform.is_identity() && (scale - 1.0).abs() < f32::EPSILON {
        return Affine::IDENTITY;
    }
    let [a, b, c, d, tx, ty] = item.transform.components();
    Affine::new([
        f64::from(a) * f64::from(scale),
        f64::from(b) * f64::from(scale),
        f64::from(c) * f64::from(scale),
        f64::from(d) * f64::from(scale),
        f64::from(tx) * f64::from(scale),
        f64::from(ty) * f64::from(scale),
    ])
}

/// 把条目的内容坐标变换编码成 vello 变换（逻辑坐标乘窗口 scale）。
fn set_item_transform(target: &mut vello_gpu::Scene, item: &PaintItem, scale: f32) {
    let affine = item_physical_transform(item, scale);
    if affine == Affine::IDENTITY {
        target.reset_transform();
    } else {
        target.set_transform(affine);
    }
}

/// 滚动条覆盖层画在内容与 caret 之上，轨道与 thumb 消费场景推导出的同一份几何。
fn paint_scrollbar(
    target: &mut vello_gpu::Scene,
    bar: Scrollbar,
    scale: f32,
    palette: RenderPalette,
) {
    let track = physical_rect(bar.track(), scale);
    target.set_paint(color(palette.scrollbar_track));
    target.fill_path(&rounded_path(track, RADIUS * scale));
    let thumb = physical_rect(bar.thumb(), scale);
    target.set_paint(color(palette.scrollbar_thumb));
    target.fill_path(&rounded_path(thumb, RADIUS * scale));
}

/// 文本、文本装饰线与图标共用的绘制颜色：显式文本色优先，否则按 intrinsic
/// 状态取调色板。装饰线与字形同色，禁用与按下状态保持一致。
fn text_paint(element: &PaintElement, style: ResolvedStyle, palette: RenderPalette) -> [u8; 4] {
    let intrinsic = if element.disabled {
        palette.text_disabled
    } else if matches!(element.visual, Visual::Button { pressed: true }) {
        palette.text_inverse
    } else {
        palette.text
    };
    style.text_color().map_or(intrinsic, resolve_color)
}

/// 解析元素生效的背景底色：显式 `background-color` 优先，否则沿用 intrinsic 视觉角色。
fn resolve_background_color(
    element: &PaintElement,
    style: ResolvedStyle,
    palette: RenderPalette,
) -> Option<[u8; 4]> {
    let control = if element.pointer_pressed {
        palette.control_pressed
    } else if element.hovered {
        palette.control_hover
    } else {
        palette.control
    };
    let intrinsic = match element.visual {
        Visual::Container if element.window_frame_overlay => None,
        Visual::Container => Some(palette.surface),
        Visual::Text | Visual::Icon | Visual::Image => None,
        Visual::Button { pressed: true } => Some(if element.pointer_pressed {
            palette.accent_pressed
        } else if element.hovered {
            palette.accent_hover
        } else {
            palette.accent
        }),
        Visual::Button { pressed: false } | Visual::Checkbox { .. } | Visual::TextInput => {
            Some(control)
        }
    };
    style.background().map(resolve_color).or(intrinsic)
}

/// 绘制一个图标叶节点：路径按内容盒等比放置，支持显式 `fill`/`stroke` 覆盖，默认继承文本色。
fn paint_icon(
    target: &mut vello_gpu::Scene,
    icon: &IconElement,
    element: &PaintElement,
    style: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    palette: RenderPalette,
) {
    let intrinsic = if element.disabled {
        palette.text_disabled
    } else {
        palette.text
    };
    let base_color = style.text_color().map_or(intrinsic, resolve_color);
    let fill_paint = visuals.map_or(Some(base_color), |v| {
        v.fill.resolve_with_current(base_color, resolve_color)
    });
    let stroke_paint = visuals.map_or(Some(base_color), |v| {
        v.stroke.resolve_with_current(base_color, resolve_color)
    });
    let stroke_width = icon.stroke_width();
    let stroke = f64::from(stroke_width);
    let device = |point: crate::icon::IconPoint| {
        let placed = icon.point(point);
        KurboPoint::new(f64::from(placed.x), f64::from(placed.y))
    };
    let rect = icon.rect();
    let half = stroke_width / 2.0;
    target.push_clip_rect(&logical_rect(Rect::new(
        rect.x - half,
        rect.y - half,
        rect.width + half * 2.0,
        rect.height + half * 2.0,
    )));
    for path in icon.shape().paths() {
        let mut bezier = BezPath::new();
        let mut started = false;
        for command in path.commands() {
            match *command {
                IconCommand::MoveTo(point) => {
                    bezier.move_to(device(point));
                    started = true;
                }
                IconCommand::LineTo(point) if started => bezier.line_to(device(point)),
                IconCommand::QuadTo { control, to } if started => {
                    bezier.quad_to(device(control), device(to));
                }
                IconCommand::CubicTo {
                    control1,
                    control2,
                    to,
                } if started => {
                    bezier.curve_to(device(control1), device(control2), device(to));
                }
                IconCommand::Close if started => bezier.close_path(),
                _ => {}
            }
        }
        if path.is_filled() {
            if let Some(fp) = fill_paint
                && fp[3] > 0
            {
                target.set_paint(color(fp));
                target.fill_path(&bezier);
            }
        } else if stroke > 0.0
            && let Some(sp) = stroke_paint
            && sp[3] > 0
        {
            target.set_paint(color(sp));
            target.set_stroke(Stroke::new(stroke));
            target.stroke_path(&bezier);
        }
    }
    target.pop_clip();
}

/// 绘制一个图像叶节点：裁剪到内容盒与逐角/椭圆圆角，并遵循 `image-rendering` 采样策略。
fn paint_image(
    target: &mut vello_gpu::Scene,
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
            let sampler = ImageSampler {
                alpha: 1.0,
                quality,
                ..Default::default()
            };
            target.set_paint_transform(transform);
            target.set_paint(ImageBrush {
                image: ImageSource::external_texture(
                    TextureId(handle.id()),
                    TextureRegion::Full,
                    asset.has_transparency(),
                ),
                sampler,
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

/// 绘制一个字形 run（可附加阴影偏移），并把无法绘制的字形替换成确定性标记。
pub(super) fn glyphs_offset(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    run: &TextRun,
    offset_x: f32,
    offset_y: f32,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
) {
    if run.font_size() <= 0.0 {
        return;
    }
    let positioned = |glyph: &crate::scene::PositionedGlyph| glifo::Glyph {
        id: glyph.id,
        x: glyph.x + offset_x,
        y: glyph.y + offset_y,
    };
    let format = run.color_glyph_format();
    if format == crate::ColorGlyphFormat::Monochrome {
        let glyphs = run.glyphs().iter().map(positioned);
        if let Err(error) = fill_glyphs(target, resources, run, glyphs, false) {
            if let Some(glyph) = run.glyphs().get(error.first_skipped.index) {
                paint_glyph_fallback(target, run, *glyph, offset_x, offset_y);
            }
            *glyph_fallbacks += error.skipped_count as u64;
        }
        return;
    }
    let capabilities =
        crate::text::ColorGlyphCapabilities::new(run.font(), run.font_size() * glyph_scale);
    for glyph in run.glyphs() {
        if let Some(capabilities) = capabilities.as_ref()
            && capabilities.replace_with_marker(glyph.id)
        {
            paint_glyph_fallback(target, run, *glyph, offset_x, offset_y);
            *glyph_fallbacks += 1;
            continue;
        }
        let single = std::iter::once(positioned(glyph));
        if fill_glyphs(target, resources, run, single, true).is_err() {
            paint_glyph_fallback(target, run, *glyph, offset_x, offset_y);
            *glyph_fallbacks += 1;
        }
    }
}

fn fill_glyphs<Glyphs>(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    run: &TextRun,
    glyphs: Glyphs,
    atlas_cache: bool,
) -> Result<(), glifo::GlyphRenderError>
where
    Glyphs: Iterator<Item = glifo::Glyph> + Clone,
{
    let builder = target
        .glyph_run(resources, run.font())
        .font_size(run.font_size())
        .normalized_coords(run.normalized_coords())
        .atlas_cache(atlas_cache);
    let raw_skew = run.skew_degrees();
    if raw_skew.is_finite() && raw_skew != 0.0 {
        let clamped = raw_skew.clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG);
        let tan = f64::from(clamped).to_radians().tan();
        if tan.is_finite() {
            builder
                .glyph_transform(Affine::skew(-tan, 0.0))
                .fill_glyphs(glyphs)
        } else {
            builder.fill_glyphs(glyphs)
        }
    } else {
        builder.fill_glyphs(glyphs)
    }
}

fn paint_glyph_fallback(
    target: &mut vello_gpu::Scene,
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

pub(super) fn fill(target: &mut vello_gpu::Scene, rect: KurboRect, paint: [u8; 4]) {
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

fn physical_rect(rect: Rect, scale: f32) -> KurboRect {
    let scale = f64::from(scale);
    KurboRect::new(
        f64::from(rect.x) * scale,
        f64::from(rect.y) * scale,
        f64::from(rect.right()) * scale,
        f64::from(rect.bottom()) * scale,
    )
}

fn logical_rect(rect: Rect) -> KurboRect {
    KurboRect::new(
        f64::from(rect.x),
        f64::from(rect.y),
        f64::from(rect.right()),
        f64::from(rect.bottom()),
    )
}

/// RGBA 字节到 vello 颜色；清屏与绘制共享同一份转换。
pub(crate) fn color(rgba: [u8; 4]) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
}

#[cfg(test)]
#[path = "tests/blur_budget_tests.rs"]
mod blur_budget_tests;
