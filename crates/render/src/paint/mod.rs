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
use crate::layout::geometry::Rect;
use crate::scene::{DecorationKind, PaintElement, ResolvedStyle, Shadow, TextRun, Visual};

pub(crate) use self::records::PaintFrame;
use self::records::PaintItem;
use self::scrollbar::RADIUS;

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
            fill(
                target,
                logical_rect(caret),
                with_opacity(palette.caret, item.element.resolved.opacity()),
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
    paint_shadow(target, rect, style);
    paint_background(target, rect, element, style, palette);
    paint_border(target, rect, element.visual, style, palette);
    paint_outline(target, rect, style, palette);
    if let Some(icon) = &element.icon {
        paint_icon(target, icon, element, style, palette);
    }
    if let Some(image) = &element.image {
        paint_image(target, image, style, palette);
    }
    for (kind, decoration) in &element.decorations {
        let paint = match kind {
            DecorationKind::Selection => Some(palette.selection),
            DecorationKind::PreeditUnderline => Some(palette.accent),
            DecorationKind::Underline
            | DecorationKind::Strikethrough
            | DecorationKind::AccessKey => Some(text_paint(element, style, palette)),
            DecorationKind::Caret => None,
        };
        if let Some(paint) = paint {
            fill(
                target,
                logical_rect(*decoration),
                with_opacity(paint, style.opacity()),
            );
        }
    }
    if !element.text.is_empty() {
        let paint = text_paint(element, style, palette);
        target.set_paint(color(with_opacity(paint, style.opacity())));
        for run in &element.text {
            glyphs(target, resources, run, glyph_fallbacks, glyph_scale);
        }
    }
    Ok(())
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

/// 绘制主题解析后的阴影；模糊半径换算成高斯标准差（σ = blur / 2）。
fn paint_shadow(target: &mut vello_gpu::Scene, rect: KurboRect, style: ResolvedStyle) {
    let Some(shadow) = style.shadow() else {
        return;
    };
    paint_shadow_value(target, rect, style, shadow);
}

fn paint_shadow_value(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    style: ResolvedStyle,
    shadow: Shadow,
) {
    let offset_x = f64::from(shadow.offset_x());
    let offset_y = f64::from(shadow.offset_y());
    let spread = f64::from(shadow.spread());
    let blur = shadow.blur().max(0.0);
    if offset_x == 0.0 && offset_y == 0.0 && spread == 0.0 && blur == 0.0 {
        return;
    }
    let paint = with_opacity(shadow.color(), style.opacity());
    if paint[3] == 0 {
        return;
    }
    let shadow_rect = KurboRect::new(
        rect.x0 + offset_x - spread,
        rect.y0 + offset_y - spread,
        rect.x1 + offset_x + spread,
        rect.y1 + offset_y + spread,
    );
    if shadow_rect.width() <= 0.0 || shadow_rect.height() <= 0.0 {
        // 负扩散大于盒的一半时阴影没有面积。
        return;
    }
    let (base_rx, base_ry) = corner_radii(style, rect);
    let rx = (base_rx + spread).max(0.0).min(shadow_rect.width() / 2.0);
    let ry = (base_ry + spread).max(0.0).min(shadow_rect.height() / 2.0);
    target.set_paint(color(paint));
    if blur > 0.0 {
        target.fill_blurred_rounded_rect(&shadow_rect, rx.min(ry) as f32, blur / 2.0);
    } else if rx > 0.0 || ry > 0.0 {
        target.fill_path(&rounded_rect_path(shadow_rect, rx, ry));
    } else {
        target.fill_rect(&shadow_rect);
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

/// intrinsic 的背景先铺，class 的 `bg-*` 覆盖它；checkbox 的勾选块始终是强调色。
fn paint_background(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    element: &PaintElement,
    style: ResolvedStyle,
    palette: RenderPalette,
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
    let background = style.background().map(resolve_color).or(intrinsic);
    if let Some(paint) = background {
        fill_rounded(target, rect, paint, style);
    }
    if let Visual::Checkbox { checked: true } = visual {
        let inset = 4.0;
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
        stroke_rounded(target, rect, paint, style, top);
        return;
    }
    let opacity = style.opacity();
    let mut band = |rect: KurboRect| {
        if rect.width() > 0.0 && rect.height() > 0.0 {
            fill(target, rect, with_opacity(paint, opacity));
        }
    };
    // 先画满宽的上下边，再在两者之间画左右边，角部不会因半透明填充叠加而变深。
    let inner_top = rect.y0 + f64::from(top);
    let inner_bottom = rect.y1 - f64::from(bottom);
    band(KurboRect::new(rect.x0, rect.y0, rect.x1, inner_top));
    band(KurboRect::new(rect.x0, inner_bottom, rect.x1, rect.y1));
    band(KurboRect::new(
        rect.x0,
        inner_top,
        rect.x0 + f64::from(left),
        inner_bottom,
    ));
    band(KurboRect::new(
        rect.x1 - f64::from(right),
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
) {
    let width = style.outline_width();
    if width <= 0.0 {
        return;
    }
    let paint = style.outline_color().map_or(palette.ring, resolve_color);
    let expand = f64::from(style.outline_offset() + width / 2.0);
    let center = KurboRect::new(
        rect.x0 - expand,
        rect.y0 - expand,
        rect.x1 + expand,
        rect.y1 + expand,
    );
    let (rx, ry) = outline_center_radii(style, rect, center);
    target.set_paint(color(with_opacity(paint, style.opacity())));
    target.set_stroke(Stroke::new(f64::from(width)));
    if rx > 0.0 || ry > 0.0 {
        target.stroke_path(&rounded_rect_path(center, rx, ry));
    } else {
        target.stroke_rect(&center);
    }
}

/// 轮廓描边的中心线圆角 `(rx, ry)`（逻辑点），夹到环带对应轴的一半。
///
/// 显式 `outline-radius-*` 直接给出中心线半径；`full` 取环带短边的一半。
/// 未声明时沿用元素圆角（含百分比/椭圆圆角）并按间隙与半个带宽外扩。
fn outline_center_radii(style: ResolvedStyle, border: KurboRect, center: KurboRect) -> (f64, f64) {
    let limit_x = center.width() / 2.0;
    let limit_y = center.height() / 2.0;
    let limit_min = limit_x.min(limit_y);
    if style.is_outline_radius_full() {
        (limit_min, limit_min)
    } else if let Some(radius) = style.outline_radius() {
        let r = f64::from(radius).clamp(0.0, limit_min);
        (r, r)
    } else if style.has_dynamic_radius() {
        let expand = f64::from(style.outline_offset() + style.outline_width() / 2.0);
        let (base_rx, base_ry) = corner_radii(style, border);
        (
            (base_rx + expand).clamp(0.0, limit_x),
            (base_ry + expand).clamp(0.0, limit_y),
        )
    } else {
        let expand = f64::from(style.outline_offset() + style.outline_width() / 2.0);
        let base = if style.is_radius_full() {
            border.width().min(border.height()) / 2.0
        } else {
            f64::from(style.radius())
        };
        let r = (base + expand).clamp(0.0, limit_min);
        (r, r)
    }
}

/// 绘制一个图标叶节点：路径按内容盒等比放置，颜色继承文本色与禁用调色板。
///
/// 描边宽度是设计单位，与字形一起缩放；填充路径忽略描边宽度。几何保持内容
/// 坐标，滚动与绘制变换在编码时统一应用。
fn paint_icon(
    target: &mut vello_gpu::Scene,
    icon: &IconElement,
    element: &PaintElement,
    style: ResolvedStyle,
    palette: RenderPalette,
) {
    let intrinsic = if element.disabled {
        palette.text_disabled
    } else {
        palette.text
    };
    let paint = with_opacity(
        style.text_color().map_or(intrinsic, resolve_color),
        style.opacity(),
    );
    let stroke_width = icon.stroke_width();
    let stroke = f64::from(stroke_width);
    let device = |point: crate::icon::IconPoint| {
        let placed = icon.point(point);
        KurboPoint::new(f64::from(placed.x), f64::from(placed.y))
    };
    // 图标是 24 单位设计坐标中的字形；裁剪到内容盒加半个描边，防止自定义
    // 路径越界绘制，也让 damage 的保守范围可以只按内容盒计算。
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
) {
    let content = image.content_rect();
    let clip = logical_rect(content);
    let (rx, ry) = corner_radii(style, clip);
    let has_radius = rx > 0.0 || ry > 0.0;
    if has_radius {
        target.push_clip_path(&rounded_rect_path(clip, rx, ry));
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
            // 绘制变换已在场景坐标生效；paint 变换只需把纹理像素映射到逻辑
            // 目标矩形，再由当前变换缩放到物理像素。
            let transform = Affine::translate((f64::from(dest.x), f64::from(dest.y)))
                * Affine::scale_non_uniform(
                    f64::from(dest.width) / f64::from(handle.width()),
                    f64::from(dest.height) / f64::from(handle.height()),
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
            target.fill_rect(&logical_rect(geometry));
            target.reset_paint_transform();
        }
    } else {
        let paint = with_opacity(palette.control, style.opacity());
        if has_radius {
            target.set_paint(color(paint));
            target.fill_path(&rounded_rect_path(clip, rx, ry));
        } else {
            fill(target, clip, paint);
        }
        target.set_paint(color(with_opacity(palette.border, style.opacity())));
        target.set_stroke(Stroke::new(1.0));
        if has_radius {
            target.stroke_path(&rounded_rect_path(clip, rx, ry));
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

/// 绘制一个字形 run，并把无法绘制的字形替换成确定性标记。
///
/// 单色 run 先整条绘制；失败时 glifo 已画出其余字形，这里只给第一个被跳过
/// 的字形补标记。彩色 run 逐字形绘制：只有这样才能区分“该字形没有可绘制
/// 表示”与“其余字形正常”，既不整帧失败，也不把可绘制字形重绘一遍。COLR
/// 与位图分支的保存/恢复由 glifo 负责，当前文本色在每次调用后保持不变。
///
/// 彩色 run 开启 glifo 的字形图集：COLR 与 PNG 位图在其中按
/// 字体身份、字号、variation、上下文颜色与位图格式缓存，图集属于当前
/// [`vello_gpu::Resources`]，因此设备代际天然隔离。Vello GPU 不支持直接
/// 绘制 `Pixmap`；PNG 位图必须经过图集，超出图集字号上限或只有不支持的
/// 原始位图且无轮廓的字形使用替换标记。
fn glyphs(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    run: &TextRun,
    glyph_fallbacks: &mut u64,
    glyph_scale: f32,
) {
    if run.font_size() <= 0.0 {
        return;
    }
    let positioned = |glyph: &crate::scene::PositionedGlyph| glifo::Glyph {
        id: glyph.id,
        x: glyph.x,
        y: glyph.y,
    };
    let format = run.color_glyph_format();
    if format == crate::ColorGlyphFormat::Monochrome {
        let glyphs = run.glyphs().iter().map(positioned);
        if let Err(error) = fill_glyphs(target, resources, run, glyphs, false) {
            if let Some(glyph) = run.glyphs().get(error.first_skipped.index) {
                paint_glyph_fallback(target, run, *glyph);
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
            paint_glyph_fallback(target, run, *glyph);
            *glyph_fallbacks += 1;
            continue;
        }
        let single = std::iter::once(positioned(glyph));
        if fill_glyphs(target, resources, run, single, true).is_err() {
            paint_glyph_fallback(target, run, *glyph);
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

/// 字形没有任何可绘制表示时的替换标记。
///
/// 标记占字形前进宽度的大部分、位于基线上方的 em 盒内：一个描边矩形加一条
/// 对角线。它使用当前文本色与不透明度，因此禁用、深色主题与 selection 上的
/// 对比度与其他文本一致；几何只用于绘制，不进入 caret、命中或 UIA。
fn paint_glyph_fallback(
    target: &mut vello_gpu::Scene,
    run: &TextRun,
    glyph: crate::scene::PositionedGlyph,
) {
    let size = run.font_size().max(1.0);
    let advance = glyph.advance.max(size * 0.25);
    let inset = (advance * 0.12).min(size * 0.12);
    let left = glyph.x + inset;
    let right = glyph.x + advance - inset;
    let top = run.baseline() - size * 0.72;
    let bottom = run.baseline() + size * 0.12;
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

fn fill_rounded(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    paint: [u8; 4],
    style: ResolvedStyle,
) {
    target.set_paint(color(with_opacity(paint, style.opacity())));
    let (rx, ry) = corner_radii(style, rect);
    if rx > 0.0 || ry > 0.0 {
        target.fill_path(&rounded_rect_path(rect, rx, ry));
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
) {
    target.set_paint(color(with_opacity(paint, style.opacity())));
    target.set_stroke(Stroke::new(f64::from(width)));
    let (rx, ry) = corner_radii(style, rect);
    if rx > 0.0 || ry > 0.0 {
        target.stroke_path(&rounded_rect_path(rect, rx, ry));
    } else {
        target.stroke_rect(&rect);
    }
}

/// 绘制使用的逻辑圆角 `(rx, ry)`；胶囊圆角取短边一半，百分比/`calc()` 圆角按盒宽高分别求值。
fn corner_radii(style: ResolvedStyle, rect: KurboRect) -> (f64, f64) {
    let (rx, ry) = style.effective_radii(rect.width() as f32, rect.height() as f32);
    (f64::from(rx), f64::from(ry))
}

fn rounded_path(rect: KurboRect, radius: f32) -> vello_gpu::kurbo::BezPath {
    RoundedRect::from_rect(rect, f64::from(radius)).to_path(0.1)
}

/// 构造圆角矩形路径：等径角沿用 `kurbo::RoundedRect` 以保持既有像素基线一致，
/// 非等径椭圆圆角（如非正方形盒上的 `border-radius: 25%`）以四段三次贝塞尔四分之一椭圆精确编码。
fn rounded_rect_path(rect: KurboRect, rx: f64, ry: f64) -> BezPath {
    if (rx - ry).abs() <= 1e-3 {
        return RoundedRect::from_rect(rect, rx).to_path(0.1);
    }
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let rx = rx.clamp(0.0, rect.width() / 2.0);
    let ry = ry.clamp(0.0, rect.height() / 2.0);
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let mut path = BezPath::new();
    path.move_to((x0 + rx, y0));
    path.line_to((x1 - rx, y0));
    path.curve_to((x1 - rx + kx, y0), (x1, y0 + ry - ky), (x1, y0 + ry));
    path.line_to((x1, y1 - ry));
    path.curve_to((x1, y1 - ry + ky), (x1 - rx + kx, y1), (x1 - rx, y1));
    path.line_to((x0 + rx, y1));
    path.curve_to((x0 + rx - kx, y1), (x0, y1 - ry + ky), (x0, y1 - ry));
    path.line_to((x0, y0 + ry));
    path.curve_to((x0, y0 + ry - ky), (x0 + rx - kx, y0), (x0 + rx, y0));
    path.close_path();
    path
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
