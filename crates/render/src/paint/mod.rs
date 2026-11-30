//! 场景绘制入口：把 [`Scene`] 的背景、边框、文本与滚动条编码进 `vello_gpu::Scene`。
//!
//! 绘制只读取场景的公开几何与解析样式；滚动条几何同时供宿主命中测试使用。

mod scrollbar;

pub use scrollbar::Scrollbar;

use vello_gpu::color::{AlphaColor, Srgb};
use vello_gpu::kurbo::{Rect as KurboRect, RoundedRect, Shape, Stroke};

use crate::gpu::{RenderError, RenderPalette, resolve_color};
use crate::layout::geometry::Rect;
use crate::scene::{DecorationKind, ResolvedStyle, Scene, SceneElement, TextRun, Visual};

use self::scrollbar::RADIUS;

pub(crate) fn paint(
    scene: &Scene,
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    palette: RenderPalette,
) -> Result<(), RenderError> {
    let scale = scene.viewport().scale();
    for element in scene.visible_elements() {
        let logical = element.rect();
        let rect = physical_rect(logical, scale);
        let style = element.resolved_style();
        paint_background(target, rect, element, style, palette, scale);
        paint_border(target, rect, element.visual(), style, palette, scale);
        for decoration in scene.decorations() {
            if decoration.node() != element.id() {
                continue;
            }
            let paint = match decoration.kind() {
                DecorationKind::Selection => Some(palette.selection),
                DecorationKind::PreeditUnderline => Some(palette.accent),
                DecorationKind::Caret => None,
            };
            if let Some(paint) = paint {
                fill(
                    target,
                    physical_rect(decoration.rect(), scale),
                    with_opacity(paint, style.opacity()),
                );
            }
        }
        if !element.text().is_empty() {
            let intrinsic = if element.disabled() {
                palette.text_disabled
            } else if matches!(element.visual(), Visual::Button { pressed: true }) {
                palette.text_inverse
            } else {
                palette.text
            };
            let paint = style
                .text_color()
                .map_or(intrinsic, |color| resolve_color(color, palette));
            target.set_paint(color(with_opacity(paint, style.opacity())));
            for run in element.text() {
                glyphs(target, resources, run, scale)?;
            }
        }
    }
    if scene.caret_visible() {
        for decoration in scene.decorations() {
            if decoration.kind() == DecorationKind::Caret {
                let opacity = scene
                    .node(decoration.node())
                    .map_or(1.0, |element| element.resolved_style().opacity());
                fill(
                    target,
                    physical_rect(decoration.rect(), scale),
                    with_opacity(palette.caret, opacity),
                );
            }
        }
    }
    if let Some(bar) = scene.scrollbar() {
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
    element: &SceneElement,
    style: ResolvedStyle,
    palette: RenderPalette,
    scale: f32,
) {
    let visual = element.visual();
    let control = if element.pointer_pressed() {
        palette.control_pressed
    } else if element.hovered() {
        palette.control_hover
    } else {
        palette.control
    };
    let intrinsic = match visual {
        Visual::Container => Some(palette.surface),
        Visual::Text => None,
        Visual::Button { pressed: true } => Some(if element.pointer_pressed() {
            palette.accent_pressed
        } else if element.hovered() {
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

/// intrinsic 的控件边框先铺，class 的 `border` / `border-*` 覆盖宽度或颜色。
fn paint_border(
    target: &mut vello_gpu::Scene,
    rect: KurboRect,
    visual: Visual,
    style: ResolvedStyle,
    palette: RenderPalette,
    scale: f32,
) {
    let width = style.border_width().unwrap_or(match visual {
        Visual::Button { .. } | Visual::Checkbox { .. } | Visual::TextInput => 1.0,
        Visual::Container | Visual::Text => 0.0,
    });
    if width <= 0.0 {
        return;
    }
    let paint = style
        .border_color()
        .map_or(palette.border, |color| resolve_color(color, palette));
    stroke_rounded(target, rect, paint, style, width * scale, scale);
}

fn glyphs(
    target: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    run: &TextRun,
    scale: f32,
) -> Result<(), RenderError> {
    let glyphs = run.glyphs().iter().map(|glyph| glifo::Glyph {
        id: glyph.id,
        x: glyph.x * scale,
        y: glyph.y * scale,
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
    if style.radius() > 0.0 {
        target.fill_path(&rounded_path(rect, style.radius(), scale));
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
    if style.radius() > 0.0 {
        target.stroke_path(&rounded_path(rect, style.radius(), scale));
    } else {
        target.stroke_rect(&rect);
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
