//! 场景绘制入口：把保留的绘制记录编码进 `vello_gpu::Scene`。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按每条记录的平移与
//! 有效裁剪编码一次（ADR-0010 / ADR-0048）。记录重建与 damage 的产出在
//! [`records`]；滚动条几何同时供宿主命中测试使用；圆角形状、边框与外轮廓、
//! 多层/内阴影及背景渐变原语分别位于 [`shape`]、[`border`]、[`shadow`] 与 [`gradient`]。

mod border;
mod gradient;
mod records;
mod scrollbar;
mod shadow;
mod shape;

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

use self::gradient::TextClipLayer;
pub(crate) use self::records::PaintFrame;
use self::records::PaintItem;
use self::scrollbar::RADIUS;
use self::shape::{CornerRadii, append_path, build_rounded_rect_path};

pub(crate) fn encode(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
) -> Result<u64, RenderError> {
    // 目标尺寸已经是物理像素；`physical_rect` 才把逻辑坐标乘以 scale。
    let viewport_clip = KurboRect::new(
        0.0,
        0.0,
        f64::from(target.width()),
        f64::from(target.height()),
    );
    let mut glyph_fallbacks = 0;
    for item in &frame.items {
        // 裁剪在场景坐标中保持稳定；绘制变换只作用于内容本身。
        let clip = physical_rect(item.clip, scale);
        let clipped = clip != viewport_clip;
        if clipped {
            target.push_clip_rect(&clip);
        }
        set_item_transform(target, item, scale);
        paint_item(
            target,
            item,
            palette,
            resources,
            &mut glyph_fallbacks,
            glyph_scale(item, scale),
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
            let caret_rgba = item
                .element
                .paint_visuals
                .as_deref()
                .and_then(|v| v.caret_color)
                .map_or(palette.caret, resolve_color);
            fill(
                target,
                logical_rect(caret),
                with_opacity(caret_rgba, item.element.resolved.opacity()),
            );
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

fn paint_item(
    target: &mut vello_gpu::Scene,
    item: &PaintItem,
    palette: RenderPalette,
    resources: &mut vello_gpu::Resources,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
) -> Result<(), RenderError> {
    let element = &item.element;
    let rect = logical_rect(element.rect);
    let style = element.resolved;
    let visuals = element.paint_visuals.as_deref();
    let corners = CornerRadii::resolve(style, visuals, rect);
    let border_widths = border::effective_border_widths(element.visual, style, visuals);

    // 1. 外阴影（位于背景之下，边框盒内挖空）
    shadow::paint_outer_shadows(target, rect, corners, style, visuals);

    // 2. 背景底色与多图层渐变（按需收集全部 `background-clip: text` 图层栈；轴对齐平移下将可见视口
    //    裁剪反向映射至局部坐标用于平铺剔除，避免大盒小 tile 无界膨胀）。
    let bg_color = resolve_background_color(element, style, palette);
    let visible_local_clip = local_visible_clip(item);
    let text_clip_layers = gradient::paint_background_layers(
        target,
        rect,
        border_widths,
        element.padding,
        corners,
        bg_color,
        style,
        visuals,
        visible_local_clip,
    );

    // 3. `inset` 内阴影（位于背景之上、边框之下，裁剪至 padding box）
    shadow::paint_inset_shadows(target, rect, border_widths, corners, style, visuals);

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
        palette,
    );
    border::paint_outline(target, rect, corners, style, visuals, palette);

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
    let clip_x = style.effective_overflow_x().clips();
    let clip_y = style.effective_overflow_y().clips();
    let push_self_overflow_clip =
        (clip_x || clip_y) && (!element.decorations.is_empty() || !element.text.is_empty());
    if push_self_overflow_clip {
        let pad_box = shape::inset_rect(
            rect,
            f64::from(border_widths[0]),
            f64::from(border_widths[1]),
            f64::from(border_widths[2]),
            f64::from(border_widths[3]),
        );
        if clip_x && clip_y {
            let pad_corners = corners
                .inset(
                    f64::from(border_widths[0]),
                    f64::from(border_widths[1]),
                    f64::from(border_widths[2]),
                    f64::from(border_widths[3]),
                )
                .clamp_overlap(pad_box.width(), pad_box.height());
            if pad_corners.is_zero() {
                target.push_clip_rect(&pad_box);
            } else {
                target.push_clip_path(&shape::build_rounded_rect_path(pad_box, pad_corners));
            }
        } else if clip_x {
            target.push_clip_rect(&KurboRect::new(pad_box.x0, -1e6, pad_box.x1, 1e6));
        } else {
            target.push_clip_rect(&KurboRect::new(-1e6, pad_box.y0, 1e6, pad_box.y1));
        }
    }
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
        // CSS Backgrounds 4：`background-clip: text` 图层按从底到顶顺序合成于字形蒙版内，随后再
        // 将正常文本前景色绘制于其上（`color: transparent` 透出背景，不透明前景色覆盖背景）。
        for layer in &text_clip_layers {
            match layer {
                TextClipLayer::Solid { rgba, tiles } => match tiles {
                    None => {
                        target.set_paint(color(*rgba));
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
                    Some((xs, ys)) => {
                        let mut emitted = 0usize;
                        'solid_tiles: for &(tx, tw) in xs {
                            for &(ty, th) in ys {
                                if emitted >= gradient::MAX_REPEAT_TILES_TOTAL {
                                    break 'solid_tiles;
                                }
                                emitted += 1;
                                target.push_clip_rect(&KurboRect::new(tx, ty, tx + tw, ty + th));
                                target.set_paint(color(*rgba));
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
                },
                TextClipLayer::TiledGradient {
                    gradient,
                    paint_transform,
                    primary_tile,
                    tile_w,
                    tile_h,
                    xs,
                    ys,
                } => {
                    let mut emitted = 0usize;
                    'grad_tiles: for &(tx, tw) in xs {
                        for &(ty, th) in ys {
                            if emitted >= gradient::MAX_REPEAT_TILES_TOTAL {
                                break 'grad_tiles;
                            }
                            emitted += 1;
                            let step_x = tx - primary_tile.x0;
                            let step_y = ty - primary_tile.y0;
                            let scale_x = tw / *tile_w;
                            let scale_y = th / *tile_h;
                            let tile_covers_box = xs.len() == 1
                                && ys.len() == 1
                                && tx <= rect.x0 + 1e-6
                                && ty <= rect.y0 + 1e-6
                                && tx + tw >= rect.x1 - 1e-6
                                && ty + th >= rect.y1 - 1e-6;
                            let identity_tile = step_x.abs() <= 1e-6
                                && step_y.abs() <= 1e-6
                                && (scale_x - 1.0).abs() <= 1e-6
                                && (scale_y - 1.0).abs() <= 1e-6;
                            let tile_xf = if identity_tile {
                                *paint_transform
                            } else {
                                Affine::translate((tx, ty))
                                    * Affine::scale_non_uniform(scale_x, scale_y)
                                    * Affine::translate((-primary_tile.x0, -primary_tile.y0))
                                    * *paint_transform
                            };
                            if !tile_covers_box {
                                target.push_clip_rect(&KurboRect::new(tx, ty, tx + tw, ty + th));
                            }
                            if tile_xf != Affine::IDENTITY {
                                target.set_paint_transform(tile_xf);
                            }
                            target.set_paint((**gradient).clone());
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
                            if tile_xf != Affine::IDENTITY {
                                target.reset_paint_transform();
                            }
                            if !tile_covers_box {
                                target.pop_clip();
                            }
                        }
                    }
                }
            }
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
    if push_self_overflow_clip {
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

/// 绘制单条文本装饰线（`solid`/`double`/`dotted`/`dashed`/`wavy`）。
fn paint_text_decoration(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    paint: [u8; 4],
    style: TextDecorationStyleVal,
) {
    if paint[3] == 0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let h = rect.height().max(1.0);
    let mid_y = rect.y0 + h * 0.5;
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
        TextDecorationStyleVal::Dashed => {
            let mut line = BezPath::new();
            line.move_to((rect.x0, mid_y));
            line.line_to((rect.x1, mid_y));
            target.set_paint(color(paint));
            target.set_stroke(Stroke::new(h).with_dashes(0.0, [h * 3.0, h * 2.0]));
            target.stroke_path(&line);
        }
        TextDecorationStyleVal::Dotted => {
            let mut line = BezPath::new();
            line.move_to((rect.x0, mid_y));
            line.line_to((rect.x1, mid_y));
            target.set_paint(color(paint));
            target.set_stroke(
                Stroke::new(h)
                    .with_caps(Cap::Round)
                    .with_dashes(0.0, [0.01, (h * 2.0).max(2.0)]),
            );
            target.stroke_path(&line);
        }
        TextDecorationStyleVal::Wavy => {
            let amp = (h * 1.1).max(1.5);
            let step = (h * 2.0).max(3.0);
            let mut wave = BezPath::new();
            wave.move_to((rect.x0, mid_y));
            let mut x = rect.x0;
            let mut up = true;
            while x < rect.x1 {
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

/// 按 CSS 逆序绘制全部 `text-shadow` 图层（含模糊时使用单原语 `GaussianBlur` 滤镜层）。
fn paint_text_shadows(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    runs: &[TextRun],
    opacity: f32,
    shadows: Option<&[zenui_style::cascade::TextShadowLayer]>,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
) {
    let Some(shadows) = shadows else {
        return;
    };
    for ts in shadows.iter().rev() {
        let rgba = with_opacity(ts.color.0, opacity);
        if rgba[3] == 0 {
            continue;
        }
        let ox = ts.offset_x.to_f32_px();
        let oy = ts.offset_y.to_f32_px();
        let blur = ts.blur_radius.to_f32_px().max(0.0);
        if blur > 0.0 {
            let filter =
                Filter::from_primitive(FilterPrimitive::gaussian_blur(blur / 2.0, EdgeMode::None));
            target.push_filter_layer(filter);
        }
        target.set_paint(color(rgba));
        for run in runs {
            glyphs_offset(target, resources, run, ox, oy, glyph_fallbacks, glyph_scale);
        }
        if blur > 0.0 {
            target.pop_layer();
        }
    }
}

/// 把条目的内容坐标变换编码成 vello 变换（逻辑坐标乘窗口 scale）。
fn set_item_transform(target: &mut vello_gpu::Scene, item: &PaintItem, scale: f32) {
    if item.transform.is_identity() && (scale - 1.0).abs() < f32::EPSILON {
        target.reset_transform();
        return;
    }
    let [a, b, c, d, tx, ty] = item.transform.components();
    target.set_transform(Affine::new([
        f64::from(a) * f64::from(scale),
        f64::from(b) * f64::from(scale),
        f64::from(c) * f64::from(scale),
        f64::from(d) * f64::from(scale),
        f64::from(tx) * f64::from(scale),
        f64::from(ty) * f64::from(scale),
    ]));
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
    target
        .glyph_run(resources, run.font())
        .font_size(run.font_size())
        .normalized_coords(run.normalized_coords())
        .atlas_cache(atlas_cache)
        .fill_glyphs(glyphs)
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
