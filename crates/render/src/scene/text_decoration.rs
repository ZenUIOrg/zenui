//! 祖先文本装饰线传播、编辑态装饰几何与 `::selection` 装饰线非抑制计划。
//!
//! 职责：
//! - 遵循 CSS Text Decoration 3：文本装饰属性不进入 `ComputedStyle` 继承链，而在场景发射期沿流内后代传播，
//!   并在后代显式声明 `text-decoration-line: none` / `no-underline` 或脱离文档流（`absolute`/`fixed`/块级容器内的 `float`/overlay）时停止；
//! - 颜色与字体相对度量（`auto` 偏移与 `from-font` 粗细）均在声明祖先的上下文求值，不随后代 `color`、字号或字体族漂移；
//! - `SelectionDecorationPlan` 单源统一 `paint_bounds`、预整形外扩与 `paint` 扣减/重绘，确保 `::selection { text-decoration-line: none }`
//!   不抑制基线装饰，且 `::selection { text-decoration-line: overline }` 仅替换同名装饰线而不抹除基线 `underline`。

use zenui_presentation::SnapshotElement;
use zenui_style::Color;
use zenui_style::cascade::{
    LengthPercentageOrAuto, TextDecorationLineFlags, TextDecorationStyleVal,
    TextDecorationThicknessVal,
};

use crate::layout::geometry::{Point, Rect};
use crate::palette::RenderPalette;
use crate::text::{CharRange, ShapedText, TextShaper, TextStyle, line_geometry};

use super::paint_record::{DecorationKind, TextRun};
use super::paint_visuals::{DynamicColorOverride, PaintVisuals};
use super::pseudo::SelectionVisual;
use super::style::ResolvedStyle;
use super::style_interp::{
    VisualLineIndex, effective_decoration_flags, resolve_decoration_thickness,
};

/// 单源文本装饰线相对基矩形 `(x0..x1, y0..y0 + h)` 的保守绘制外扩量（供预整形外扩、`paint_bounds`、选区过滤与绘制共用）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecorationMargins {
    pub(crate) pad_x: f64,
    pub(crate) pad_top: f64,
    pub(crate) pad_bottom: f64,
}

/// 单源 `double` 装饰线单条高度与双条间距（`paint_text_decoration` 与 `decoration_paint_margins` 共用）。
pub(crate) fn double_decoration_metrics(h: f64) -> (f64, f64) {
    let min_s = h.min(1.0);
    ((h * 0.6).max(min_s), (h * 0.8).max(min_s))
}

/// 单源 `wavy` 装饰线振幅、半周期步长与描边宽度（`paint_text_decoration` 与 `decoration_paint_margins` 共用）。
pub(crate) fn wavy_decoration_metrics(h: f64) -> (f64, f64, f64) {
    let min_s = h.min(1.0);
    (
        (h * 1.1).max(1.5 * min_s),
        (h * 2.0).max(3.0 * min_s),
        (h * 0.85).max(min_s),
    )
}

/// 单源返回装饰线相对基矩形 `(x0..x1, y0..y0 + h)` 实际描边/填充所需的外扩量。
pub(crate) fn decoration_paint_margins(style: TextDecorationStyleVal, h: f64) -> DecorationMargins {
    if !h.is_finite() || h <= 0.0 {
        return DecorationMargins {
            pad_x: 0.0,
            pad_top: 0.0,
            pad_bottom: 0.0,
        };
    }
    match style {
        TextDecorationStyleVal::Solid | TextDecorationStyleVal::Dashed => DecorationMargins {
            pad_x: 0.0,
            pad_top: 0.0,
            pad_bottom: 0.0,
        },
        // `Stroke::new(h).with_caps(Cap::Round)` 沿 `mid_y = y0 + h * 0.5` 水平描边：
        // 圆帽半径 `h / 2` 仅在 X 两端外扩 `±h / 2`，纵向严格落在 `[y0, y0 + h]` 内。
        TextDecorationStyleVal::Dotted => DecorationMargins {
            pad_x: h * 0.5,
            pad_top: 0.0,
            pad_bottom: 0.0,
        },
        TextDecorationStyleVal::Double => {
            let (stripe, gap) = double_decoration_metrics(h);
            DecorationMargins {
                pad_x: 0.0,
                pad_top: 0.0,
                pad_bottom: (stripe * 2.0 + gap - h).max(0.0),
            }
        }
        TextDecorationStyleVal::Wavy => {
            let (amp, _, stroke) = wavy_decoration_metrics(h);
            // 二次贝塞尔极值在 `±0.5 * amp`，再外扩半描边覆盖波峰与端点斜切水平突出。
            let half_extent = amp * 0.5 + stroke * 0.5 + 0.5;
            let pad_v = (half_extent - h * 0.5).max(0.0);
            DecorationMargins {
                pad_x: stroke * 0.5,
                pad_top: pad_v,
                pad_bottom: pad_v,
            }
        }
    }
}

/// 以 `f64` 精度计算单条装饰线的保守包围盒（`clipped_x` 为真时水平受选区切片裁剪，不外扩 `pad_x`）。
pub(crate) fn decoration_extent_f64(
    x0: f64,
    y0: f64,
    x1: f64,
    h: f64,
    style: TextDecorationStyleVal,
    clipped_x: bool,
) -> Rect {
    if !x0.is_finite()
        || !y0.is_finite()
        || !x1.is_finite()
        || !h.is_finite()
        || x1 <= x0
        || h <= 0.0
    {
        return Rect::new(
            x0 as f32,
            y0 as f32,
            (x1 - x0).max(0.0) as f32,
            h.max(0.0) as f32,
        );
    }
    let m = decoration_paint_margins(style, h);
    let px = if clipped_x { 0.0 } else { m.pad_x };
    let left = x0 - px;
    let top = y0 - m.pad_top;
    let right = x1 + px;
    let bottom = y0 + h + m.pad_bottom;
    Rect::new(
        left as f32,
        top as f32,
        (right - left).max(0.0) as f32,
        (bottom - top).max(0.0) as f32,
    )
}

