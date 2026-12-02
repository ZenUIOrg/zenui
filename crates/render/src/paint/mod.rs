//! 场景绘制入口：把保留的绘制记录编码进 `vello_gpu::Scene`。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按每条记录的平移与
//! 有效裁剪编码一次（ADR-0010 / ADR-0048）。记录重建与 damage 的产出在
//! [`records`]；滚动条几何同时供宿主命中测试使用。

mod records;
mod scrollbar;

pub use records::{PaintCache, PaintStats};
pub use scrollbar::Scrollbar;

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::kurbo::{
    Affine, BezPath, Point as KurboPoint, Rect as KurboRect, RoundedRect, Shape, Stroke,
};
use vello_gpu::peniko::ImageBrush;
use vello_gpu::{ImageSource, TextureId, TextureRegion};

use zenui_style::BorderStyle;

use crate::gpu::{RenderError, RenderPalette, resolve_color};
use crate::icon::{IconCommand, IconElement};
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect};
use crate::scene::{DecorationKind, PaintElement, ResolvedStyle, TextRun, Visual};

pub(crate) use self::records::PaintFrame;
use self::records::PaintItem;
use self::scrollbar::RADIUS;

pub(crate) fn encode(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
) -> Result<(), RenderError> {
    // 目标尺寸已经是物理像素；`physical_rect` 才把逻辑坐标乘以 scale。
    let viewport_clip = KurboRect::new(
        0.0,
        0.0,
        f64::from(target.width()),
        f64::from(target.height()),
    );
    for item in &frame.items {
        let clip = physical_rect(item.clip, scale);
        let clipped = clip != viewport_clip;
        if clipped {
            target.push_clip_rect(&clip);
        }
        paint_item(target, item, palette, scale, resources)?;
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
            fill(
                target,
                physical_rect(translated_by(caret, item.translation), scale),
                with_opacity(palette.caret, item.element.resolved.opacity()),
            );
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
    Ok(())
}

fn paint_item(
    target: &mut vello_gpu::Scene,
    item: &PaintItem,
    palette: RenderPalette,
    scale: f32,
    resources: &mut vello_gpu::Resources,
) -> Result<(), RenderError> {
    let element = &item.element;
    let logical = translated_by(element.rect, item.translation);
    let rect = physical_rect(logical, scale);
    let style = element.resolved;
    paint_background(target, rect, element, style, palette, scale);
    paint_border(target, rect, element.visual, style, palette, scale);
    paint_outline(target, rect, style, palette, scale);
    if let Some(icon) = &element.icon {
        paint_icon(
            target,
            icon,
            element,
            style,
            palette,
            item.translation,
            scale,
        );
    }
    if let Some(image) = &element.image {
        paint_image(target, image, style, palette, item.translation, scale);
    }
    for (kind, decoration) in &element.decorations {
        let paint = match kind {
            DecorationKind::Selection => Some(palette.selection),
            DecorationKind::PreeditUnderline => Some(palette.accent),
            DecorationKind::Underline | DecorationKind::Strikethrough => {
                Some(text_paint(element, style, palette))
            }
            DecorationKind::Caret => None,
        };
        if let Some(paint) = paint {
            fill(
                target,
                physical_rect(translated_by(*decoration, item.translation), scale),
                with_opacity(paint, style.opacity()),
            );
        }
    }
    if !element.text.is_empty() {
        let paint = text_paint(element, style, palette);
        target.set_paint(color(with_opacity(paint, style.opacity())));
        for run in &element.text {
            glyphs(target, resources, run, item.translation, scale)?;
        }
    }
    Ok(())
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
    target.fill_path(&rounded_path(track, RADIUS, scale));
    let thumb = physical_rect(bar.thumb(), scale);
    target.set_paint(color(palette.scrollbar_thumb));
    target.fill_path(&rounded_path(thumb, RADIUS, scale));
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

/// intrinsic 的背景先铺，class 的 `bg-*` 覆盖它；checkbox 的勾选块始终是强调色。
fn paint_background(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    element: &PaintElement,
    style: ResolvedStyle,
    palette: RenderPalette,
    scale: f32,
) {
    let visual = element.visual;
    let control = if element.pointer_pressed {
        palette.control_pressed
    } else if element.hovered {
        palette.control_hover
    } else {
        palette.control
    };
    let intrinsic = match visual {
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
    let background = style.background().map(resolve_color).or(intrinsic);
    if let Some(paint) = background {
        fill_rounded(target, rect, paint, style, scale);
    }
    if let Visual::Checkbox { checked: true } = visual {
        let inset = 4.0 * f64::from(scale);
        fill(
            target,
            KurboRect::new(
                rect.x0 + inset,
                rect.y0 + inset,
                rect.x1 - inset,
                rect.y1 - inset,
            ),
            with_opacity(palette.accent, style.opacity()),
        );
    }
}

/// intrinsic 的控件边框先铺，class 的 `border*` 覆盖宽度或颜色。
///
/// 四边等宽时沿用整条圆角描边；逐边宽度不同时按边填充内侧条带。逐边圆角
/// 目前没有消费者，混合宽度因此不裁剪到圆角。
fn paint_border(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    visual: Visual,
    style: ResolvedStyle,
    palette: RenderPalette,
    scale: f32,
) {
    if style.border_style() == BorderStyle::None {
        return;
    }
    let default = match visual {
        Visual::Button { .. } | Visual::Checkbox { .. } | Visual::TextInput => 1.0,
        Visual::Container | Visual::Text | Visual::Icon | Visual::Image => 0.0,
    };
    let widths = style.border_widths().map(|width| width.unwrap_or(default));
    let [top, right, bottom, left] = widths;
    if widths.iter().all(|width| *width <= 0.0) {
        return;
    }
    let paint = style.border_color().map_or(palette.border, resolve_color);
    if top == right && right == bottom && bottom == left {
        stroke_rounded(target, rect, paint, style, top * scale, scale);
        return;
    }
    let opacity = style.opacity();
    let mut band = |rect: KurboRect| {
        if rect.width() > 0.0 && rect.height() > 0.0 {
            fill(target, rect, with_opacity(paint, opacity));
        }
    };
    let extent = f64::from(scale);
    // 先画满宽的上下边，再在两者之间画左右边，角部不会因半透明填充叠加而变深。
    let inner_top = rect.y0 + f64::from(top) * extent;
    let inner_bottom = rect.y1 - f64::from(bottom) * extent;
    band(KurboRect::new(rect.x0, rect.y0, rect.x1, inner_top));
    band(KurboRect::new(rect.x0, inner_bottom, rect.x1, rect.y1));
    band(KurboRect::new(
        rect.x0,
        inner_top,
        rect.x0 + f64::from(left) * extent,
        inner_bottom,
    ));
    band(KurboRect::new(
        rect.x1 - f64::from(right) * extent,
        inner_top,
        rect.x1,
        inner_bottom,
    ));
}

/// 绘制元素的外轮廓（焦点环）：环带在边框盒外，间隙与宽度都按窗口 scale 放大。
///
/// 轮廓只受目标表面边界裁剪；它不进入布局、命中或辅助功能几何。未声明颜色时
/// 使用主题派生的 `ring`；圆角未声明时跟随元素圆角并向间隙与带宽外扩，避免
/// 外侧环带在圆角元素上被切角。环带在元素自身的背景与边框之后编码，子元素
/// 仍随后绘制。
fn paint_outline(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    style: ResolvedStyle,
    palette: RenderPalette,
    scale: f32,
) {
    let width = style.outline_width();
    if width <= 0.0 {
        return;
    }
    let paint = style.outline_color().map_or(palette.ring, resolve_color);
    let expand = f64::from(style.outline_offset() + width / 2.0) * f64::from(scale);
    let center = KurboRect::new(
        rect.x0 - expand,
        rect.y0 - expand,
        rect.x1 + expand,
        rect.y1 + expand,
    );
    let radius = outline_center_radius(style, rect, center, scale);
    target.set_paint(color(with_opacity(paint, style.opacity())));
    target.set_stroke(Stroke::new(f64::from(width) * f64::from(scale)));
    if radius > 0.0 {
        target.stroke_path(&rounded_path(center, radius, scale));
    } else {
        target.stroke_rect(&center);
    }
}

/// 轮廓描边的中心线圆角（逻辑点），夹到环带短边的一半。
///
/// 显式 `outline-radius-*` 直接给出中心线半径；`full` 取环带短边的一半。
/// 未声明时沿用元素圆角：胶囊圆角取边框盒短边的一半，再按间隙与半个带宽外扩。
fn outline_center_radius(
    style: ResolvedStyle,
    border: KurboRect,
    center: KurboRect,
    scale: f32,
) -> f32 {
    let dpi = f64::from(scale);
    let limit = (center.width().min(center.height()) / dpi / 2.0) as f32;
    let radius = if style.is_outline_radius_full() {
        limit
    } else if let Some(radius) = style.outline_radius() {
        radius
    } else if style.is_radius_full() {
        (border.width().min(border.height()) / dpi / 2.0) as f32
            + style.outline_offset()
            + style.outline_width() / 2.0
    } else {
        style.radius() + style.outline_offset() + style.outline_width() / 2.0
    };
    radius.clamp(0.0, limit)
}

/// 绘制一个图标叶节点：路径按内容盒等比放置，颜色继承文本色与禁用调色板。
///
/// 描边宽度是设计单位，与字形一起缩放；填充路径忽略描边宽度。条目平移
/// 在编码时应用一次，绘制记录仍保留内容坐标。
fn paint_icon(
    target: &mut vello_gpu::Scene,
    icon: &IconElement,
    element: &PaintElement,
    style: ResolvedStyle,
    palette: RenderPalette,
    translation: Point,
    scale: f32,
) {
    let placed = icon.clone().translated(translation);
    let intrinsic = if element.disabled {
        palette.text_disabled
    } else {
        palette.text
    };
    let paint = with_opacity(
        style.text_color().map_or(intrinsic, resolve_color),
        style.opacity(),
    );
    let dpi = f64::from(scale);
    let stroke_width = placed.stroke_width();
    let stroke = f64::from(stroke_width * scale);
    let device = |point: crate::icon::IconPoint| {
        let placed = placed.point(point);
        KurboPoint::new(f64::from(placed.x) * dpi, f64::from(placed.y) * dpi)
    };
    // 图标是 24 单位设计坐标中的字形；裁剪到内容盒加半个描边，防止自定义
    // 路径越界绘制，也让 damage 的保守范围可以只按内容盒计算。
    let rect = placed.rect();
    let half = stroke_width / 2.0;
    target.push_clip_rect(&physical_rect(
        Rect::new(
            rect.x - half,
            rect.y - half,
            rect.width + half * 2.0,
            rect.height + half * 2.0,
        ),
        scale,
    ));
    for path in placed.shape().paths() {
        let mut bezier = BezPath::new();
        // 第一个 MoveTo 之前的命令没有子路径起点，绘制时忽略。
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
            target.set_paint(color(paint));
            target.fill_path(&bezier);
        } else if stroke > 0.0 {
            target.set_paint(color(paint));
            target.set_stroke(Stroke::new(stroke));
            target.stroke_path(&bezier);
        }
    }
    target.pop_clip();
}

/// 绘制一个图像叶节点：内容裁剪到内容盒与元素圆角，目标矩形按 fit/对齐
/// 从纹理像素坐标映射到逻辑坐标。
///
/// 占位在内容盒内画中性控件底色与一圈边框，不读取资产像素；`invalid` 与
/// “尚未加载”共享同一视觉，尺寸仍来自元素布局。图像与图标一样裁剪到内容盒，
/// damage 的保守范围因此只需内容盒。
fn paint_image(
    target: &mut vello_gpu::Scene,
    image: &ImageElement,
    style: ResolvedStyle,
    palette: RenderPalette,
    translation: Point,
    scale: f32,
) {
    let content = translated_by(image.content_rect(), translation);
    let clip = physical_rect(content, scale);
    let radius = corner_radius(style, clip, scale);
    if radius > 0.0 {
        target.push_clip_path(&rounded_path(clip, radius, scale));
    } else {
        target.push_clip_rect(&clip);
    }
    if let Some(asset) = image.asset()
        && !image.is_placeholder()
    {
        let handle = asset.handle();
        let dest = translated_by(image.rect(), translation);
        let geometry = intersect_rect(dest, content);
        if geometry.width > 0.0 && geometry.height > 0.0 {
            let dpi = f64::from(scale);
            let transform = Affine::translate((f64::from(dest.x) * dpi, f64::from(dest.y) * dpi))
                * Affine::scale_non_uniform(
                    f64::from(dest.width) * dpi / f64::from(handle.width()),
                    f64::from(dest.height) * dpi / f64::from(handle.height()),
                );
            let sampler = vello_gpu::peniko::ImageSampler {
                alpha: style.opacity(),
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
            target.fill_rect(&physical_rect(geometry, scale));
            target.reset_paint_transform();
        }
    } else {
        let paint = with_opacity(palette.control, style.opacity());
        if radius > 0.0 {
            target.set_paint(color(paint));
            target.fill_path(&rounded_path(clip, radius, scale));
        } else {
            fill(target, clip, paint);
        }
        target.set_paint(color(with_opacity(palette.border, style.opacity())));
        target.set_stroke(Stroke::new(f64::from(scale)));
        if radius > 0.0 {
            target.stroke_path(&rounded_path(clip, radius, scale));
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

fn glyphs(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    run: &TextRun,
    translation: Point,
    scale: f32,
) -> Result<(), RenderError> {
    let glyphs = run.glyphs().iter().map(|glyph| glifo::Glyph {
        id: glyph.id,
        x: (glyph.x + translation.x) * scale,
        y: (glyph.y + translation.y) * scale,
    });
    target
        .glyph_run(resources, run.font())
        .font_size(run.font_size() * scale)
        .normalized_coords(run.normalized_coords())
        .atlas_cache(false)
        .fill_glyphs(glyphs)
        .map_err(|error| RenderError::Render {
            message: error.to_string(),
        })
}

fn fill(target: &mut vello_gpu::Scene, rect: KurboRect, paint: [u8; 4]) {
    target.set_paint(color(paint));
    target.fill_rect(&rect);
}

fn fill_rounded(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    paint: [u8; 4],
    style: ResolvedStyle,
    scale: f32,
) {
    target.set_paint(color(with_opacity(paint, style.opacity())));
    let radius = corner_radius(style, rect, scale);
    if radius > 0.0 {
        target.fill_path(&rounded_path(rect, radius, scale));
    } else {
        target.fill_rect(&rect);
    }
}

fn stroke_rounded(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    paint: [u8; 4],
    style: ResolvedStyle,
    width: f32,
    scale: f32,
) {
    target.set_paint(color(with_opacity(paint, style.opacity())));
    target.set_stroke(Stroke::new(f64::from(width)));
    let radius = corner_radius(style, rect, scale);
    if radius > 0.0 {
        target.stroke_path(&rounded_path(rect, radius, scale));
    } else {
        target.stroke_rect(&rect);
    }
}

/// 绘制使用的逻辑圆角；胶囊圆角按物理盒较短边的一半换算回逻辑点。
fn corner_radius(style: ResolvedStyle, rect: KurboRect, scale: f32) -> f32 {
    if style.is_radius_full() {
        let shorter = rect.width().min(rect.height());
        (shorter / f64::from(scale) / 2.0) as f32
    } else {
        style.radius()
    }
}

fn rounded_path(rect: KurboRect, radius: f32, scale: f32) -> vello_gpu::kurbo::BezPath {
    RoundedRect::from_rect(rect, f64::from(radius) * f64::from(scale)).to_path(0.1)
}

fn with_opacity(paint: [u8; 4], opacity: f32) -> [u8; 4] {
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

fn translated_by(rect: Rect, translation: Point) -> Rect {
    Rect::new(
        rect.x + translation.x,
        rect.y + translation.y,
        rect.width,
        rect.height,
    )
}

/// RGBA 字节到 vello 颜色；清屏与绘制共享同一份转换。
pub(crate) fn color(rgba: [u8; 4]) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
}
