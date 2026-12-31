//! 标准 CSS 长手属性求值、[`ComputedStyle`] 写入与规范计算值格式化（布局与绘制分派）。

use std::borrow::Cow;
use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_non_neg_unbounded, eval_css_qty, format_css_number,
    format_css_px,
};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::computed::{
    AlignVal, ClearVal, ComputedStyle, FlexDirectionVal, FlexWrapVal, FloatVal, GridAutoFlowVal,
    GridTracks, Inherited, IsolationVal, LegacyJustifyItems, OverflowVal, OverscrollVal,
    PositionVal, VisibilityVal, ZIndexVal,
};
use super::decl_validate_fn::is_single_string_url_fn;
use super::facts::{Environment, Facts, ResolveError};
use super::property::StandardProperty;
use super::resolve_apply_eval::{
    eval_align_for_prop_cow, eval_aspect_ratio, eval_border_style_opt_text,
    eval_border_width_opt_text, eval_integer, eval_lp_opt_text, eval_lp_or_auto_opt_text,
    eval_size_opt_text,
};
use super::resolve_apply_text_fx::apply_typography_and_effects;
use super::resolve_current_color::{CurrentColorTemplate, compile_current_color_template};
use super::resolve_current_color_compound::{
    CompiledColorSlot, CompiledCompoundKind, CompiledCompoundTemplate,
};
use super::resolve_format::{format_grid_line_value, format_grid_tracks_value};
use super::shorthand::serialize_css_value_raw;
use super::types::{
    ColorRgba, DeferredMathNode, FixedFactor, FixedPx, GapVal, LengthPercentage, MathLengthId,
};

/// 将单个 `<color>` 物理长手求值结果直接写入 [`ComputedStyle`]（供级联与预编译 `currentColor` 继承共用）。
pub(crate) fn write_single_color_property(
    prop: StandardProperty,
    rgba: ColorRgba,
    style: &mut ComputedStyle,
) -> bool {
    use StandardProperty as P;
    match prop {
        P::BackgroundColor => style.paint.background_color = rgba,
        P::BorderTopColor => style.paint.border_color.top = rgba,
        P::BorderRightColor => style.paint.border_color.right = rgba,
        P::BorderBottomColor => style.paint.border_color.bottom = rgba,
        P::BorderLeftColor => style.paint.border_color.left = rgba,
        P::OutlineColor => style.paint.outline_color = rgba,
        P::TextDecorationColor => style.text.text_decoration_color = rgba,
        P::AccentColor => style.paint.accent_color = Some(rgba),
        P::CaretColor => style.paint.caret_color = Some(rgba),
        P::Fill => style.paint.fill = Some(rgba),
        P::Stroke => style.paint.stroke = Some(rgba),
        _ => return false,
    }
    true
}

/// 单条长手属性的应用结果（子分派内部使用）。
pub(crate) struct AppliedOutcome {
    /// 若属性带有主颜色，返回全精度 [`EvaluatedColor`]（供 `forced-colors` 与 `ResolveTrace`）。
    pub(crate) color: Option<EvaluatedColor>,
    /// 该属性的规范计算值字符串（供 `ResolveTrace` 核对）。
    pub(crate) css_text: String,
}

/// 单条长手属性的完整应用结果（附带可选 `currentColor` 符号继承模板）。
pub(crate) struct AppliedLonghand {
    /// 若属性带有主颜色，返回全精度 [`EvaluatedColor`]（供 `forced-colors` 与 `ResolveTrace`）。
    pub(crate) color: Option<EvaluatedColor>,
    /// 该属性的规范计算值字符串（供 `ResolveTrace` 核对）。
    pub(crate) css_text: String,
    /// 若属性在非 `color` 槽位上依赖 `currentColor`，保留冻结长度/`light-dark()` 后的符号模板。
    pub(crate) current_color_template: Option<CurrentColorTemplate>,
}

#[inline]
pub(crate) fn opt_static_text(s: &'static str, need_text: bool) -> String {
    if need_text {
        s.to_owned()
    } else {
        String::new()
    }
}

#[inline]
pub(crate) fn opt_cow_text(s: Cow<'static, str>, need_text: bool) -> String {
    if need_text {
        s.into_owned()
    } else {
        String::new()
    }
}