/// 返回未水平裁剪的文本装饰线按 `TextDecorationStyleVal` 实际绘制时的保守包围盒。
pub(crate) fn decoration_paint_extent(rect: Rect, style: TextDecorationStyleVal) -> Rect {
    if !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
    {
        return rect;
    }
    decoration_extent_f64(
        f64::from(rect.x),
        f64::from(rect.y),
        f64::from(rect.right()),
        f64::from(rect.height),
        style,
        false,
    )
}

/// 单源解析下划线偏移（`auto` 取 `(font_size * 0.1).max(1.0)`）。
pub(crate) fn resolve_underline_offset_px(spec: LengthPercentageOrAuto, font_size: f32) -> f32 {
    match spec {
        LengthPercentageOrAuto::Auto => (font_size * 0.1).max(1.0),
        LengthPercentageOrAuto::Value(lp) => lp.resolve_px(font_size),
    }
}

/// 从已物化装饰线反推所属视觉行基线（`f64` 精度，供 `paint_bounds` 与 `paint` 共用）。
pub(crate) fn estimate_decoration_baseline(
    kind: DecorationKind,
    y0: f64,
    underline_offset: f64,
    font_size: f64,
) -> f64 {
    match kind {
        DecorationKind::Underline => y0 - underline_offset,
        DecorationKind::Overline => y0 + font_size * 0.85,
        _ => y0 + font_size * 0.3,
    }
}

/// 单源解析选区矩形所属视觉行的 `(baseline_f64, font_size, font_underline_thickness)`。
pub(crate) fn resolve_selection_line_metrics(
    line_index: &VisualLineIndex,
    line_idx: Option<usize>,
    sel_y1: f64,
    fallback_font_size: f32,
) -> (f64, f32, f32) {
    line_idx.and_then(|i| line_index.lines.get(i)).map_or(
        (
            sel_y1 - f64::from(fallback_font_size) * 0.2,
            fallback_font_size,
            0.0,
        ),
        |l| (l.baseline, l.font_size, l.font_underline_thickness),
    )
}

/// 单源解析单条祖先传播装饰在 `::selection` 非线型覆写下的 `(line_idx, y0_f64, thick_f64, style)`。
pub(crate) fn resolve_restyled_propagated_line(
    draw: &PropagatedDecorationDraw,
    line_index: &VisualLineIndex,
    sel: &SelectionVisual,
) -> Option<(Option<usize>, f64, f64, TextDecorationStyleVal)> {
    let draw_base = estimate_decoration_baseline(
        draw.kind,
        f64::from(draw.rect.y),
        f64::from(draw.underline_offset),
        f64::from(draw.font_size),
    );
    let line_idx = line_index.nearest_by_baseline(draw_base);
    let (baseline, fs, font_ul) = line_idx
        .and_then(|i| line_index.lines.get(i))
        .map_or((draw_base, draw.font_size, 0.0), |l| {
            (l.baseline, l.font_size, l.font_underline_thickness)
        });
    let thick = match sel.text_decoration_thickness {
        Some(spec) => f64::from(resolve_decoration_thickness(spec, fs, font_ul)),
        None => f64::from(draw.rect.height),
    };
    if !thick.is_finite() || thick <= 0.0 {
        return None;
    }
    let y0 = match draw.kind {
        DecorationKind::Underline => match sel.text_underline_offset {
            Some(spec) => baseline + f64::from(resolve_underline_offset_px(spec, fs)),
            None => f64::from(draw.rect.y),
        },
        _ => f64::from(draw.rect.y),
    };
    Some((
        line_idx,
        y0,
        thick,
        sel.text_decoration_style.unwrap_or(draw.style),
    ))
}

/// 沿流内后代传播的祖先文本装饰颜色来源（在绘制阶段按主题调色板与祖先状态解析）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PropagatedDecorationColor {
    pub(crate) ancestor_text_color: Option<Color>,
    pub(crate) ancestor_disabled: bool,
    pub(crate) ancestor_button_pressed: bool,
    pub(crate) override_color: DynamicColorOverride,
}

impl PropagatedDecorationColor {
    /// 按声明祖先的文本前景色上下文解析最终 RGBA8 颜色（与 `paint::text_paint` 保持单源一致）。
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn resolve(
        &self,
        palette: RenderPalette,
        resolve_color: impl Fn(Color) -> [u8; 4],
    ) -> [u8; 4] {
        let intrinsic = if self.ancestor_disabled {
            palette.text_disabled
        } else if self.ancestor_button_pressed {
            palette.text_inverse
        } else {
            palette.text
        };
        let cur_text = self.ancestor_text_color.map_or(intrinsic, &resolve_color);
        self.override_color
            .resolve_with_current(cur_text, || cur_text, resolve_color)
    }
}

/// 沿场景树发射期传递的单个祖先文本装饰规格（不进入 `ComputedStyle` 继承链）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PropagatedDecorationSpec {
    pub(crate) flags: TextDecorationLineFlags,
    pub(crate) color: PropagatedDecorationColor,
    pub(crate) style: TextDecorationStyleVal,
    /// 在声明祖先自身字体与字号上下文中已解析的装饰线粗细（逻辑像素，恒为有限正值）。
    pub(crate) thickness_px: f32,
    /// 在声明祖先自身字号上下文中已解析的下划线偏移（逻辑像素）。
    pub(crate) underline_offset_px: f32,
}

/// 已按后代文本行几何物化的单个祖先文本装饰绘制项。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PropagatedDecorationDraw {
    pub(crate) kind: DecorationKind,
    pub(crate) rect: Rect,
    pub(crate) color: PropagatedDecorationColor,
    pub(crate) style: TextDecorationStyleVal,
    pub(crate) underline_offset: f32,
    pub(crate) font_size: f32,
}

