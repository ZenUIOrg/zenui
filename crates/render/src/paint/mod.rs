//! 场景绘制入口：把保留的绘制记录编码进 `vello_gpu::Scene`。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按每条记录的平移与
//! 有效裁剪编码一次（ADR-0010 / ADR-0048）。记录重建与 damage 的产出在
//! [`records`]；滚动条几何同时供宿主命中测试使用；圆角形状、边框与外轮廓、
//! 多层/内阴影及背景渐变原语分别位于 [`shape`]、[`border`]、[`shadow`] 与 [`gradient`]。

mod border;
mod gradient;
mod gradient_build;
mod gradient_stops;
mod records;
mod scrollbar;
mod shadow;
mod shape;

use std::borrow::Cow;

pub use records::{PaintCache, PaintStats};
pub use scrollbar::Scrollbar;

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_gpu::kurbo::{
    Affine, BezPath, Cap, Point as KurboPoint, Rect as KurboRect, RoundedRect, Shape, Stroke,
};
use vello_gpu::peniko::{Fill, ImageBrush, ImageQuality, ImageSampler};
use vello_gpu::{ImageSource, TextureId, TextureRegion};

use zenui_style::cascade::{ImageRenderingVal, TextDecorationStyleVal};

use crate::gpu::{RenderError, RenderPalette, resolve_color};
use crate::icon::{IconCommand, IconElement};
use crate::image::ImageElement;
use crate::layout::geometry::Rect;
use crate::scene::{
    DecorationKind, IconPaint, PaintElement, PaintVisuals, ResolvedStyle, TextRun, Visual,
};
use crate::text::MAX_SYNTHETIC_OBLIQUE_DEG;