#[inline]
pub(crate) fn ascii_lower_cow(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(s.to_ascii_lowercase())
    } else {
        Cow::Borrowed(s)
    }
}

/// 将已代换 `var()` 的标准长手值求值并写入 `style`；返回 `Ok(None)` 表示值对该属性语法非法（IACVT）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_standard_longhand(
    prop: StandardProperty,
    value: &CssValue,
    style: &mut ComputedStyle,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    facts: &Facts,
    inherited: &Inherited,
    env: &Environment,
    need_text: bool,
) -> Result<Option<AppliedLonghand>, ResolveError> {
    use StandardProperty as P;
    let mut current_color_template: Option<CurrentColorTemplate> = None;
    let out = match prop {
        // --- 布局与盒模型 ---
        P::Display => {
            let Some((val, css_text)) = super::decl_validate::canonical_display_value(value) else {
                return Ok(None);
            };
            style.layout.display = val;
            style.display_webkit_box =
                matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("-webkit-box"));
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(css_text, need_text),
            }
        }
        P::Position => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "static" => (PositionVal::Static, "static"),
                "relative" => (PositionVal::Relative, "relative"),
                "absolute" => (PositionVal::Absolute, "absolute"),
                "fixed" => (PositionVal::Fixed, "fixed"),
                "sticky" => (PositionVal::Sticky, "sticky"),
                _ => return Ok(None),
            };
            style.layout.position = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::BoxSizing => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let (val, canon) = if s.eq_ignore_ascii_case("content-box") {
                (super::computed::BoxSizingVal::ContentBox, "content-box")
            } else if s.eq_ignore_ascii_case("border-box") {
                (super::computed::BoxSizingVal::BorderBox, "border-box")
            } else {
                return Ok(None);
            };
            style.layout.box_sizing = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::Visibility => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "visible" => (VisibilityVal::Visible, "visible"),
                "hidden" => (VisibilityVal::Hidden, "hidden"),
                "collapse" => (VisibilityVal::Collapse, "collapse"),
                _ => return Ok(None),
            };
            style.layout.visibility = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::Isolation => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let (val, canon) = if s.eq_ignore_ascii_case("auto") {
                (IsolationVal::Auto, "auto")
            } else if s.eq_ignore_ascii_case("isolate") {
                (IsolationVal::Isolate, "isolate")
            } else {
                return Ok(None);
            };
            style.layout.isolation = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::ZIndex => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.layout.z_index = ZIndexVal::Auto;
                AppliedOutcome {
                    color: None,
                    css_text: opt_static_text("auto", need_text),
                }
            } else if let Some(n) = eval_integer(value, calc_ctx) {
                style.layout.z_index = ZIndexVal::Integer(n);
                AppliedOutcome {
                    color: None,
                    css_text: if need_text {
                        n.to_string()
                    } else {
                        String::new()
                    },
                }
            } else {
                return Ok(None);
            }
        }
        P::Order => {
            let Some(n) = eval_integer(value, calc_ctx) else {
                return Ok(None);
            };
            style.layout.order = n;
            AppliedOutcome {
                color: None,
                css_text: if need_text {
                    format_css_number(f64::from(n))
                } else {
                    String::new()
                },
            }
        }
        P::Float => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "none" => (FloatVal::None, "none"),
                "left" => (FloatVal::Left, "left"),
                "right" => (FloatVal::Right, "right"),
                "inline-start" => (FloatVal::InlineStart, "inline-start"),
                "inline-end" => (FloatVal::InlineEnd, "inline-end"),
                _ => return Ok(None),
            };
            style.layout.float = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::Clear => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "none" => (ClearVal::None, "none"),
                "left" => (ClearVal::Left, "left"),
                "right" => (ClearVal::Right, "right"),
                "both" => (ClearVal::Both, "both"),
                "inline-start" => (ClearVal::InlineStart, "inline-start"),
                "inline-end" => (ClearVal::InlineEnd, "inline-end"),
                _ => return Ok(None),
            };
            style.layout.clear = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }

        // --- Padding（非负） ---
        P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => {
            let Some((lp, txt)) = eval_lp_opt_text(value, calc_ctx, true, need_text) else {
                return Ok(None);
            };
            match prop {
                P::PaddingTop => style.layout.padding.top = lp,
                P::PaddingRight => style.layout.padding.right = lp,
                P::PaddingBottom => style.layout.padding.bottom = lp,
                P::PaddingLeft => style.layout.padding.left = lp,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }

        // --- Margin（可负、可 auto） ---
        P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
            let Some((v, txt)) = eval_lp_or_auto_opt_text(value, calc_ctx, false, need_text) else {
                return Ok(None);
            };
            match prop {
                P::MarginTop => style.layout.margin.top = v,
                P::MarginRight => style.layout.margin.right = v,
                P::MarginBottom => style.layout.margin.bottom = v,
                P::MarginLeft => style.layout.margin.left = v,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }

        // --- Insets（可负、可 auto） ---
        P::Top | P::Right | P::Bottom | P::Left => {
            let Some((v, txt)) = eval_lp_or_auto_opt_text(value, calc_ctx, false, need_text) else {
                return Ok(None);
            };
            match prop {
                P::Top => style.layout.insets.top = v,
                P::Right => style.layout.insets.right = v,
                P::Bottom => style.layout.insets.bottom = v,
                P::Left => style.layout.insets.left = v,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }

        // --- Sizing ---
        P::Width | P::Height | P::MinWidth | P::MinHeight | P::FlexBasis => {
            let Some((sz, txt)) = eval_size_opt_text(
                value,
                calc_ctx,
                false,
                prop == P::FlexBasis,
                prop != P::FlexBasis,
                need_text,
            ) else {
                return Ok(None);
            };
            match prop {
                P::Width => style.layout.width = sz,
                P::Height => style.layout.height = sz,
                P::MinWidth => style.layout.min_width = sz,
                P::MinHeight => style.layout.min_height = sz,
                P::FlexBasis => style.layout.flex_basis = sz,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::MaxWidth | P::MaxHeight => {
            let Some((sz, txt)) = eval_size_opt_text(value, calc_ctx, true, false, true, need_text)
            else {
                return Ok(None);
            };
            match prop {
                P::MaxWidth => style.layout.max_width = sz,
                P::MaxHeight => style.layout.max_height = sz,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::AspectRatio => {
            let Some((ar, txt)) = eval_aspect_ratio(value, calc_ctx) else {
                return Ok(None);
            };
            style.layout.aspect_ratio = ar;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Border widths / styles / radii ---
        P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth | P::BorderLeftWidth => {
            let Some((px, txt)) = eval_border_width_opt_text(value, calc_ctx, need_text) else {
                return Ok(None);
            };
            match prop {
                P::BorderTopWidth => style.layout.border_width.top = px,
                P::BorderRightWidth => style.layout.border_width.right = px,
                P::BorderBottomWidth => style.layout.border_width.bottom = px,
                P::BorderLeftWidth => style.layout.border_width.left = px,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
            let Some((st, txt)) = eval_border_style_opt_text(value, false) else {
                return Ok(None);
            };
            match prop {
                P::BorderTopStyle => style.paint.border_style.top = st,
                P::BorderRightStyle => style.paint.border_style.right = st,
                P::BorderBottomStyle => style.paint.border_style.bottom = st,
                P::BorderLeftStyle => style.paint.border_style.left = st,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => {
            let items: &[CssValue] = match value {
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            let (rx, ry, txt) = match items {
                [x] => {
                    let Some((lp, t)) = eval_lp_opt_text(x, calc_ctx, true, need_text) else {
                        return Ok(None);
                    };
                    (lp, lp, opt_cow_text(t, need_text))
                }
                [x, y] => {
                    let Some((lx, tx)) = eval_lp_opt_text(x, calc_ctx, true, need_text) else {
                        return Ok(None);
                    };
                    let Some((ly, ty)) = eval_lp_opt_text(y, calc_ctx, true, need_text) else {
                        return Ok(None);
                    };
                    let txt = if !need_text {
                        String::new()
                    } else if lx == ly {
                        tx.into_owned()
                    } else {
                        format!("{tx} {ty}")
                    };
                    (lx, ly, txt)
                }
                _ => return Ok(None),
            };
            let prev_x = style.paint.border_radius;
            match prop {
                P::BorderTopLeftRadius => style.paint.border_radius.top_left = rx,
                P::BorderTopRightRadius => style.paint.border_radius.top_right = rx,
                P::BorderBottomRightRadius => style.paint.border_radius.bottom_right = rx,
                P::BorderBottomLeftRadius => style.paint.border_radius.bottom_left = rx,
                _ => {}
            }
            if rx != ry || style.paint.border_radius_y.is_some() {
                let mut y_radii = style
                    .paint
                    .border_radius_y
                    .as_deref()
                    .copied()
                    .unwrap_or(prev_x);
                match prop {
                    P::BorderTopLeftRadius => y_radii.top_left = ry,
                    P::BorderTopRightRadius => y_radii.top_right = ry,
                    P::BorderBottomRightRadius => y_radii.bottom_right = ry,
                    P::BorderBottomLeftRadius => y_radii.bottom_left = ry,
                    _ => {}
                }
                style.paint.border_radius_y =
                    (y_radii != style.paint.border_radius).then(|| Box::new(y_radii));
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape => {
            let Some(shape) = super::corner_shape::eval_corner_shape_value(value, calc_ctx) else {
                return Ok(None);
            };
            let mut shapes = style.paint.corner_shapes_or_default();
            match prop {
                P::CornerTopLeftShape => shapes.top_left = shape,
                P::CornerTopRightShape => shapes.top_right = shape,
                P::CornerBottomRightShape => shapes.bottom_right = shape,
                P::CornerBottomLeftShape => shapes.bottom_left = shape,
                _ => {}
            }
            style.paint.corner_shapes = (!shapes.is_all_round()).then(|| Box::new(shapes));
            let css_text = if need_text {
                shape.to_css_string()
            } else {
                String::new()
            };
            AppliedOutcome {
                color: None,
                css_text,
            }
        }

        // --- Flex / Grid / Alignment / Gaps / Overflow ---
        P::FlexDirection => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "row" => (FlexDirectionVal::Row, "row"),
                "row-reverse" => (FlexDirectionVal::RowReverse, "row-reverse"),
                "column" => (FlexDirectionVal::Column, "column"),
                "column-reverse" => (FlexDirectionVal::ColumnReverse, "column-reverse"),
                _ => return Ok(None),
            };
            style.layout.flex_direction = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::FlexWrap => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "nowrap" => (FlexWrapVal::Nowrap, "nowrap"),
                "wrap" => (FlexWrapVal::Wrap, "wrap"),
                "wrap-reverse" => (FlexWrapVal::WrapReverse, "wrap-reverse"),
                _ => return Ok(None),
            };
            style.layout.flex_wrap = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::FlexGrow | P::FlexShrink => {
            let is_calc = matches!(value, CssValue::Calc(_));
            let Some(n) = eval_css_qty(value, calc_ctx)
                .as_ref()
                .and_then(EvalQty::to_number)
            else {
                return Ok(None);
            };
            if !is_calc && (!n.is_finite() || n < 0.0) {
                return Ok(None);
            }
            let clamped = css_clamp_non_neg_unbounded(n);
            let f = FixedFactor::from_f64(clamped);
            if prop == P::FlexGrow {
                style.layout.flex_grow = f;
            } else {
                style.layout.flex_shrink = f;
            }
            AppliedOutcome {
                color: None,
                css_text: if need_text {
                    format_css_number(clamped)
                } else {
                    String::new()
                },
            }
        }
        P::AlignContent
        | P::AlignItems
        | P::AlignSelf
        | P::JustifyContent
        | P::JustifyItems
        | P::JustifySelf => {
            let Some((al, mut txt)) = eval_align_for_prop_cow(prop, value) else {
                return Ok(None);
            };
            match prop {
                P::AlignContent => style.layout.align_content = al,
                P::AlignItems => style.layout.align_items = al,
                P::AlignSelf => style.layout.align_self = al,
                P::JustifyContent => style.layout.justify_content = al,
                P::JustifyItems => {
                    // CSS Box Alignment 3：`justify-items: legacy` 若父级是 `legacy <dir>` 则沿用，否则计算为 `normal`。
                    match txt.as_ref() {
                        "legacy" => {
                            if let Some(leg) = inherited.legacy_justify_items() {
                                style.layout.justify_items = leg.to_align_val();
                                style.set_legacy_justify_items(Some(leg));
                                txt = Cow::Borrowed(leg.as_css_str());
                            } else {
                                style.layout.justify_items = AlignVal::Normal;
                                style.set_legacy_justify_items(None);
                                txt = Cow::Borrowed("normal");
                            }
                        }
                        "legacy left" => {
                            style.layout.justify_items = AlignVal::Left;
                            style.set_legacy_justify_items(Some(LegacyJustifyItems::Left));
                        }
                        "legacy center" => {
                            style.layout.justify_items = AlignVal::Center;
                            style.set_legacy_justify_items(Some(LegacyJustifyItems::Center));
                        }
                        "legacy right" => {
                            style.layout.justify_items = AlignVal::Right;
                            style.set_legacy_justify_items(Some(LegacyJustifyItems::Right));
                        }
                        _ => {
                            style.layout.justify_items = al;
                            style.set_legacy_justify_items(None);
                        }
                    }
                }
                P::JustifySelf => style.layout.justify_self = al,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::RowGap | P::ColumnGap => {
            let (gap, txt) = if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal"))
            {
                (GapVal::Normal, Cow::Borrowed("normal"))
            } else if let Some((lp, raw_txt)) = eval_lp_opt_text(value, calc_ctx, true, need_text) {
                (GapVal::Length(lp), raw_txt)
            } else {
                return Ok(None);
            };
            if prop == P::RowGap {
                style.layout.row_gap = gap;
            } else {
                style.layout.column_gap = gap;
            }
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::OverflowX | P::OverflowY => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (v, canon) = match lower.as_ref() {
                "visible" => (OverflowVal::Visible, "visible"),
                "hidden" => (OverflowVal::Hidden, "hidden"),
                "clip" => (OverflowVal::Clip, "clip"),
                "scroll" => (OverflowVal::Scroll, "scroll"),
                "auto" | "overlay" => (OverflowVal::Auto, "auto"),
                _ => return Ok(None),
            };
            if prop == P::OverflowX {
                style.layout.overflow_x = v;
            } else {
                style.layout.overflow_y = v;
            }
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::OverscrollBehaviorX | P::OverscrollBehaviorY => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (v, canon) = match lower.as_ref() {
                "auto" => (OverscrollVal::Auto, "auto"),
                "contain" => (OverscrollVal::Contain, "contain"),
                "none" => (OverscrollVal::None, "none"),
                _ => return Ok(None),
            };
            if prop == P::OverscrollBehaviorX {
                style.layout.overscroll_x = v;
            } else {
                style.layout.overscroll_y = v;
            }
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::GridAutoFlow => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            let (val, canon) = match txt.as_str() {
                "row" => (GridAutoFlowVal::Row, "row"),
                "column" => (GridAutoFlowVal::Column, "column"),
                "row dense" | "dense row" | "dense" => (GridAutoFlowVal::RowDense, "dense"),
                "column dense" | "dense column" => (GridAutoFlowVal::ColumnDense, "column dense"),
                _ => return Ok(None),
            };
            style.layout.grid_auto_flow = val;
            AppliedOutcome {
                color: None,
                css_text: canon.to_owned(),
            }
        }
        P::GridTemplateAreas => {
            let Some((txt, typed)) = super::shorthand_grid_flex::parse_grid_template_areas(value)
            else {
                return Ok(None);
            };
            let stored = (txt != "none").then(|| Arc::from(txt.as_str()));
            if stored.is_some() || style.grid.is_some() {
                let grid = Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                grid.template_areas = stored;
                grid.template_areas_typed = typed.map(Arc::new);
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::GridTemplateColumns
        | P::GridTemplateRows
        | P::GridAutoColumns
        | P::GridAutoRows
        | P::GridColumnStart
        | P::GridColumnEnd
        | P::GridRowStart
        | P::GridRowEnd => {
            let txt = if matches!(
                prop,
                P::GridColumnStart | P::GridColumnEnd | P::GridRowStart | P::GridRowEnd
            ) {
                format_grid_line_value(value, calc_ctx)
            } else {
                format_grid_tracks_value(value, calc_ctx)
            };
            let default_txt = if matches!(prop, P::GridTemplateColumns | P::GridTemplateRows) {
                "none"
            } else {
                "auto"
            };
            let stored = (txt != default_txt).then(|| Arc::from(txt.as_str()));
            if stored.is_some() || style.grid.is_some() {
                let grid = Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                match prop {
                    P::GridTemplateColumns => {
                        grid.template_columns = stored;
                        let (tracks, names) =
                            super::computed_typed::eval_grid_template_with_names_typed(
                                value, calc_ctx,
                            );
                        grid.template_columns_typed = tracks;
                        grid.template_column_names_typed = names;
                    }
                    P::GridTemplateRows => {
                        grid.template_rows = stored;
                        let (tracks, names) =
                            super::computed_typed::eval_grid_template_with_names_typed(
                                value, calc_ctx,
                            );
                        grid.template_rows_typed = tracks;
                        grid.template_row_names_typed = names;
                    }
                    P::GridAutoColumns => {
                        grid.auto_columns = stored;
                        grid.auto_columns_typed =
                            super::computed_typed::eval_grid_auto_tracks_typed(value, calc_ctx);
                    }
                    P::GridAutoRows => {
                        grid.auto_rows = stored;
                        grid.auto_rows_typed =
                            super::computed_typed::eval_grid_auto_tracks_typed(value, calc_ctx);
                    }
                    P::GridColumnStart => {
                        grid.column_start = stored;
                        grid.column_start_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    P::GridColumnEnd => {
                        grid.column_end = stored;
                        grid.column_end_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    P::GridRowStart => {
                        grid.row_start = stored;
                        grid.row_start_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    P::GridRowEnd => {
                        grid.row_end = stored;
                        grid.row_end_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    _ => {}
                }
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Colors ---
        P::Color => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            style.text.color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: if need_text {
                    c.to_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::BackgroundColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            style.paint.background_color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: if need_text {
                    c.to_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor | P::BorderLeftColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            let rgba = c.to_rgba8();
            match prop {
                P::BorderTopColor => style.paint.border_color.top = rgba,
                P::BorderRightColor => style.paint.border_color.right = rgba,
                P::BorderBottomColor => style.paint.border_color.bottom = rgba,
                P::BorderLeftColor => style.paint.border_color.left = rgba,
                _ => {}
            }
            AppliedOutcome {
                color: Some(c),
                css_text: if need_text {
                    c.to_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::OutlineColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            style.paint.outline_color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: if need_text {
                    c.to_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::TextDecorationColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            style.text.text_decoration_color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: if need_text {
                    c.to_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::AccentColor => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.paint.accent_color = None;
                AppliedOutcome {
                    color: None,
                    css_text: opt_static_text("auto", need_text),
                }
            } else if let Some(c) = eval_css_color(value, color_ctx) {
                current_color_template = compile_current_color_template(value, color_ctx);
                style.paint.accent_color = Some(c.to_rgba8());
                AppliedOutcome {
                    color: Some(c),
                    css_text: if need_text {
                        c.to_css_string()
                    } else {
                        String::new()
                    },
                }
            } else {
                return Ok(None);
            }
        }
        P::CaretColor => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.paint.caret_color = None;
                #[cfg(any(test, feature = "cssom-trace"))]
                let css_text = if need_text {
                    super::resolve_format::format_computed_property_typed(P::Color, style, None)
                } else {
                    String::new()
                };
                #[cfg(not(any(test, feature = "cssom-trace")))]
                let css_text = String::new();
                AppliedOutcome {
                    color: None,
                    css_text,
                }
            } else if let Some(c) = eval_css_color(value, color_ctx) {
                current_color_template = compile_current_color_template(value, color_ctx);
                style.paint.caret_color = Some(c.to_rgba8());
                AppliedOutcome {
                    color: Some(c),
                    css_text: if need_text {
                        c.to_css_string()
                    } else {
                        String::new()
                    },
                }
            } else {
                return Ok(None);
            }
        }
        P::Fill | P::Stroke => {
            let clear_paint = |st: &mut ComputedStyle| {
                if prop == P::Fill {
                    st.paint.fill = None;
                } else {
                    st.paint.stroke = None;
                }
            };
            if let CssValue::Ident(s) = value
                && matches!(
                    ascii_lower_cow(s).as_ref(),
                    "none" | "context-fill" | "context-stroke"
                )
            {
                clear_paint(style);
                AppliedOutcome {
                    color: None,
                    css_text: if need_text {
                        s.to_ascii_lowercase()
                    } else {
                        String::new()
                    },
                }
            } else if is_single_string_url_fn(value) {
                clear_paint(style);
                AppliedOutcome {
                    color: None,
                    css_text: if need_text {
                        serialize_css_value_raw(value)
                    } else {
                        String::new()
                    },
                }
            } else if let CssValue::List {
                separator: ListSeparator::Space,
                items,
            } = value
                && let [u, fb] = items.as_slice()
                && is_single_string_url_fn(u)
            {
                // 含 `<url>` 绘制服务器时保持 `style.paint.fill/stroke = None` 与 `outcome.color = None`，
                // 让完整计算串走 `computed_text_overrides` 与 `current_color_template`，避免破坏继承与 `forced-colors`。
                clear_paint(style);
                let url_txt = serialize_css_value_raw(u);
                if matches!(fb, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
                    AppliedOutcome {
                        color: None,
                        css_text: format!("{url_txt} none"),
                    }
                } else if let Some(c) = eval_css_color(fb, color_ctx) {
                    let (fallback, has_cc) = CompiledColorSlot::compile(fb, c, color_ctx);
                    if has_cc {
                        current_color_template = Some(CurrentColorTemplate::Compound(
                            CompiledCompoundTemplate::new(CompiledCompoundKind::UrlPaintFallback {
                                url_text: url_txt.clone().into_boxed_str(),
                                fallback,
                            }),
                        ));
                    }
                    AppliedOutcome {
                        color: None,
                        css_text: format!("{url_txt} {}", c.to_css_string()),
                    }
                } else {
                    return Ok(None);
                }
            } else if let Some(c) = eval_css_color(value, color_ctx) {
                current_color_template = compile_current_color_template(value, color_ctx);
                if prop == P::Fill {
                    style.paint.fill = Some(c.to_rgba8());
                } else {
                    style.paint.stroke = Some(c.to_rgba8());
                }
                AppliedOutcome {
                    color: Some(c),
                    css_text: if need_text {
                        c.to_css_string()
                    } else {
                        String::new()
                    },
                }
            } else {
                return Ok(None);
            }
        }
        P::StrokeWidth => {
            let is_calc = matches!(value, CssValue::Calc(_));
            let (lp, txt) = if let Some(q) = eval_css_qty(value, calc_ctx)
                && q.is_number_like()
            {
                if let Some(n) = q.to_number() {
                    if !is_calc && (!n.is_finite() || n < 0.0) {
                        return Ok(None);
                    }
                    let clamped = css_clamp_non_neg_unbounded(n);
                    let px = FixedPx::from_f64_px(clamped);
                    let txt = if need_text {
                        format_css_px(clamped)
                    } else {
                        String::new()
                    };
                    (LengthPercentage::Px(px), txt)
                } else {
                    let Some(node) = q.to_deferred_node() else {
                        return Ok(None);
                    };
                    let clamped = DeferredMathNode::ClampNonNegative(Box::new(node));
                    let css = if need_text {
                        clamped.to_css_string()
                    } else {
                        String::new()
                    };
                    let Some(id) = MathLengthId::try_intern(clamped) else {
                        return Ok(None);
                    };
                    (LengthPercentage::Math(id), css)
                }
            } else {
                let Some((lp, txt)) = eval_lp_opt_text(value, calc_ctx, true, need_text) else {
                    return Ok(None);
                };
                (lp, opt_cow_text(txt, need_text))
            };
            style.paint.stroke_width = lp;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        _ => {
            let Some(out) = apply_typography_and_effects(
                prop,
                value,
                style,
                calc_ctx,
                color_ctx,
                facts,
                inherited,
                env,
                &mut current_color_template,
                need_text,
            )?
            else {
                return Ok(None);
            };
            return Ok(Some(AppliedLonghand {
                color: out.color,
                css_text: out.css_text,
                current_color_template,
            }));
        }
    };
    Ok(Some(AppliedLonghand {
        color: out.color,
        css_text: out.css_text,
        current_color_template,
    }))
}