/// `::selection` 对自身基线装饰与祖先传播装饰的统一扣减与重绘计划。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SelectionDecorationPlan {
    /// 需从元素自身 `decorations` 扣减的线型位掩码。
    pub(crate) own_cutout_flags: TextDecorationLineFlags,
    /// 需从 `propagated_decorations` 扣减的线型位掩码。
    pub(crate) propagated_cutout_flags: TextDecorationLineFlags,
    /// 使用 `::selection` 自身样式/粗细/偏移/颜色绘制的线型位掩码（自身覆写与显式新增线型）。
    pub(crate) draw_flags: TextDecorationLineFlags,
    /// 仅因 `::selection { color }` 变更而按基线样式/粗细/偏移重染色的自身 `currentColor` 线型位掩码。
    pub(crate) recolor_base_flags: TextDecorationLineFlags,
    /// 选区未声明 `text-decoration-line` 但声明了颜色/样式/粗细/偏移覆写时，
    /// 按各祖先装饰项自身默认值叠加选区覆写后重绘的传播装饰线型位掩码。
    pub(crate) restyle_propagated_flags: TextDecorationLineFlags,
}

#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
fn flags_is_empty(f: TextDecorationLineFlags) -> bool {
    f == TextDecorationLineFlags::NONE
}

fn flags_and(a: TextDecorationLineFlags, b: TextDecorationLineFlags) -> TextDecorationLineFlags {
    let mut out = TextDecorationLineFlags::NONE;
    for bit in [
        TextDecorationLineFlags::UNDERLINE,
        TextDecorationLineFlags::OVERLINE,
        TextDecorationLineFlags::LINE_THROUGH,
    ] {
        if a.contains(bit) && b.contains(bit) {
            out = out.union(bit);
        }
    }
    out
}

fn flags_sub(a: TextDecorationLineFlags, b: TextDecorationLineFlags) -> TextDecorationLineFlags {
    let mut out = TextDecorationLineFlags::NONE;
    for bit in [
        TextDecorationLineFlags::UNDERLINE,
        TextDecorationLineFlags::OVERLINE,
        TextDecorationLineFlags::LINE_THROUGH,
    ] {
        if a.contains(bit) && !b.contains(bit) {
            out = out.union(bit);
        }
    }
    out
}

impl SelectionDecorationPlan {
    pub(crate) const EMPTY: Self = Self {
        own_cutout_flags: TextDecorationLineFlags::NONE,
        propagated_cutout_flags: TextDecorationLineFlags::NONE,
        draw_flags: TextDecorationLineFlags::NONE,
        recolor_base_flags: TextDecorationLineFlags::NONE,
        restyle_propagated_flags: TextDecorationLineFlags::NONE,
    };

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn is_empty(&self) -> bool {
        flags_is_empty(self.own_cutout_flags)
            && flags_is_empty(self.propagated_cutout_flags)
            && flags_is_empty(self.draw_flags)
            && flags_is_empty(self.recolor_base_flags)
            && flags_is_empty(self.restyle_propagated_flags)
    }
}

/// 将 `DecorationKind` 映射为对应的 `TextDecorationLineFlags` 标志位。
pub(crate) const fn decoration_kind_flag(kind: DecorationKind) -> TextDecorationLineFlags {
    match kind {
        DecorationKind::Underline => TextDecorationLineFlags::UNDERLINE,
        DecorationKind::Overline => TextDecorationLineFlags::OVERLINE,
        DecorationKind::Strikethrough => TextDecorationLineFlags::LINE_THROUGH,
        _ => TextDecorationLineFlags::NONE,
    }
}

/// 汇总已物化祖先传播装饰的活跃线型位掩码。
pub(crate) fn propagated_decoration_flags(
    propagated: &[PropagatedDecorationDraw],
) -> TextDecorationLineFlags {
    let mut out = TextDecorationLineFlags::NONE;
    for draw in propagated {
        out = out.union(decoration_kind_flag(draw.kind));
    }
    out
}

/// 单源计算 `::selection` 装饰线扣减与重绘计划。
///
/// 遵循 CSS Text Decoration 3：
/// - `::selection { text-decoration-line: none }`（含 `text-decoration: none` 简写）既不新增也不抑制自身与祖先传播装饰；
///   若同时覆盖 `color` 且自身基线装饰跟随 `currentColor`，则按自身原样式/粗细/偏移仅重染色，避免简写重置 `solid`/`auto` 覆写基线波浪/粗细；
/// - `::selection { text-decoration-line: overline }` 仅绘制并扣减 `overline`，保持基线与祖先 `underline` 完整可见；
/// - `::selection` 仅覆写颜色/样式/粗细/偏移而未声明 `text-decoration-line` 时，对自身与祖先传播装饰均在选区切片内按选区覆写重绘（祖先未覆写维度沿用各自默认值）。
pub(crate) fn resolve_selection_decoration_plan(
    base_flags: TextDecorationLineFlags,
    propagated_flags: TextDecorationLineFlags,
    primary_dec_tracks_cc: bool,
    sel: &SelectionVisual,
) -> SelectionDecorationPlan {
    let recolor_all = sel.color.is_some() && primary_dec_tracks_cc;
    match sel.text_decoration_line {
        Some(flags) if flags == TextDecorationLineFlags::NONE => {
            if recolor_all && base_flags != TextDecorationLineFlags::NONE {
                SelectionDecorationPlan {
                    own_cutout_flags: base_flags,
                    propagated_cutout_flags: TextDecorationLineFlags::NONE,
                    draw_flags: TextDecorationLineFlags::NONE,
                    recolor_base_flags: base_flags,
                    restyle_propagated_flags: TextDecorationLineFlags::NONE,
                }
            } else {
                SelectionDecorationPlan::EMPTY
            }
        }
        Some(flags) => {
            let recolor_base_flags = if recolor_all {
                flags_sub(base_flags, flags)
            } else {
                TextDecorationLineFlags::NONE
            };
            SelectionDecorationPlan {
                own_cutout_flags: flags_and(base_flags, flags).union(recolor_base_flags),
                propagated_cutout_flags: flags_and(propagated_flags, flags),
                draw_flags: flags,
                recolor_base_flags,
                restyle_propagated_flags: TextDecorationLineFlags::NONE,
            }
        }
        None => {
            let non_line = sel.has_non_line_decoration_override();
            let own_draw =
                if (non_line || recolor_all) && base_flags != TextDecorationLineFlags::NONE {
                    base_flags
                } else {
                    TextDecorationLineFlags::NONE
                };
            let restyle_prop = if non_line && propagated_flags != TextDecorationLineFlags::NONE {
                propagated_flags
            } else {
                TextDecorationLineFlags::NONE
            };
            SelectionDecorationPlan {
                own_cutout_flags: own_draw,
                propagated_cutout_flags: restyle_prop,
                draw_flags: own_draw,
                recolor_base_flags: TextDecorationLineFlags::NONE,
                restyle_propagated_flags: restyle_prop,
            }
        }
    }
}