pub(crate) use self::records::PaintFrame;
use self::records::PaintItem;
use self::scrollbar::RADIUS;
use self::shape::{CornerRadii, append_path, build_rounded_rect_path};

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
    }
    if frame.caret_visible {
        for item in &frame.items {
            let Some(caret) = item.element.caret else {
                continue;
            };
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
            let caret_rgba = el_visuals
                .and_then(|v| v.caret_color)
                .map_or(palette.caret, resolve_color);
            fill(
                target,
                logical_rect(caret),
                with_opacity(caret_rgba, el_style.opacity()),
            );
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
        let accent = visuals
            .and_then(|v| v.accent_color)
            .map_or(palette.accent, resolve_color);
        let inset = 4.0;
        fill(
            target,
            KurboRect::new(
                rect.x0 + inset,
                rect.y0 + inset,
                rect.x1 - inset,
                rect.y1 - inset,
            ),
            with_opacity(accent, style.opacity()),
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
        palette,
    );
    border::paint_outline(
        target,
        rect,
        corners,
        style,
        visuals,
        visible_local_clip,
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
    clips.self_clip = if !element.decorations.is_empty() || !element.text.is_empty() {
        push_self_overflow_clip(target, rect, border_widths, corners, style)
    } else {
        None
    };
    let placeholder_override = element
        .is_placeholder_text
        .then(|| visuals.and_then(|v| v.placeholder_visual.as_ref()))
        .flatten();
    let base_text_rgba = text_paint(element, style, palette);
    let text_rgba = placeholder_override
        .and_then(|ph| ph.color)
        .map_or(base_text_rgba, resolve_color);
    let text_opacity = style.opacity() * placeholder_override.map_or(1.0, |ph| ph.opacity);
    let dec_color = placeholder_override
        .and_then(|ph| ph.text_decoration_color)
        .or_else(|| {
            if placeholder_override.is_some_and(|ph| ph.text_decoration_line.is_some()) {
                None
            } else {
                visuals.and_then(|v| v.text_decoration_color)
            }
        })
        .map_or(text_rgba, resolve_color);
    let dec_style = placeholder_override
        .and_then(|ph| ph.text_decoration_style)
        .unwrap_or_else(|| {
            visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style)
        });
    let selection_bg = visuals
        .and_then(|v| v.selection_bg)
        .map_or(palette.selection, resolve_color);
    let mut selection_rects: Vec<KurboRect> = Vec::new();
    for (kind, decoration) in &element.decorations {
        let dec_rect = logical_rect(*decoration);
        match kind {
            DecorationKind::Selection => {
                selection_rects.push(dec_rect);
                fill(
                    target,
                    dec_rect,
                    with_opacity(selection_bg, style.opacity()),
                );
            }
            DecorationKind::PreeditUnderline => {
                fill(
                    target,
                    dec_rect,
                    with_opacity(palette.accent, style.opacity()),
                );
            }
            DecorationKind::AccessKey => {
                fill(target, dec_rect, with_opacity(text_rgba, text_opacity));
            }
            DecorationKind::Underline
            | DecorationKind::Overline
            | DecorationKind::Strikethrough => {
                paint_text_decoration(
                    target,
                    dec_rect,
                    with_opacity(dec_color, text_opacity),
                    dec_style,
                    visible_local_clip,
                );
            }
            DecorationKind::Caret => {}
        }
    }

    // 8. 文本阴影与字形 run（支持 `background-clip: text`、`::placeholder` 与 `::selection` 前景色）
    if !element.text.is_empty() {
        let active_shadows = if let Some(ph) = placeholder_override
            && ph.text_shadows_explicit
        {
            ph.text_shadows.as_deref()
        } else {
            visuals.and_then(|v| v.text_shadows.as_deref())
        };
        paint_text_shadows(
            target,
            resources,
            &element.text,
            text_opacity,
            active_shadows,
            blur_ctx,
            &clips,
            glyph_fallbacks,
            glyph_scale,
        );
        let selection_fg = (!element.is_placeholder_text && !selection_rects.is_empty())
            .then(|| visuals.and_then(|v| v.selection_fg))
            .flatten();
        if selection_fg.is_some() {
            // `Fill::EvenOdd` 镂空选区矩形，使正常字形不在选区内留下抗锯齿暗边。
            let mut inverse = BezPath::new();
            append_path(&mut inverse, &logical_rect(element.bounds).to_path(0.1));
            for &sel_rect in &selection_rects {
                append_path(&mut inverse, &sel_rect.to_path(0.1));
            }
            target.set_fill_rule(Fill::EvenOdd);
            target.push_clip_path(&inverse);
            target.set_fill_rule(Fill::NonZero);
        }
        let fg_rgba = with_opacity(text_rgba, text_opacity);
        if fg_rgba[3] > 0 {
            target.set_paint(color(fg_rgba));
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
        if let Some(sel_fg) = selection_fg {
            target.pop_clip();
            let sel_rgba = with_opacity(resolve_color(sel_fg), style.opacity());
            for &sel_rect in &selection_rects {
                target.push_clip_rect(&sel_rect);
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
    if clips.self_clip.is_some() {
        target.pop_clip();
    }
    Ok(())
}

/// 将场景坐标下的 `item.clip` 在可逆仿射变换下反映射为局部包围盒，供平铺背景裁剪使用。
fn local_visible_clip(item: &PaintItem) -> Option<KurboRect> {
    let [a, b, c, d, tx, ty] = item.transform.components();
    let det = f64::from(a) * f64::from(d) - f64::from(b) * f64::from(c);
    if !det.is_finite() || det.abs() <= 1e-6 {
        return None;
    }
    let inv = Affine::new([
        f64::from(a),
        f64::from(b),
        f64::from(c),
        f64::from(d),
        f64::from(tx),
        f64::from(ty),
    ])
    .inverse();
    let c_rect = logical_rect(item.clip);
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
    if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some(KurboRect::new(min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

/// 绘制单条文本装饰线（`solid`/`double`/`dotted`/`dashed`/`wavy`），按可见裁剪窗与周期上限防护超长装饰线 DoS。
fn paint_text_decoration(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    paint: [u8; 4],
    style: TextDecorationStyleVal,
    visible_local_clip: Option<KurboRect>,
) {
    const MAX_DECORATION_PERIODS: f64 = 4096.0;
    if paint[3] == 0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let h = rect.height().max(1.0);
    let mid_y = rect.y0 + h * 0.5;
    let (vis_x0, vis_x1) = match visible_local_clip {
        Some(v) => {
            let pad = h * 3.0 + 4.0;
            let lo = rect.x0.max(v.x0 - pad);
            let hi = rect.x1.min(v.x1 + pad);
            if hi <= lo {
                return;
            }
            (lo, hi)
        }
        None => (rect.x0, rect.x1),
    };
    let vis_len = vis_x1 - vis_x0;
    let skip_x = (vis_x0 - rect.x0).max(0.0);
    match style {
        TextDecorationStyleVal::Solid => fill(target, rect, paint),
        TextDecorationStyleVal::Double => {
            let stripe = (h * 0.6).max(1.0);
            let gap = (h * 0.8).max(1.0);
            fill(
                target,
                KurboRect::new(rect.x0, rect.y0, rect.x1, rect.y0 + stripe),
                paint,
            );
            fill(
                target,
                KurboRect::new(
                    rect.x0,
                    rect.y0 + stripe + gap,
                    rect.x1,
                    rect.y0 + stripe * 2.0 + gap,
                ),
                paint,
            );
        }
        TextDecorationStyleVal::Dashed | TextDecorationStyleVal::Dotted => {
            let (pattern, period, cap) = if style == TextDecorationStyleVal::Dashed {
                ([h * 3.0, h * 2.0], h * 5.0, Cap::Butt)
            } else {
                let gap = (h * 2.0).max(2.0);
                ([0.01, gap], 0.01 + gap, Cap::Round)
            };
            if vis_len > period * MAX_DECORATION_PERIODS {
                fill(
                    target,
                    KurboRect::new(vis_x0, rect.y0, vis_x1, rect.y1),
                    paint,
                );
                return;
            }
            let mut line = BezPath::new();
            line.move_to((vis_x0, mid_y));
            line.line_to((vis_x1, mid_y));
            target.set_paint(color(paint));
            target.set_stroke(
                Stroke::new(h)
                    .with_caps(cap)
                    .with_dashes(skip_x.rem_euclid(period), pattern),
            );
            target.stroke_path(&line);
        }
        TextDecorationStyleVal::Wavy => {
            let amp = (h * 1.1).max(1.5);
            let step = (h * 2.0).max(3.0);
            if vis_len > step * MAX_DECORATION_PERIODS {
                fill(
                    target,
                    KurboRect::new(vis_x0, rect.y0, vis_x1, rect.y1),
                    paint,
                );
                return;
            }
            let k0 = (skip_x / step).floor() as i64;
            let mut x = rect.x0 + (k0 as f64) * step;
            let mut up = k0.rem_euclid(2) == 0;
            let mut wave = BezPath::new();
            wave.move_to((x, mid_y));
            while x < vis_x1 {
                let next_x = (x + step).min(rect.x1);
                let ctrl_x = (x + next_x) * 0.5;
                let ctrl_y = if up { mid_y - amp } else { mid_y + amp };
                wave.quad_to((ctrl_x, ctrl_y), (next_x, mid_y));
                x = next_x;
                up = !up;
            }
            target.set_paint(color(paint));
            target.set_stroke(Stroke::new((h * 0.85).max(1.0)));
            target.stroke_path(&wave);
        }
    }
}

/// 按 CSS 逆序绘制全部 `text-shadow` 图层（含模糊时使用单原语 `GaussianBlur` 滤镜层，
/// 经 [`with_clipped_filter_layer`] 保证模糊前源字形不被裁剪且模糊后严格受 `item.clip`/`overflow` 裁剪）。
#[allow(clippy::too_many_arguments)]
fn paint_text_shadows(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    runs: &[TextRun],
    opacity: f32,
    shadows: Option<&[zenui_style::cascade::TextShadowLayer]>,
    blur_ctx: FilterBlurCtx,
    clips: &ActiveClips,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
) {
    let Some(shadows) = shadows else {
        return;
    };
    let mut t_left = f64::MAX;
    let mut t_top = f64::MAX;
    let mut t_right = f64::MIN;
    let mut t_bottom = f64::MIN;
    for run in runs {
        let size = f64::from(run.font_size());
        let deg = if run.skew_degrees().is_finite() {
            f64::from(
                run.skew_degrees()
                    .abs()
                    .clamp(0.0, MAX_SYNTHETIC_OBLIQUE_DEG),
            )
        } else {
            0.0
        };
        let skew_pad = if deg > 0.0 {
            size * deg.to_radians().tan()
        } else {
            0.0
        };
        let overhang = size * 0.5;
        let baseline = f64::from(run.baseline());
        for glyph in run.glyphs() {
            let x0 = f64::from(glyph.x.min(glyph.x + glyph.advance)) - skew_pad - overhang;
            let x1 = f64::from(glyph.x.max(glyph.x + glyph.advance)) + skew_pad + overhang;
            t_left = t_left.min(x0);
            t_top = t_top.min(baseline - size - overhang);
            t_right = t_right.max(x1);
            t_bottom = t_bottom.max(baseline + size + overhang);
        }
    }
    let text_bounds = if t_left < t_right && t_top < t_bottom {
        KurboRect::new(t_left, t_top, t_right, t_bottom)
    } else {
        KurboRect::ZERO
    };
    for ts in shadows.iter().rev() {
        let rgba = with_opacity(ts.color.0, opacity);
        if rgba[3] == 0 {
            continue;
        }
        let ox = ts.offset_x.to_f32_px();
        let oy = ts.offset_y.to_f32_px();
        let blur = ts.blur_radius.to_f32_px().max(0.0);
        let safe_sigma = if blur > 0.0 {
            clamp_filter_blur_sigma(blur_ctx, blur / 2.0, text_bounds, false)
        } else {
            0.0
        };
        if safe_sigma > 0.0 {
            let filter =
                Filter::from_primitive(FilterPrimitive::gaussian_blur(safe_sigma, EdgeMode::None));
            with_clipped_filter_layer(target, clips, None, filter, |scene| {
                scene.set_paint(color(rgba));
                for run in runs {
                    glyphs_offset(scene, resources, run, ox, oy, glyph_fallbacks, glyph_scale);
                }
            });
        } else if blur <= 0.0 || !blur_ctx.is_degenerate() {
            // 无模糊，或滤镜纹理预算耗尽且变换未退化：回退为清晰无模糊文本阴影，不静默丢弃。
            target.set_paint(color(rgba));
            for run in runs {
                glyphs_offset(target, resources, run, ox, oy, glyph_fallbacks, glyph_scale);
            }
        }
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
    let fill_paint = match visuals.map_or(IconPaint::InheritText, |v| v.fill) {
        IconPaint::InheritText => Some(with_opacity(base_color, style.opacity())),
        IconPaint::None => None,
        IconPaint::Color(c) => Some(with_opacity(resolve_color(c), style.opacity())),
    };
    let stroke_paint = match visuals.map_or(IconPaint::InheritText, |v| v.stroke) {
        IconPaint::InheritText => Some(with_opacity(base_color, style.opacity())),
        IconPaint::None => None,
        IconPaint::Color(c) => Some(with_opacity(resolve_color(c), style.opacity())),
    };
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
                alpha: style.opacity(),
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
        let paint = with_opacity(palette.control, style.opacity());
        if has_radius {
            target.set_paint(color(paint));
            target.fill_path(&build_rounded_rect_path(clip, corners));
        } else {
            fill(target, clip, paint);
        }
        target.set_paint(color(with_opacity(palette.border, style.opacity())));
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
fn glyphs_offset(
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

fn fill(target: &mut vello_gpu::Scene, rect: KurboRect, paint: [u8; 4]) {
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
mod blur_budget_tests {
    use super::*;

    fn worst_case_req(
        src_dev: f32,
        scene_dim: u32,
        scale: f32,
        sigma: f32,
        grows_with_blur: bool,
    ) -> f32 {
        let pad = ((3.0 * sigma * scale).ceil() as u32).next_multiple_of(4) as f32;
        let drawn_src = if grows_with_blur {
            src_dev + (6.0 * sigma + 8.0) * scale
        } else {
            src_dev
        };
        let layer_bbox_by_src = drawn_src.ceil() + 8.0;
        let layer_bbox_by_scene = scene_dim.next_multiple_of(4) as f32 + 2.0 * pad;
        layer_bbox_by_src.min(layer_bbox_by_scene) + 2.0 * pad + 12.0
    }

    #[test]
    fn clamp_filter_blur_sigma_never_exceeds_exact_vello_intermediate_texture_budget() {
        let cases = [
            // (max_w, max_h, scene_w, scene_h, coeffs, win_scale, rect_w, rect_h, grows, req_sigma)
            (
                4096,
                4096,
                800,
                600,
                [1.0, 0.0, 0.0, 1.0],
                1.0,
                100.0,
                60.0,
                false,
                1000.0,
            ),
            (
                4096,
                4096,
                800,
                600,
                [1.0, 0.0, 0.0, 1.0],
                1.0,
                100.0,
                60.0,
                true,
                1000.0,
            ),
            (
                4096,
                4096,
                4096,
                600,
                [1.0, 0.0, 0.0, 1.0],
                1.0,
                4050.0,
                60.0,
                false,
                1.0,
            ),
            (
                4096,
                4096,
                800,
                600,
                [0.707, 0.707, -0.707, 0.707],
                1.5,
                400.0,
                200.0,
                true,
                500.0,
            ),
            (
                5120,
                4096,
                5120,
                600,
                [1.0, 0.0, 0.0, 1.0],
                1.0,
                4800.0,
                100.0,
                false,
                500.0,
            ),
            (
                4096,
                4096,
                800,
                600,
                [1.0, 0.0, 0.0, 1.0],
                1.0,
                9000.0,
                9000.0,
                true,
                500.0,
            ),
        ];
        for (mw, mh, sw, sh, coeffs, ws, rw, rh, grows, req) in cases {
            let ctx = FilterBlurCtx {
                max_filter_w: mw,
                max_filter_h: mh,
                scene_w: sw,
                scene_h: sh,
                transform_coeffs: coeffs,
                window_scale: ws,
            };
            let rect = KurboRect::new(0.0, 0.0, rw, rh);
            let s = clamp_filter_blur_sigma(ctx, req, rect, grows);
            assert!(s.is_finite() && s >= 0.0 && s <= req);
            if s > 0.0 {
                let [a, b, c, d] = coeffs;
                let src_w = (rw as f32 * a.abs() + rh as f32 * c.abs()) * ws;
                let src_h = (rw as f32 * b.abs() + rh as f32 * d.abs()) * ws;
                let sx = (a.abs() + c.abs()) * ws;
                let sy = (b.abs() + d.abs()) * ws;
                assert!(
                    worst_case_req(src_w, sw, sx, s, grows) <= mw as f32 + 1e-3,
                    "width overflow for s={s}"
                );
                assert!(
                    worst_case_req(src_h, sh, sy, s, grows) <= mh as f32 + 1e-3,
                    "height overflow for s={s}"
                );
            }
        }
        // Small 1px blur on a 4050px box inside a 4096px scene fits without being dropped!
        let near_edge = clamp_filter_blur_sigma(
            FilterBlurCtx {
                max_filter_w: 4096,
                max_filter_h: 4096,
                scene_w: 4096,
                scene_h: 600,
                transform_coeffs: [1.0, 0.0, 0.0, 1.0],
                window_scale: 1.0,
            },
            1.0,
            KurboRect::new(0.0, 0.0, 4050.0, 60.0),
            false,
        );
        assert!(
            (near_edge - 1.0).abs() < 1e-6,
            "expected 1.0, got {near_edge}"
        );

        // 4096px full-width box with +512px filter headroom preserves blur sigma cleanly.
        let full_4k_ctx = FilterBlurCtx {
            max_filter_w: 4608,
            max_filter_h: 4096,
            scene_w: 4096,
            scene_h: 64,
            transform_coeffs: [1.0, 0.0, 0.0, 1.0],
            window_scale: 1.0,
        };
        assert!(!full_4k_ctx.is_degenerate());
        let full_4k_sigma = clamp_filter_blur_sigma(
            full_4k_ctx,
            6.0,
            KurboRect::new(0.0, 0.0, 4096.0, 24.0),
            false,
        );
        assert!(
            (full_4k_sigma - 6.0).abs() < 1e-6,
            "expected full 6.0 sigma on 4096px box with 512px headroom, got {full_4k_sigma}"
        );

        // Budget-exhausted 4096px target on 4096px GPU limit clamps sigma to 0.0 while remaining non-degenerate
        // (triggering the sharp unblurred shadow fallback instead of silently dropping the shadow).
        let exhausted_ctx = FilterBlurCtx {
            max_filter_w: 4096,
            max_filter_h: 4096,
            scene_w: 4096,
            scene_h: 64,
            transform_coeffs: [1.0, 0.0, 0.0, 1.0],
            window_scale: 1.0,
        };
        assert!(!exhausted_ctx.is_degenerate());
        assert_eq!(
            clamp_filter_blur_sigma(
                exhausted_ctx,
                6.0,
                KurboRect::new(0.0, 0.0, 4096.0, 24.0),
                false
            ),
            0.0
        );

        // Singular zero-scale transform returns 0.0 and is flagged degenerate.
        let singular_ctx = FilterBlurCtx {
            max_filter_w: 4096,
            max_filter_h: 4096,
            scene_w: 800,
            scene_h: 600,
            transform_coeffs: [0.0, 0.0, 0.0, 0.0],
            window_scale: 1.0,
        };
        assert!(singular_ctx.is_degenerate());
        let singular = clamp_filter_blur_sigma(
            singular_ctx,
            10.0,
            KurboRect::new(0.0, 0.0, 100.0, 60.0),
            false,
        );
        assert_eq!(singular, 0.0);
    }
}
