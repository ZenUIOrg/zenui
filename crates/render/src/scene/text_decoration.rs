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

use crate::gpu::RenderPalette;
use crate::layout::geometry::{Point, Rect};
use crate::text::{CharRange, ShapedText, TextShaper, line_geometry};

use super::paint_record::{DecorationKind, TextRun};
use super::paint_visuals::{DynamicColorOverride, PaintVisuals};
use super::pseudo::SelectionVisual;
use super::style::ResolvedStyle;
use super::style_interp::{
    VisualLineIndex, decoration_paint_extent, effective_decoration_flags,
    resolve_decoration_thickness,
};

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
    /// 声明祖先是否显式指定了非 `auto` 的粗细（用于预整形保守外扩）。
    pub(crate) explicit_thickness: bool,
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
    let underline_offset_px = match underline_offset_spec {
        LengthPercentageOrAuto::Auto => (declaring_font_size * 0.1).max(1.0),
        LengthPercentageOrAuto::Value(lp) => lp.resolve_px(declaring_font_size),
    };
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
        explicit_thickness: !matches!(thickness_spec, TextDecorationThicknessVal::Auto),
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

/// 预整形剔除阶段为祖先传播装饰线外扩文本可见盒，防止大偏移/波浪/粗线被提前裁剪。
pub(super) fn include_propagated_overflow_pads(
    rect: Rect,
    specs: &[PropagatedDecorationSpec],
    include: &mut impl FnMut(Rect),
) {
    for spec in specs {
        let t_px = spec.thickness_px;
        if !t_px.is_finite() || t_px <= 0.0 {
            continue;
        }
        let style_pad = match spec.style {
            TextDecorationStyleVal::Double | TextDecorationStyleVal::Wavy => t_px * 3.0,
            _ if spec.explicit_thickness => t_px * 3.0,
            _ => t_px,
        };
        let dec_pad_y = spec.underline_offset_px.abs() + style_pad;
        if dec_pad_y > 0.0 {
            include(Rect::new(
                rect.x - dec_pad_y,
                rect.y - dec_pad_y,
                rect.width + dec_pad_y * 2.0,
                rect.height + dec_pad_y * 2.0,
            ));
        }
    }
}