/// 从声明元素构造供其流内后代继承绘制的装饰规格（不受祖先自身 `visibility: hidden` 阻断，
/// 让 `visibility: visible` 后代仍接收祖先装饰）；无活跃装饰线或粗细为 0 时返回 `None`。
pub(super) fn spec_for_element(
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    disabled: bool,
    button_pressed: bool,
    shaper: &mut TextShaper,
) -> Option<PropagatedDecorationSpec> {
    let flags = effective_decoration_flags(resolved.text_decoration(), visuals, None);
    if flags == TextDecorationLineFlags::NONE {
        return None;
    }
    let declaring_font_size = resolved.font_size();
    let thickness_spec = visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
        v.text_decoration_thickness
    });
    let font_ul = if matches!(thickness_spec, TextDecorationThicknessVal::FromFont) {
        shaper.font_underline_thickness(resolved.text)
    } else {
        0.0
    };
    let thickness_px = resolve_decoration_thickness(thickness_spec, declaring_font_size, font_ul);
    if !thickness_px.is_finite() || thickness_px <= 0.0 {
        return None;
    }
    let underline_offset_spec =
        visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset);
    let underline_offset_px =
        resolve_underline_offset_px(underline_offset_spec, declaring_font_size);
    let override_color = visuals.map_or(DynamicColorOverride::Inherit, |v| {
        v.text_decoration_color.clone()
    });
    Some(PropagatedDecorationSpec {
        flags,
        color: PropagatedDecorationColor {
            ancestor_text_color: resolved.text_color(),
            ancestor_disabled: disabled,
            ancestor_button_pressed: button_pressed,
            override_color,
        },
        style: visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style),
        thickness_px,
        underline_offset_px,
    })
}

/// 将祖先传播装饰规格按后代已整形文本行几何物化为逐行绘制记录。
pub(super) fn materialize_propagated_decorations(
    specs: &[PropagatedDecorationSpec],
    style_font_size: f32,
    shaped: &ShapedText,
    origin: Point,
) -> Vec<PropagatedDecorationDraw> {
    if specs.is_empty() {
        return Vec::new();
    }
    let lines = line_geometry(shaped.layout(), origin);
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(specs.len() * lines.len());
    for spec in specs {
        let thickness = spec.thickness_px;
        if !thickness.is_finite() || thickness <= 0.0 {
            continue;
        }
        let underline_offset = spec.underline_offset_px;
        for line in &lines {
            let width = line.right - line.left;
            if spec.flags.contains(TextDecorationLineFlags::UNDERLINE) {
                out.push(PropagatedDecorationDraw {
                    kind: DecorationKind::Underline,
                    rect: Rect::new(
                        line.left,
                        line.baseline + underline_offset,
                        width,
                        thickness,
                    ),
                    color: spec.color.clone(),
                    style: spec.style,
                    underline_offset,
                    font_size: style_font_size,
                });
            }
            if spec.flags.contains(TextDecorationLineFlags::OVERLINE) {
                out.push(PropagatedDecorationDraw {
                    kind: DecorationKind::Overline,
                    rect: Rect::new(
                        line.left,
                        line.baseline - style_font_size * 0.85,
                        width,
                        thickness,
                    ),
                    color: spec.color.clone(),
                    style: spec.style,
                    underline_offset,
                    font_size: style_font_size,
                });
            }
            if spec.flags.contains(TextDecorationLineFlags::LINE_THROUGH) {
                out.push(PropagatedDecorationDraw {
                    kind: DecorationKind::Strikethrough,
                    rect: Rect::new(
                        line.left,
                        line.baseline - style_font_size * 0.3,
                        width,
                        thickness,
                    ),
                    color: spec.color.clone(),
                    style: spec.style,
                    underline_offset,
                    font_size: style_font_size,
                });
            }
        }
    }
    out
}

fn conservative_pre_shaping_thickness(spec: TextDecorationThicknessVal, font_size: f32) -> f32 {
    match spec {
        TextDecorationThicknessVal::Auto => (font_size * 0.08).max(1.0),
        // 预整形阶段尚未获知字体下划线度量，取保守上界 `0.20em` 避免粗体展示字体被提前裁切。
        TextDecorationThicknessVal::FromFont => (font_size * 0.20).max(1.0),
        TextDecorationThicknessVal::Value(lp) => lp.resolve_px(font_size).max(0.0),
    }
}

#[allow(clippy::too_many_arguments)]
fn include_pre_shaping_decoration_pad(
    rect: Rect,
    flags: TextDecorationLineFlags,
    fs: f32,
    line_height: f32,
    t_px: f32,
    u_off: f32,
    dec_style: TextDecorationStyleVal,
    clipped_x: bool,
    include: &mut impl FnMut(Rect),
) {
    if flags == TextDecorationLineFlags::NONE || !t_px.is_finite() || t_px <= 0.0 {
        return;
    }
    let m = decoration_paint_margins(dec_style, f64::from(t_px));
    let pad_x = if clipped_x { 0.0 } else { m.pad_x as f32 };
    let m_top = m.pad_top as f32;
    let m_bot = m.pad_bottom as f32;
    let short_line_extra = (fs - rect.height).max(0.0) + fs * (1.0 - line_height.max(0.0)).max(0.0);
    let mut pad_top = 0.0_f32;
    let mut pad_bottom = 0.0_f32;
    if flags.contains(TextDecorationLineFlags::UNDERLINE) {
        pad_top = pad_top.max(short_line_extra + (-u_off).max(0.0) + m_top);
        pad_bottom = pad_bottom.max(short_line_extra + u_off.max(0.0) + t_px + m_bot);
    }
    if flags.contains(TextDecorationLineFlags::OVERLINE) {
        pad_top = pad_top.max(short_line_extra + fs * 0.85 + m_top);
        pad_bottom = pad_bottom.max(short_line_extra + t_px + m_bot);
    }
    if flags.contains(TextDecorationLineFlags::LINE_THROUGH) {
        pad_top = pad_top.max(short_line_extra + fs * 0.3 + m_top);
        pad_bottom = pad_bottom.max(short_line_extra + t_px + m_bot);
    }
    if pad_x > 0.0 || pad_top > 0.0 || pad_bottom > 0.0 {
        include(Rect::new(
            rect.x - pad_x,
            rect.y - pad_top,
            rect.width + pad_x * 2.0,
            rect.height + pad_top + pad_bottom,
        ));
    }
}

