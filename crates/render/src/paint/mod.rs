//! 场景绘制入口：把保留的绘制记录编码进 `vello_gpu::Scene`。
//!
//! 编码始终产出完整帧：记录保存未平移内容坐标，这里按帧的滚动偏移平移一次
//! （ADR-0010）。记录重建与 damage 的产出在 [`records`]；滚动条几何同时供
//! 宿主命中测试使用。

mod records;
mod scrollbar;

pub use records::{PaintCache, PaintStats};
pub use scrollbar::Scrollbar;

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::kurbo::{Rect as KurboRect, RoundedRect, Shape, Stroke};

use zenui_style::BorderStyle;

use crate::gpu::{RenderError, RenderPalette, resolve_color};
use crate::layout::geometry::Rect;
use crate::scene::{DecorationKind, PaintElement, ResolvedStyle, TextRun, Visual, translated};

use self::records::PaintFrame;
use self::scrollbar::RADIUS;

pub(crate) fn encode(
    frame: &PaintFrame,
    scale: f32,
    palette: RenderPalette,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
) -> Result<(), RenderError> {
    let offset = frame.offset;
    for element in &frame.elements {
        let logical = translated(element.rect, offset);
        let rect = physical_rect(logical, scale);
        let style = element.resolved;
        paint_background(target, rect, element, style, palette, scale);
        paint_border(target, rect, element.visual, style, palette, scale);
        for (kind, decoration) in &element.decorations {
            let paint = match kind {
                DecorationKind::Selection => Some(palette.selection),
                DecorationKind::PreeditUnderline => Some(palette.accent),
                DecorationKind::Caret => None,
            };
            if let Some(paint) = paint {
                fill(
                    target,
                    physical_rect(translated(*decoration, offset), scale),
                    with_opacity(paint, style.opacity()),
                );
            }
        }
        if !element.text.is_empty() {
            let intrinsic = if element.disabled {
                palette.text_disabled
            } else if matches!(element.visual, Visual::Button { pressed: true }) {
                palette.text_inverse
            } else {
                palette.text
            };
            let paint = style
                .text_color()
                .map_or(intrinsic, |color| resolve_color(color, palette));
            target.set_paint(color(with_opacity(paint, style.opacity())));
            for run in &element.text {
                glyphs(target, resources, run, offset, scale)?;
            }
        }
    }
    if frame.caret_visible {
        for element in &frame.elements {
            if let Some(caret) = element.caret {
                fill(
                    target,
                    physical_rect(translated(caret, offset), scale),
                    with_opacity(palette.caret, element.resolved.opacity()),
                );
            }
        }
    }
    if let Some(bar) = frame.scrollbar {
        paint_scrollbar(target, bar, scale, palette);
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
        Visual::Text => None,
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
    let background = style
        .background()
        .map(|color| resolve_color(color, palette))
        .or(intrinsic);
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
        Visual::Container | Visual::Text => 0.0,
    };
    let widths = style.border_widths().map(|width| width.unwrap_or(default));
    let [top, right, bottom, left] = widths;
    if widths.iter().all(|width| *width <= 0.0) {
        return;
    }
    let paint = style
        .border_color()
        .map_or(palette.border, |color| resolve_color(color, palette));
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

fn glyphs(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    run: &TextRun,
    offset: i32,
    scale: f32,
) -> Result<(), RenderError> {
    let dy = -(offset as f32);
    let glyphs = run.glyphs().iter().map(|glyph| glifo::Glyph {
        id: glyph.id,
        x: glyph.x * scale,
        y: (glyph.y + dy) * scale,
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

/// RGBA 字节到 vello 颜色；清屏与绘制共享同一份转换。
pub(crate) fn color(rgba: [u8; 4]) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
}