/// 将 `::selection` 新增/覆写装饰线的保守绘制边界并入元素 `paint_bounds`（对 `none` 零外扩）。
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
        && plan.restyle_propagated_flags == TextDecorationLineFlags::NONE
    {
        return;
    }
    let line_index = VisualLineIndex::build(runs);
    if plan.draw_flags != TextDecorationLineFlags::NONE {
        let sel_style = sel.text_decoration_style.unwrap_or_else(|| {
            visuals.map_or(TextDecorationStyleVal::Solid, |v| v.text_decoration_style)
        });
        let sel_thickness_spec = sel.text_decoration_thickness.unwrap_or_else(|| {
            visuals.map_or(TextDecorationThicknessVal::Auto, |v| {
                v.text_decoration_thickness
            })
        });
        let sel_offset_spec = sel.text_underline_offset.unwrap_or_else(|| {
            visuals.map_or(LengthPercentageOrAuto::Auto, |v| v.text_underline_offset)
        });
        for (kind, sel_rect) in decorations {
            if *kind != DecorationKind::Selection {
                continue;
            }
            let mid_y = f64::from(sel_rect.y + sel_rect.height * 0.5);
            let (baseline, font_size, font_ul) = line_index
                .nearest_by_mid_y(mid_y)
                .and_then(|i| line_index.lines.get(i))
                .map_or(
                    (
                        sel_rect.bottom() - sel_rect.height * 0.2,
                        sel_rect.height.max(1.0),
                        0.0,
                    ),
                    |l| (l.baseline as f32, l.font_size, l.font_underline_thickness),
                );
            let thickness = resolve_decoration_thickness(sel_thickness_spec, font_size, font_ul);
            if !thickness.is_finite() || thickness <= 0.0 {
                continue;
            }
            let underline_offset = match sel_offset_spec {
                LengthPercentageOrAuto::Auto => (font_size * 0.1).max(1.0),
                LengthPercentageOrAuto::Value(lp) => lp.resolve_px(font_size),
            };
            if plan.draw_flags.contains(TextDecorationLineFlags::UNDERLINE) {
                include(decoration_paint_extent(
                    Rect::new(
                        sel_rect.x,
                        baseline + underline_offset,
                        sel_rect.width,
                        thickness,
                    ),
                    sel_style,
                ));
            }
            if plan.draw_flags.contains(TextDecorationLineFlags::OVERLINE) {
                include(decoration_paint_extent(
                    Rect::new(
                        sel_rect.x,
                        baseline - font_size * 0.85,
                        sel_rect.width,
                        thickness,
                    ),
                    sel_style,
                ));
            }
            if plan
                .draw_flags
                .contains(TextDecorationLineFlags::LINE_THROUGH)
            {
                include(decoration_paint_extent(
                    Rect::new(
                        sel_rect.x,
                        baseline - font_size * 0.3,
                        sel_rect.width,
                        thickness,
                    ),
                    sel_style,
                ));
            }
        }
    }
    if plan.restyle_propagated_flags != TextDecorationLineFlags::NONE {
        for draw in propagated {
            if !plan
                .restyle_propagated_flags
                .contains(decoration_kind_flag(draw.kind))
            {
                continue;
            }
            let est_base = match draw.kind {
                DecorationKind::Underline => {
                    f64::from(draw.rect.y) - f64::from(draw.underline_offset)
                }
                DecorationKind::Overline => {
                    f64::from(draw.rect.y) + f64::from(draw.font_size) * 0.85
                }
                _ => f64::from(draw.rect.y) + f64::from(draw.font_size) * 0.3,
            };
            let (baseline, font_size, font_ul) = line_index
                .nearest_by_baseline(est_base)
                .and_then(|i| line_index.lines.get(i))
                .map_or((est_base as f32, draw.font_size, 0.0), |l| {
                    (l.baseline as f32, l.font_size, l.font_underline_thickness)
                });
            let thickness = match sel.text_decoration_thickness {
                Some(spec) => resolve_decoration_thickness(spec, font_size, font_ul),
                None => draw.rect.height,
            };
            if !thickness.is_finite() || thickness <= 0.0 {
                continue;
            }
            let y0 = match draw.kind {
                DecorationKind::Underline => match sel.text_underline_offset {
                    Some(LengthPercentageOrAuto::Auto) => baseline + (font_size * 0.1).max(1.0),
                    Some(LengthPercentageOrAuto::Value(lp)) => baseline + lp.resolve_px(font_size),
                    None => draw.rect.y,
                },
                _ => draw.rect.y,
            };
            let line_style = sel.text_decoration_style.unwrap_or(draw.style);
            include(decoration_paint_extent(
                Rect::new(draw.rect.x, y0, draw.rect.width, thickness),
                line_style,
            ));
        }
    }
}

/// 收集 `<text-input>` 的选区、IME preedit 下划线与焦点 caret 几何。
#[allow(clippy::too_many_arguments)]
pub(super) fn add_edit_decorations(
    element: &SnapshotElement,
    preedit: Option<CharRange>,
    placeholder: bool,
    shaped: &ShapedText,
    origin: Point,
    focused: bool,
    out: &mut Vec<(DecorationKind, Rect)>,
    caret: &mut Option<Rect>,
) {
    // 占位符没有 selection、组合或可编辑位置：caret 只可能停在值 0。
    if placeholder {
        if focused {
            *caret = Some(shaped.caret(origin, 0));
        }
        return;
    }
    let Some(edit) = element.edit() else {
        return;
    };
    if let Some(selection) = edit.selection() {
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
        *caret = Some(shaped.caret(origin, edit.caret()));
    }
}