/// 预整形剔除阶段统一按自身装饰、祖先传播装饰与 `::selection`（含组合覆写祖先传播装饰）
/// 外扩文本可见盒，保证与 `paint_bounds` 及绘制阶段共用同一装饰几何与计划模型。
pub(super) fn include_all_pre_shaping_decoration_pads(
    rect: Rect,
    style: TextStyle,
    visuals: Option<&PaintVisuals>,
    propagated: &[PropagatedDecorationSpec],
    is_placeholder_text: bool,
    include: &mut impl FnMut(Rect),
) {
    let ph = is_placeholder_text
        .then(|| visuals.and_then(|v| v.placeholder_visual.as_ref()))
        .flatten();
    let own_flags = effective_decoration_flags(
        style.decoration,
        visuals,
        ph.and_then(|p| p.text_decoration_line),
    );
    let own_off_spec = ph.and_then(|p| p.text_underline_offset).unwrap_or_else(|| {
        visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
    });
    let own_thick_spec = ph
        .and_then(|p| p.text_decoration_thickness)
        .unwrap_or_else(|| {
            visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                v.text_decoration_thickness
            })
        });
    let own_style = ph.and_then(|p| p.text_decoration_style).unwrap_or_else(|| {
        visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style)
    });

    // 1. 元素自身（或占位符）有效装饰。
    include_pre_shaping_decoration_pad(
        rect,
        own_flags,
        style.size,
        style.line_height,
        conservative_pre_shaping_thickness(own_thick_spec, style.size),
        resolve_underline_offset_px(own_off_spec, style.size),
        own_style,
        false,
        include,
    );

    // 2. 祖先传播装饰。
    let mut prop_flags = TextDecorationLineFlags::NONE;
    for spec in propagated {
        prop_flags = prop_flags.union(spec.flags);
        include_pre_shaping_decoration_pad(
            rect,
            spec.flags,
            style.size,
            style.line_height,
            spec.thickness_px,
            spec.underline_offset_px,
            spec.style,
            false,
            include,
        );
    }

    // 3. `::selection` 新增/覆写自身装饰及组合覆写祖先传播装饰。
    if !is_placeholder_text && let Some(sel) = visuals.and_then(|v| v.selection_visual.as_ref()) {
        let primary_dec_tracks_cc = visuals
            .is_none_or(|v| !matches!(v.text_decoration_color, DynamicColorOverride::Literal(_)));
        let plan =
            resolve_selection_decoration_plan(own_flags, prop_flags, primary_dec_tracks_cc, sel);
        if plan.draw_flags != TextDecorationLineFlags::NONE {
            let sel_off = sel.text_underline_offset.unwrap_or_else(|| {
                visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
            });
            let sel_thick = sel.text_decoration_thickness.unwrap_or_else(|| {
                visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                    v.text_decoration_thickness
                })
            });
            let sel_style = sel.text_decoration_style.unwrap_or_else(|| {
                visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style)
            });
            include_pre_shaping_decoration_pad(
                rect,
                plan.draw_flags,
                style.size,
                style.line_height,
                conservative_pre_shaping_thickness(sel_thick, style.size),
                resolve_underline_offset_px(sel_off, style.size),
                sel_style,
                true,
                include,
            );
        }
        if plan.restyle_propagated_flags != TextDecorationLineFlags::NONE {
            for spec in propagated {
                let eff_flags = flags_and(spec.flags, plan.restyle_propagated_flags);
                if eff_flags == TextDecorationLineFlags::NONE {
                    continue;
                }
                let eff_t = sel
                    .text_decoration_thickness
                    .map_or(spec.thickness_px, |ts| {
                        conservative_pre_shaping_thickness(ts, style.size)
                    });
                let eff_off = sel
                    .text_underline_offset
                    .map_or(spec.underline_offset_px, |os| {
                        resolve_underline_offset_px(os, style.size)
                    });
                let eff_style = sel.text_decoration_style.unwrap_or(spec.style);
                include_pre_shaping_decoration_pad(
                    rect,
                    eff_flags,
                    style.size,
                    style.line_height,
                    eff_t,
                    eff_off,
                    eff_style,
                    true,
                    include,
                );
            }
        }
    }
}

/// 将 `::selection` 新增/覆写/重染色装饰线的保守绘制边界并入元素 `paint_bounds`（对 `none` 零外扩）。
pub(super) fn include_selection_decoration_bounds(
    runs: &[TextRun],
    decorations: &[(DecorationKind, Rect)],
    propagated: &[PropagatedDecorationDraw],
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
    sel: &SelectionVisual,
    include: &mut impl FnMut(Rect),
) {
    let base_flags = effective_decoration_flags(resolved.text_decoration(), visuals, None);
    let prop_flags = propagated_decoration_flags(propagated);
    let primary_dec_tracks_cc = visuals
        .is_none_or(|v| !matches!(v.text_decoration_color, DynamicColorOverride::Literal(_)));
    let plan =
        resolve_selection_decoration_plan(base_flags, prop_flags, primary_dec_tracks_cc, sel);
    if plan.draw_flags == TextDecorationLineFlags::NONE
        && plan.recolor_base_flags == TextDecorationLineFlags::NONE
        && plan.restyle_propagated_flags == TextDecorationLineFlags::NONE
    {
        return;
    }
    let sel_rects: Vec<Rect> = decorations
        .iter()
        .filter_map(|(kind, r)| (*kind == DecorationKind::Selection).then_some(*r))
        .collect();
    if sel_rects.is_empty() {
        return;
    }
    let line_index = VisualLineIndex::build(runs);
    let mut sel_line_indices: Vec<Option<usize>> = Vec::with_capacity(sel_rects.len());
    let mut sel_by_line: Vec<Vec<Rect>> = Vec::new();
    if !line_index.lines.is_empty() {
        sel_by_line.resize_with(line_index.lines.len(), Vec::new);
    }
    for &sr in &sel_rects {
        let mid_y = f64::from(sr.y) + f64::from(sr.height) * 0.5;
        let li = line_index.nearest_by_mid_y(mid_y);
        sel_line_indices.push(li);
        if let Some(i) = li {
            sel_by_line[i].push(sr);
        }
    }

    let base_style = visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style);
    let base_thick_spec = visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
        v.text_decoration_thickness
    });
    let base_off_spec = visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset);

    let mut include_sel_flags = |flags: TextDecorationLineFlags,
                                 line_style: TextDecorationStyleVal,
                                 thick_spec: TextDecorationThicknessVal,
                                 off_spec: LengthPercentageOrAuto| {
        if flags == TextDecorationLineFlags::NONE {
            return;
        }
        for (&sr, &li) in sel_rects.iter().zip(&sel_line_indices) {
            let (baseline, font_size, font_ul) = resolve_selection_line_metrics(
                &line_index,
                li,
                f64::from(sr.bottom()),
                resolved.font_size(),
            );
            let thick = f64::from(resolve_decoration_thickness(thick_spec, font_size, font_ul));
            if !thick.is_finite() || thick <= 0.0 {
                continue;
            }
            let u_off = f64::from(resolve_underline_offset_px(off_spec, font_size));
            let fs64 = f64::from(font_size);
            let x0 = f64::from(sr.x);
            let x1 = f64::from(sr.right());
            for (flag, y0) in [
                (TextDecorationLineFlags::UNDERLINE, baseline + u_off),
                (TextDecorationLineFlags::OVERLINE, baseline - fs64 * 0.85),
                (TextDecorationLineFlags::LINE_THROUGH, baseline - fs64 * 0.3),
            ] {
                if flags.contains(flag) {
                    include(decoration_extent_f64(x0, y0, x1, thick, line_style, true));
                }
            }
        }
    };

    include_sel_flags(
        plan.recolor_base_flags,
        base_style,
        base_thick_spec,
        base_off_spec,
    );
    include_sel_flags(
        plan.draw_flags,
        sel.text_decoration_style.unwrap_or(base_style),
        sel.text_decoration_thickness.unwrap_or(base_thick_spec),
        sel.text_underline_offset.unwrap_or(base_off_spec),
    );

    if plan.restyle_propagated_flags != TextDecorationLineFlags::NONE {
        for draw in propagated {
            if !plan
                .restyle_propagated_flags
                .contains(decoration_kind_flag(draw.kind))
            {
                continue;
            }
            let Some((line_idx, y0, thick, line_style)) =
                resolve_restyled_propagated_line(draw, &line_index, sel)
            else {
                continue;
            };
            let matching: &[Rect] = match line_idx {
                Some(idx) => &sel_by_line[idx],
                None => &sel_rects,
            };
            let dx0 = f64::from(draw.rect.x);
            let dx1 = f64::from(draw.rect.right());
            for sr in matching {
                let x0 = f64::from(sr.x).max(dx0);
                let x1 = f64::from(sr.right()).min(dx1);
                if x1 > x0 {
                    include(decoration_extent_f64(x0, y0, x1, thick, line_style, true));
                }
            }
        }
    }
}

/// 收集 `<text-input>` 的选区、IME preedit 下划线与焦点 caret 几何。
///
/// 显式区分两份光标几何：
/// - `logical_caret`：任意聚焦输入在当前活动端的几何，写入 `Scene::decorations` 供滚动显露、
///   IME 候选窗锚定与 UIA `TextPattern` 查询（含选区拖动与只读态）；
/// - `paint_caret`：真正渲染到屏幕的闪烁竖线，仅当「聚焦 ∧ 窗口激活 ∧ 非禁用 ∧ 非只读 ∧ 非组合 ∧ 选区为空」
///   时产出，应用系统宽度并在未溢出的内容盒右缘内夹取，杜绝行尾裁剪与选区叠画。
#[allow(clippy::too_many_arguments)]
pub(super) fn add_edit_decorations(
    element: &SnapshotElement,
    preedit: Option<CharRange>,
    placeholder: bool,
    shaped: &ShapedText,
    origin: Point,
    content_rect: Rect,
    focused: bool,
    window_active: bool,
    disabled: bool,
    read_only: bool,
    caret_width: f32,
    out: &mut Vec<(DecorationKind, Rect)>,
    logical_caret: &mut Option<Rect>,
    paint_caret: &mut Option<Rect>,
    paint_caret_clamp_x: &mut Option<(f32, f32)>,
) {
    let width = if caret_width.is_finite() {
        caret_width.clamp(1.0, 20.0)
    } else {
        1.0
    };
    let build_visual_caret = |raw: Rect| -> (Rect, Option<(f32, f32)>) {
        let mut x = raw.x;
        let mut clamp_x = None;
        // 仅当光标位于内容盒水平范围内（而非已滚出视口等待显露）时向内夹取，
        // 同时将内容盒边界传递给物理像素吸附，防止分数 DPI 取整越界或被自身 overflow 吃掉 1px。
        if content_rect.width >= width
            && x >= content_rect.x - 0.5
            && x <= content_rect.right() + 0.5
        {
            clamp_x = Some((content_rect.x, content_rect.right()));
            if x + width > content_rect.right() {
                x = (content_rect.right() - width).max(content_rect.x);
            }
        }
        (Rect::new(x, raw.y, width, raw.height), clamp_x)
    };

    // 占位符没有 selection、组合或可编辑位置：caret 只可能停在值 0。
    if placeholder {
        if focused {
            let raw = shaped.caret(origin, 0);
            *logical_caret = Some(raw);
            if window_active && !disabled && !read_only {
                let (rect, clamp_x) = build_visual_caret(raw);
                *paint_caret = Some(rect);
                *paint_caret_clamp_x = clamp_x;
            }
        }
        return;
    }
    let Some(edit) = element.edit() else {
        return;
    };
    let non_empty_selection = edit.non_empty_selection();
    let has_selection = non_empty_selection.is_some();
    if let Some(selection) = non_empty_selection {
        for rect in shaped.selection(origin, CharRange::new(selection.0, selection.1)) {
            out.push((DecorationKind::Selection, rect));
        }
    }
    if let Some(preedit) = preedit {
        for rect in shaped.selection(origin, preedit) {
            out.push((
                DecorationKind::PreeditUnderline,
                Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            ));
        }
    }
    if focused {
        let raw = shaped.caret(origin, edit.caret());
        *logical_caret = Some(raw);
        if window_active && !disabled && !read_only && preedit.is_none() && !has_selection {
            let (rect, clamp_x) = build_visual_caret(raw);
            *paint_caret = Some(rect);
            *paint_caret_clamp_x = clamp_x;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::style_interp::expand_for_text_overflow_effects;
    use zenui_style::cascade::{FixedPx, LengthPercentage};

    fn lp_px(px: f32) -> LengthPercentage {
        LengthPercentage::Px(FixedPx::from_f64_px(f64::from(px)))
    }

    fn tuffy_font() -> parley::FontData {
        parley::FontData::new(
            parley::fontique::Blob::new(std::sync::Arc::new(zenui_test_support::TUFFY)),
            0,
        )
    }

    #[test]
    fn pre_shaping_decoration_pads_are_strict_superset_and_avoid_spurious_expansion() {
        let base_rect = Rect::new(40.0, 100.0, 200.0, 20.0);
        let style = TextStyle {
            size: 16.0,
            line_height: 1.25,
            ..ResolvedStyle::initial().text
        };

        // 1. 无活跃装饰线时，即使残留 `text-underline-offset` 也不触发无效外扩；
        //    `::selection { text-decoration-line: none }` 也不触发额外外扩。
        let stray_vis = PaintVisuals {
            text_underline_offset: LengthPercentageOrAuto::Value(lp_px(40.0)),
            text_decoration_thickness: TextDecorationThicknessVal::Value(lp_px(12.0)),
            text_decoration_style: TextDecorationStyleVal::Wavy,
            selection_visual: Some(SelectionVisual {
                background_color: None,
                color: None,
                text_shadows_explicit: false,
                text_shadows: None,
                text_decoration_line: Some(TextDecorationLineFlags::NONE),
                text_decoration_color: DynamicColorOverride::Inherit,
                text_decoration_style: Some(TextDecorationStyleVal::Wavy),
                text_decoration_thickness: Some(TextDecorationThicknessVal::Value(lp_px(24.0))),
                text_underline_offset: Some(LengthPercentageOrAuto::Value(lp_px(50.0))),
            }),
            ..Default::default()
        };
        let expanded_none =
            expand_for_text_overflow_effects(base_rect, Some(&stray_vis), &[], style, false);
        assert_eq!(expanded_none, base_rect);

        // 2. 全量枚举 5 种装饰样式 × 粗细 × 偏移 × 3 类线型（含亚像素 wavy、auto dotted 圆帽与紧凑行高），
        //    验证预整形外扩矩形严格包络整形后的装饰线绘制包围盒。
        let styles = [
            TextDecorationStyleVal::Solid,
            TextDecorationStyleVal::Double,
            TextDecorationStyleVal::Dotted,
            TextDecorationStyleVal::Dashed,
            TextDecorationStyleVal::Wavy,
        ];
        let thicknesses = [
            TextDecorationThicknessVal::Auto,
            TextDecorationThicknessVal::FromFont,
            TextDecorationThicknessVal::Value(lp_px(0.2)),
            TextDecorationThicknessVal::Value(lp_px(1.0)),
            TextDecorationThicknessVal::Value(lp_px(12.0)),
        ];
        let offsets = [
            LengthPercentageOrAuto::Auto,
            LengthPercentageOrAuto::Value(lp_px(-20.0)),
            LengthPercentageOrAuto::Value(lp_px(20.0)),
        ];
        let flag_sets = [
            TextDecorationLineFlags::UNDERLINE,
            TextDecorationLineFlags::OVERLINE,
            TextDecorationLineFlags::LINE_THROUGH,
        ];
        for &lh in &[1.25_f32, 0.5_f32] {
            let cur_rect = Rect::new(40.0, 100.0, 200.0, (16.0 * lh).max(8.0));
            let cur_style = TextStyle {
                size: 16.0,
                line_height: lh,
                ..ResolvedStyle::initial().text
            };
            let baseline = cur_rect.y + cur_style.size * 0.8;
            for &dec_style in &styles {
                for &thick_spec in &thicknesses {
                    for &off_spec in &offsets {
                        for &flags in &flag_sets {
                            let vis = PaintVisuals {
                                text_decoration_line: Some(flags),
                                text_decoration_style: dec_style,
                                text_decoration_thickness: thick_spec,
                                text_underline_offset: off_spec,
                                ..Default::default()
                            };
                            let pre = expand_for_text_overflow_effects(
                                cur_rect,
                                Some(&vis),
                                &[],
                                cur_style,
                                false,
                            );
                            let font_ul = cur_style.size * 0.15;
                            let t =
                                resolve_decoration_thickness(thick_spec, cur_style.size, font_ul);
                            let u_off = resolve_underline_offset_px(off_spec, cur_style.size);
                            let y0 = if flags.contains(TextDecorationLineFlags::UNDERLINE) {
                                baseline + u_off
                            } else if flags.contains(TextDecorationLineFlags::OVERLINE) {
                                baseline - cur_style.size * 0.85
                            } else {
                                baseline - cur_style.size * 0.3
                            };
                            let post = decoration_paint_extent(
                                Rect::new(cur_rect.x, y0, cur_rect.width, t),
                                dec_style,
                            );
                            assert!(
                                pre.x <= post.x + 1e-4
                                    && pre.y <= post.y + 1e-4
                                    && pre.right() >= post.right() - 1e-4
                                    && pre.bottom() >= post.bottom() - 1e-4,
                                "pre-shaping rect {pre:?} must cover post extent {post:?} for style={dec_style:?} thick={thick_spec:?} off={off_spec:?} flags={flags:?} lh={lh}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn selection_bounds_f64_precision_empty_runs_recolor_and_unselected_line_tightness() {
        let font = tuffy_font();

        // 1. 大基线坐标下 `resolve_restyled_propagated_line` 与 `include_selection_decoration_bounds` 保持 `f64` 一致。
        let large_base = 16_777_216.25_f64;
        let run_large = TextRun::new(
            font.clone(),
            16.0,
            Vec::new(),
            large_base as f32,
            Vec::new(),
            0.0,
            0.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let idx = VisualLineIndex::build(&[run_large]);
        let (b_m, fs_m, ul_m) = resolve_selection_line_metrics(&idx, Some(0), 0.0, 16.0);
        assert_eq!(b_m, f64::from(large_base as f32));
        assert_eq!(fs_m, 16.0);
        assert_eq!(ul_m, 0.0);

        // 2. 空 `runs` 时 `paint_bounds` 与绘制阶段回退度量完全一致，按 `resolved.font_size()` 推导而非 `sel_rect.height`。
        let empty_idx = VisualLineIndex::build(&[]);
        let (fb_b, fb_fs, fb_ul) = resolve_selection_line_metrics(&empty_idx, None, 60.0, 20.0);
        assert!((fb_b - 56.0).abs() < 1e-9 && (fb_fs - 20.0).abs() < 1e-6 && fb_ul == 0.0);

        // 3. 仅声明 `::selection { color: ... }` 的 `recolor_base_flags` 路径对超出行宽的选区矩形仍纳入 `paint_bounds`。
        let run_l1 = TextRun::new(
            font.clone(),
            16.0,
            Vec::new(),
            24.0,
            Vec::new(),
            0.0,
            0.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let run_l2 = TextRun::new(
            font,
            16.0,
            Vec::new(),
            64.0,
            Vec::new(),
            0.0,
            0.0,
            zenui_style::cascade::FontSmoothingVal::Auto,
        );
        let recolor_vis = PaintVisuals {
            text_decoration_line: Some(TextDecorationLineFlags::UNDERLINE),
            text_underline_offset: LengthPercentageOrAuto::Value(lp_px(10.0)),
            text_decoration_thickness: TextDecorationThicknessVal::Value(lp_px(4.0)),
            selection_visual: Some(SelectionVisual {
                background_color: None,
                color: Some(zenui_style::Color::Literal([255, 0, 0, 255])),
                text_shadows_explicit: false,
                text_shadows: None,
                text_decoration_line: Some(TextDecorationLineFlags::NONE),
                text_decoration_color: DynamicColorOverride::Inherit,
                text_decoration_style: None,
                text_decoration_thickness: None,
                text_underline_offset: None,
            }),
            ..Default::default()
        };
        let wide_sel = Rect::new(0.0, 8.0, 260.0, 20.0);
        let mut max_right = 0.0_f32;
        include_selection_decoration_bounds(
            std::slice::from_ref(&run_l1),
            &[(DecorationKind::Selection, wide_sel)],
            &[],
            ResolvedStyle::initial(),
            Some(&recolor_vis),
            recolor_vis.selection_visual.as_ref().unwrap(),
            &mut |r| max_right = max_right.max(r.right()),
        );
        assert!(
            (max_right - 260.0).abs() < 1e-4,
            "recolor_base_flags must cover full selection slice width 260, got {max_right}"
        );

        // 4. 多行祖先传播下划线仅选中第 1 行时，`restyle_propagated_flags` 绝不膨胀未选中第 2 行的下界。
        let prop_color = PropagatedDecorationColor {
            ancestor_text_color: Some(zenui_style::Color::Literal([255, 0, 0, 255])),
            ancestor_disabled: false,
            ancestor_button_pressed: false,
            override_color: DynamicColorOverride::Inherit,
        };
        let prop_draws = [
            PropagatedDecorationDraw {
                kind: DecorationKind::Underline,
                rect: Rect::new(0.0, 26.0, 120.0, 2.0),
                color: prop_color.clone(),
                style: TextDecorationStyleVal::Solid,
                underline_offset: 2.0,
                font_size: 16.0,
            },
            PropagatedDecorationDraw {
                kind: DecorationKind::Underline,
                rect: Rect::new(0.0, 66.0, 120.0, 2.0),
                color: prop_color,
                style: TextDecorationStyleVal::Solid,
                underline_offset: 2.0,
                font_size: 16.0,
            },
        ];
        let restyle_sel = SelectionVisual {
            background_color: None,
            color: None,
            text_shadows_explicit: false,
            text_shadows: None,
            text_decoration_line: None,
            text_decoration_color: DynamicColorOverride::Inherit,
            text_decoration_style: None,
            text_decoration_thickness: Some(TextDecorationThicknessVal::Value(lp_px(6.0))),
            text_underline_offset: Some(LengthPercentageOrAuto::Value(lp_px(40.0))),
        };
        let mut restyle_bottom = 0.0_f32;
        include_selection_decoration_bounds(
            &[run_l1, run_l2],
            &[(DecorationKind::Selection, Rect::new(10.0, 8.0, 80.0, 20.0))],
            &prop_draws,
            ResolvedStyle::initial(),
            None,
            &restyle_sel,
            &mut |r| restyle_bottom = restyle_bottom.max(r.bottom()),
        );
        // 第 1 行 baseline(24) + offset(40) + thickness(6) = 70.0；若误膨胀第 2 行则会达 64+40+6=110.0。
        assert!(
            (restyle_bottom - 70.0).abs() < 1e-4,
            "unselected line 2 must not be expanded by line 1 selection restyle, got bottom={restyle_bottom}"
        );
    }
}
