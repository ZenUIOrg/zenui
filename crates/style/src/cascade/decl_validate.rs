//! `FULL_CASCADE` 共享 CSS 声明文法校验器（供预级联非法字面量过滤、post-`var()` 复校验与 `@supports` 复用）。
//!
//! 严格区分两类无效声明：
//! - 含 `var()` 代换函数的声明在解析期保留合法（仅校验 `var()` 形态），
//!   求值期代换后再经同一 [`is_valid_physical_longhand`] 校验，失败按 CSS Variables 1 触发 IACVT；
//! - 不含代换函数的静态字面量必须满足属性文法，否则在构表期被静默丢弃（不遮蔽低优先级合法声明），
//!   同时使 `@supports (<prop>: <val>)` 求值为 `false`。

use zenui_css_ir::value::{CssValue, ListSeparator};

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty};
use super::capability_calc::{
    as_ident_lower, calc_contains_percentage, is_angle_value, is_full_cascade_length_unit,
    is_number_or_percentage, is_time_unit, space_items,
};
use super::capability_images::is_full_cascade_image_value;
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::computed::BlendModeVal;
use super::decl_validate_fn::{
    is_full_cascade_transform_fn, is_full_number, is_valid_animation_timeline, is_valid_clip_path,
    is_valid_color_scheme, is_valid_cursor, is_valid_custom_ident_excluding, is_valid_filter_list,
    is_valid_font_family, is_valid_grid_line, is_valid_grid_tracks, is_valid_position_value,
    is_valid_shadow_list, is_valid_svg_paint, is_valid_text_indent, is_valid_timing_fn,
    repeat_counts_have_strict_ints, steps_args_have_strict_ints,
    top_level_non_zero_numbers_are_ints,
};
use super::facts::SystemColorPalette;
use super::property::StandardProperty;
use super::resolve_apply_bg::parse_background_box_layer;
use super::resolve_apply_eval::{
    eval_align_for_prop, eval_font_variant_numeric, eval_text_decoration_line,
};
use super::resolve_apply_fx::is_opentype_tag;
use super::shorthand::{expand_concrete_shorthand, logical_to_physical};
use super::shorthand_bg_font::normalize_position_1_or_2;
use super::shorthand_grid_flex::{is_animation_range_name, parse_and_format_grid_template_areas};
use super::text_types::{MAX_INTERNED_FONT_SETTINGS_ENTRIES, MAX_INTERNED_TEXT_OVERFLOW_BYTES};
use super::types::{CascadeDirection, ColorRgba, ColorSchemePref};
use super::value_helpers::is_strict_integer_raw;

pub(super) fn dummy_calc_ctx() -> CalcContext {
    CalcContext {
        root_font_size_px: 16.0,
        elem_font_size_px: 16.0,
        root_line_height_px: 19.2,
        elem_line_height_px: 19.2,
        viewport_width_px: 1280.0,
        viewport_height_px: 800.0,
        container_width_px: Some(1280.0),
        container_height_px: Some(800.0),
        cq_w_is_viewport_fallback: false,
        cq_h_is_viewport_fallback: false,
        track_viewport_use: false,
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    }
}

fn dummy_color_ctx() -> ColorEvalCtx {
    ColorEvalCtx {
        current_color: EvaluatedColor::from_rgba8(ColorRgba::BLACK),
        system_colors: SystemColorPalette::default(),
        used_color_scheme: ColorSchemePref::Light,
        calc: dummy_calc_ctx(),
    }
}

/// 检查值 AST 中是否包含延迟 `var()` 或 `attr()` 代换。
pub(crate) fn value_has_substitution(value: &CssValue) -> bool {
    super::value::css_value_contains_var(value) || super::value::css_value_contains_attr(value)
}

use super::value_helpers::contains_malformed_var_fn;

/// 校验 `FULL_CASCADE` 下的顶层标准属性声明是否满足 CSS 语法（用于预级联过滤与 `@supports`）。
pub(crate) fn is_valid_full_cascade_decl(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: Option<&str>,
) -> bool {
    // 遗留供应商前缀属性在标准浏览器中等同于未知属性：连同 CSS-wide 关键字与 `var()`/`attr()`
    // 一并按声明语法无效整条拒绝，不参与级联或 `@supports`。
    if prop.is_rejected_in_full_cascade() {
        return false;
    }
    if matches!(value, CssValue::Wide(_)) {
        return true;
    }
    if contains_malformed_var_fn(value) {
        return false;
    }
    #[cfg(feature = "runtime-css")]
    if raw_value.is_some_and(|r| {
        zenui_css_value_parse::value::validate_declaration_value_str(r, false, true).is_err()
    }) {
        return false;
    }
    #[cfg(not(feature = "runtime-css"))]
    if raw_value.is_some_and(|r| !super::static_value_parse::is_safe_static_value_syntax(r)) {
        return false;
    }
    if value_has_substitution(value) {
        return true;
    }
    if prop == StandardProperty::All {
        return false;
    }
    if prop.is_shorthand() {
        if let Some(raw) = raw_value {
            if prop == StandardProperty::Columns && !top_level_non_zero_numbers_are_ints(raw, true)
            {
                return false;
            }
            if matches!(
                prop,
                StandardProperty::GridColumn
                    | StandardProperty::GridRow
                    | StandardProperty::GridArea
            ) && !top_level_non_zero_numbers_are_ints(raw, false)
            {
                return false;
            }
            if matches!(
                prop,
                StandardProperty::GridTemplate | StandardProperty::Grid
            ) && !repeat_counts_have_strict_ints(raw)
            {
                return false;
            }
            if matches!(
                prop,
                StandardProperty::Animation | StandardProperty::Transition
            ) && !steps_args_have_strict_ints(raw)
            {
                return false;
            }
        }
        let Some(expanded) = expand_concrete_shorthand(prop, value, CascadeDirection::Ltr) else {
            return false;
        };
        return expanded
            .iter()
            .all(|(lh, sub)| is_valid_shorthand_component(*lh, sub));
    }
    let phys = if prop.is_logical() {
        logical_to_physical(prop, CascadeDirection::Ltr)
    } else {
        prop
    };
    is_valid_physical_longhand(phys, value, raw_value)
}

/// 校验简写展开后的单个分量长手值：严格禁止嵌套 CSS 全局关键字（如 `padding: inherit 4px`）。
pub(crate) fn is_valid_shorthand_component(prop: StandardProperty, value: &CssValue) -> bool {
    if matches!(value, CssValue::Wide(_)) || contains_malformed_var_fn(value) {
        return false;
    }
    let phys = if prop.is_logical() {
        logical_to_physical(prop, CascadeDirection::Ltr)
    } else {
        prop
    };
    is_valid_physical_longhand(phys, value, None)
}

pub(super) fn kw(v: &CssValue, allowed: &[&str]) -> bool {
    as_ident_lower(v).is_some_and(|s| allowed.contains(&s.as_str()))
}

pub(super) fn is_lp(v: &CssValue, non_negative: bool) -> bool {
    match v {
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.is_length_percentage())
        }
        CssValue::Percentage(p) => p.is_finite() && (!non_negative || *p >= 0.0),
        other => is_len(other, non_negative),
    }
}

pub(super) fn is_len(v: &CssValue, non_negative: bool) -> bool {
    match v {
        CssValue::Calc(expr) => {
            if calc_contains_percentage(expr) {
                return false;
            }
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.to_px().is_some())
        }
        CssValue::Dimension { value, unit } => {
            value.is_finite()
                && (!non_negative || *value >= 0.0)
                && is_full_cascade_length_unit(unit)
        }
        CssValue::Number(n) => *n == 0.0,
        _ => false,
    }
}

pub(super) fn is_int(v: &CssValue, min_val: Option<i32>, raw_opt: Option<&str>) -> bool {
    match v {
        CssValue::Number(n) if n.is_finite() && n.fract() == 0.0 => {
            if let Some(raw) = raw_opt
                && !is_strict_integer_raw(raw)
            {
                return false;
            }
            min_val.is_none_or(|lo| *n >= f64::from(lo))
        }
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.to_number().is_some())
        }
        _ => false,
    }
}

fn is_non_neg_num(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.to_number().is_some())
        }
        _ => false,
    }
}

/// 专用于语法同时接受 `<number>` 与 `<length-percentage>` 的属性（如 `line-height`、`stroke-width`）：
/// 允许在无百分比基数上下文中依赖延迟长度/百分比消去产生无量纲标量的数学表达式。
fn is_non_neg_num_lp(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.is_number_like())
        }
        _ => false,
    }
}

pub(super) fn is_num_or_pct_full(v: &CssValue) -> bool {
    if matches!(v, CssValue::Calc(_)) {
        let ctx = dummy_calc_ctx();
        return eval_css_qty(v, &ctx)
            .is_some_and(|q| matches!(q, EvalQty::Number(_) | EvalQty::Percent(_)));
    }
    is_number_or_percentage(v)
}

pub(super) fn is_angle_full(v: &CssValue) -> bool {
    if let CssValue::Calc(expr) = v {
        if calc_contains_percentage(expr) {
            return false;
        }
        let ctx = dummy_calc_ctx();
        return eval_css_qty(v, &ctx).is_some_and(|q| matches!(q, EvalQty::Deg(_)));
    }
    is_angle_value(v)
}

fn is_size_val(
    v: &CssValue,
    allow_auto: bool,
    allow_none: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
) -> bool {
    if allow_auto && kw(v, &["auto"]) {
        return true;
    }
    if allow_content && kw(v, &["content"]) {
        return true;
    }
    if kw(v, &["min-content", "max-content", "fit-content", "stretch"]) {
        return true;
    }
    if allow_webkit_fill_available && kw(v, &["-webkit-fill-available"]) {
        return true;
    }
    if allow_none && kw(v, &["none"]) {
        return true;
    }
    is_lp(v, true)
        || super::calc_size::is_valid_calc_size_for_prop(
            v,
            allow_auto,
            allow_content,
            allow_webkit_fill_available,
        )
}

fn is_border_width_val(v: &CssValue) -> bool {
    kw(v, &["thin", "medium", "thick"]) || is_len(v, true)
}

fn is_border_style_val(v: &CssValue, is_outline: bool) -> bool {
    kw(
        v,
        &[
            "none", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset",
        ],
    ) || (!is_outline && kw(v, &["hidden"]))
        || (is_outline && kw(v, &["auto"]))
}

pub(super) fn is_color(v: &CssValue) -> bool {
    eval_css_color(v, &dummy_color_ctx()).is_some()
}

fn is_time(v: &CssValue, non_negative: bool) -> bool {
    match v {
        CssValue::Dimension { value, unit } if is_time_unit(unit) => {
            value.is_finite() && (!non_negative || *value >= 0.0)
        }
        CssValue::Calc(expr) => {
            if calc_contains_percentage(expr) {
                return false;
            }
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| matches!(q, EvalQty::Ms(_)))
        }
        _ => false,
    }
}

pub(super) fn comma_items(v: &CssValue) -> Vec<&CssValue> {
    match v {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.iter().collect(),
        CssValue::Empty => Vec::new(),
        other => vec![other],
    }
}

pub(crate) fn is_valid_physical_longhand(
    prop: StandardProperty,
    v: &CssValue,
    raw_value: Option<&str>,
) -> bool {
    use StandardProperty as P;
    match prop {
        P::Direction => kw(v, &["ltr", "rtl"]),
        P::ContainerType => kw(v, &["normal", "size", "inline-size"]),
        P::ContainerName => {
            if kw(v, &["none"]) {
                return true;
            }
            space_items(v).is_some_and(|items| {
                !items.is_empty()
                    && items.iter().all(|item| {
                        super::value::extract_custom_ident_excluding(
                            item,
                            &["none", "and", "or", "not"],
                        )
                        .is_some()
                    })
            })
        }
        P::PointerEvents => kw(
            v,
            &[
                "auto",
                "none",
                "visiblepainted",
                "visiblefill",
                "visiblestroke",
                "visible",
                "painted",
                "fill",
                "stroke",
                "all",
                "bounding-box",
            ],
        ),
        P::Visibility => kw(v, &["visible", "hidden", "collapse"]),
        P::Position => kw(v, &["static", "relative", "absolute", "fixed", "sticky"]),
        P::Top | P::Right | P::Bottom | P::Left => kw(v, &["auto"]) || is_lp(v, false),
        P::Isolation => kw(v, &["auto", "isolate"]),
        P::ZIndex => {
            kw(v, &["auto"])
                || (!matches!(v, CssValue::Calc(expr) if calc_contains_percentage(expr))
                    && is_int(v, None, raw_value))
        }
        P::Order => is_int(v, None, raw_value),
        P::GridColumnStart | P::GridColumnEnd | P::GridRowStart | P::GridRowEnd => {
            is_valid_grid_line(v, raw_value)
        }
        P::Float => kw(v, &["none", "left", "right", "inline-start", "inline-end"]),
        P::Clear => kw(
            v,
            &[
                "none",
                "left",
                "right",
                "both",
                "inline-start",
                "inline-end",
            ],
        ),
        P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
            kw(v, &["auto"]) || is_lp(v, false)
        }
        P::BoxSizing => kw(v, &["content-box", "border-box"]),
        P::Display => canonical_display_value(v).is_some(),
        P::FieldSizing => kw(v, &["fixed", "content"]),
        P::AspectRatio => {
            if kw(v, &["auto"]) {
                return true;
            }
            if let CssValue::Ratio {
                numerator,
                denominator,
            } = v
            {
                return numerator.is_finite()
                    && *numerator >= 0.0
                    && denominator.is_finite()
                    && *denominator >= 0.0;
            }
            let Some(items) = space_items(v) else {
                return false;
            };
            let rest: &[CssValue] = match items {
                [first, tail @ ..] if kw(first, &["auto"]) => tail,
                [head @ .., last] if kw(last, &["auto"]) => head,
                all => all,
            };
            if rest.is_empty() || rest.iter().any(|i| kw(i, &["auto"])) {
                return false;
            }
            match rest {
                [
                    CssValue::Ratio {
                        numerator,
                        denominator,
                    },
                ] => {
                    numerator.is_finite()
                        && *numerator >= 0.0
                        && denominator.is_finite()
                        && *denominator >= 0.0
                }
                [a] => is_non_neg_num(a),
                [a, CssValue::Delim('/'), b] => is_non_neg_num(a) && is_non_neg_num(b),
                _ => false,
            }
        }
        P::Width | P::Height | P::MinWidth | P::MinHeight => {
            is_size_val(v, true, false, false, true)
        }
        P::MaxWidth | P::MaxHeight => is_size_val(v, false, true, false, true),
        P::FlexGrow | P::FlexShrink => is_non_neg_num(v),
        P::FlexBasis => is_size_val(v, true, false, true, false),
        P::InterpolateSize => kw(v, &["numeric-only", "allow-keywords"]),
        P::TableLayout => kw(v, &["auto", "fixed"]),
        P::CaptionSide => kw(v, &["top", "bottom"]),
        P::BorderCollapse => kw(v, &["separate", "collapse"]),
        P::BorderSpacing => space_items(v).is_some_and(|items| {
            (1..=2).contains(&items.len()) && items.iter().all(|i| is_len(i, true))
        }),
        P::TransformOrigin => space_items(v).is_some_and(|items| match items.len() {
            1 | 2 => normalize_position_1_or_2(items).is_some(),
            3 => normalize_position_1_or_2(&items[..2]).is_some() && is_len(&items[2], false),
            _ => false,
        }),
        P::Perspective => kw(v, &["none"]) || is_len(v, true),
        P::PerspectiveOrigin => is_valid_position_value(v),
        P::TransformStyle => kw(v, &["flat", "preserve-3d"]),
        P::TransformBox => kw(
            v,
            &[
                "content-box",
                "border-box",
                "fill-box",
                "stroke-box",
                "view-box",
            ],
        ),
        P::BackfaceVisibility => kw(v, &["visible", "hidden"]),
        P::Translate => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| {
                    (1..=3).contains(&items.len())
                        && items.iter().enumerate().all(|(idx, i)| {
                            if idx == 2 {
                                is_len(i, false)
                            } else {
                                is_lp(i, false)
                            }
                        })
                })
        }
        P::Scale => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| {
                    (1..=3).contains(&items.len()) && items.iter().all(is_num_or_pct_full)
                })
        }
        P::Rotate => {
            if kw(v, &["none"]) || is_angle_full(v) {
                return true;
            }
            space_items(v).is_some_and(|items| match items {
                [a, b] => {
                    (kw(a, &["x", "y", "z"]) && is_angle_full(b))
                        || (is_angle_full(a) && kw(b, &["x", "y", "z"]))
                }
                [a, b, c, d] => {
                    (is_full_number(a)
                        && is_full_number(b)
                        && is_full_number(c)
                        && is_angle_full(d))
                        || (is_angle_full(a)
                            && is_full_number(b)
                            && is_full_number(c)
                            && is_full_number(d))
                }
                _ => false,
            })
        }
        P::Transform => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| {
                    !items.is_empty() && items.iter().all(is_full_cascade_transform_fn)
                })
        }
        P::Zoom => {
            kw(v, &["normal"])
                || matches!(v, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(v, CssValue::Percentage(p) if p.is_finite() && *p >= 0.0)
                || matches!(v, CssValue::Calc(_))
                    && eval_css_qty(v, &dummy_calc_ctx())
                        .is_some_and(|q| matches!(q, EvalQty::Number(_) | EvalQty::Percent(_)))
        }
        P::AnimationName => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(i, &["none"])
                        || matches!(i, CssValue::String(s) if !s.is_empty())
                        || is_valid_custom_ident_excluding(i, &[])
                })
        }
        P::AnimationDuration => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["auto"]) || is_time(i, true))
        }
        P::TransitionDuration => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| is_time(i, true))
        }
        P::AnimationDelay | P::TransitionDelay => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| is_time(i, false))
        }
        P::AnimationTimingFunction | P::TransitionTimingFunction => {
            raw_value.is_none_or(steps_args_have_strict_ints) && is_valid_timing_fn(v)
        }
        P::AnimationIterationCount => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["infinite"]) || is_non_neg_num(i))
        }
        P::AnimationDirection => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["normal", "reverse", "alternate", "alternate-reverse"]))
        }
        P::AnimationFillMode => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["none", "forwards", "backwards", "both"]))
        }
        P::AnimationPlayState => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| kw(i, &["running", "paused"]))
        }
        P::AnimationTimeline => is_valid_animation_timeline(v),
        P::AnimationRangeStart | P::AnimationRangeEnd => {
            let layers = comma_items(v);
            !layers.is_empty()
                && layers.into_iter().all(|layer| {
                    kw(layer, &["normal"])
                        || is_lp(layer, false)
                        || space_items(layer).is_some_and(|items| match items {
                            [name] => is_animation_range_name(name),
                            [name, off] => is_animation_range_name(name) && is_lp(off, false),
                            _ => false,
                        })
                })
        }
        P::Cursor => is_valid_cursor(v),
        P::TouchAction => {
            kw(v, &["auto", "none", "manipulation"])
                || space_items(v).is_some_and(|items| {
                    if items.is_empty() {
                        return false;
                    }
                    let (mut seen_x, mut seen_y, mut seen_pinch) = (false, false, false);
                    for i in items {
                        if kw(i, &["pan-x", "pan-left", "pan-right"]) {
                            if seen_x {
                                return false;
                            }
                            seen_x = true;
                        } else if kw(i, &["pan-y", "pan-up", "pan-down"]) {
                            if seen_y {
                                return false;
                            }
                            seen_y = true;
                        } else if kw(i, &["pinch-zoom"]) {
                            if seen_pinch {
                                return false;
                            }
                            seen_pinch = true;
                        } else {
                            return false;
                        }
                    }
                    true
                })
        }
        P::Resize => kw(
            v,
            &["none", "both", "horizontal", "vertical", "block", "inline"],
        ),
        P::ScrollSnapType => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| match items {
                    [axis] => kw(axis, &["x", "y", "block", "inline", "both"]),
                    [axis, strict] => {
                        kw(axis, &["x", "y", "block", "inline", "both"])
                            && kw(strict, &["mandatory", "proximity"])
                    }
                    _ => false,
                })
        }
        P::ScrollSnapAlign => space_items(v).is_some_and(|items| {
            (1..=2).contains(&items.len())
                && items
                    .iter()
                    .all(|i| kw(i, &["none", "start", "end", "center"]))
        }),
        P::ScrollSnapStop => kw(v, &["normal", "always"]),
        P::ScrollMarginTop | P::ScrollMarginRight | P::ScrollMarginBottom | P::ScrollMarginLeft => {
            is_len(v, false)
        }
        P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft => kw(v, &["auto"]) || is_lp(v, true),
        P::ScrollbarWidth => kw(v, &["auto", "thin", "none"]),
        P::ScrollbarColor => {
            kw(v, &["auto"])
                || space_items(v).is_some_and(|items| {
                    items.len() == 2 && is_color(&items[0]) && is_color(&items[1])
                })
        }
        P::ScrollbarGutter => {
            kw(v, &["auto"])
                || space_items(v).is_some_and(|items| match items {
                    [a] => kw(a, &["stable"]),
                    [a, b] => {
                        (kw(a, &["stable"]) && kw(b, &["both-edges"]))
                            || (kw(a, &["both-edges"]) && kw(b, &["stable"]))
                    }
                    _ => false,
                })
        }
        P::ListStylePosition => kw(v, &["inside", "outside"]),
        P::ListStyleType => matches!(v, CssValue::String(_)) || is_valid_counter_style(v),
        P::ListStyleImage => kw(v, &["none"]) || is_full_cascade_image_value(v),
        P::Appearance => kw(
            v,
            &[
                "none",
                "auto",
                "menulist-button",
                "textfield",
                "button",
                "checkbox",
                "listbox",
                "menulist",
                "meter",
                "progress-bar",
                "radio",
                "searchfield",
                "textarea",
                "base-select",
            ],
        ),
        P::ColumnCount => kw(v, &["auto"]) || is_int(v, Some(1), raw_value),
        P::ColumnWidth | P::ColumnHeight => kw(v, &["auto"]) || is_len(v, true),
        P::ColumnWrap => kw(v, &["auto", "nowrap", "wrap"]),
        P::BreakBefore | P::BreakAfter => kw(
            v,
            &[
                "auto",
                "avoid",
                "avoid-page",
                "page",
                "left",
                "right",
                "recto",
                "verso",
                "avoid-column",
                "column",
            ],
        ),
        P::BreakInside => kw(v, &["auto", "avoid", "avoid-page", "avoid-column"]),
        P::GridAutoColumns | P::GridAutoRows => is_valid_grid_tracks(v, false, None),
        P::GridTemplateColumns | P::GridTemplateRows => is_valid_grid_tracks(v, true, raw_value),
        P::GridTemplateAreas => parse_and_format_grid_template_areas(v).is_some(),
        P::GridAutoFlow => space_items(v).is_some_and(|items| match items {
            [a] => kw(a, &["row", "column", "dense"]),
            [a, b] => {
                (kw(a, &["row", "column"]) && kw(b, &["dense"]))
                    || (kw(a, &["dense"]) && kw(b, &["row", "column"]))
            }
            _ => false,
        }),
        P::FlexDirection => kw(v, &["row", "row-reverse", "column", "column-reverse"]),
        P::FlexWrap => kw(v, &["nowrap", "wrap", "wrap-reverse"]),
        P::AlignContent
        | P::JustifyContent
        | P::AlignItems
        | P::JustifyItems
        | P::AlignSelf
        | P::JustifySelf => eval_align_for_prop(prop, v).is_some(),
        P::ColumnGap | P::RowGap => kw(v, &["normal"]) || is_lp(v, true),
        P::OverflowX | P::OverflowY => kw(
            v,
            &["visible", "hidden", "clip", "scroll", "auto", "overlay"],
        ),
        P::OverscrollBehaviorX | P::OverscrollBehaviorY => kw(v, &["auto", "contain", "none"]),
        P::ScrollBehavior => kw(v, &["auto", "smooth"]),
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => space_items(v).is_some_and(|items| {
            (1..=2).contains(&items.len()) && items.iter().all(|i| is_lp(i, true))
        }),
        P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape => super::corner_shape::is_valid_corner_shape_item(v, false),
        P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::OutlineWidth => is_border_width_val(v),
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
            is_border_style_val(v, false)
        }
        P::OutlineStyle => is_border_style_val(v, true),
        P::BorderTopColor
        | P::BorderRightColor
        | P::BorderBottomColor
        | P::BorderLeftColor
        | P::BackgroundColor
        | P::Color
        | P::OutlineColor
        | P::TextDecorationColor => is_color(v),
        P::BackgroundImage | P::MaskImage => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["none"]) || is_full_cascade_image_value(i))
        }
        P::BoxDecorationBreak | P::WebkitBoxDecorationBreak => kw(v, &["slice", "clone"]),
        P::BackgroundSize | P::MaskSize => {
            let layers = comma_items(v);
            !layers.is_empty()
                && layers.into_iter().all(|layer| {
                    kw(layer, &["auto", "cover", "contain"])
                        || space_items(layer).is_some_and(|items| {
                            (1..=2).contains(&items.len())
                                && items.iter().all(|i| kw(i, &["auto"]) || is_lp(i, true))
                        })
                })
        }
        P::BackgroundAttachment => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["scroll", "fixed", "local"]))
        }
        P::BackgroundClip => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| parse_background_box_layer(i, true).is_some())
        }
        P::MaskClip => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(
                        i,
                        &[
                            "border-box",
                            "padding-box",
                            "content-box",
                            "no-clip",
                            "fill-box",
                            "stroke-box",
                            "view-box",
                        ],
                    )
                })
        }
        P::BackgroundOrigin => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["border-box", "padding-box", "content-box"]))
        }
        P::MaskOrigin => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(
                        i,
                        &[
                            "border-box",
                            "padding-box",
                            "content-box",
                            "fill-box",
                            "stroke-box",
                            "view-box",
                        ],
                    )
                })
        }
        P::BackgroundPositionX | P::BackgroundPositionY => {
            let edges: &[&str] = if prop == P::BackgroundPositionX {
                &["left", "right"]
            } else {
                &["top", "bottom"]
            };
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|layer| {
                    space_items(layer).is_some_and(|parts| match parts {
                        [single] => {
                            kw(single, edges) || kw(single, &["center"]) || is_lp(single, false)
                        }
                        [edge, offset] => kw(edge, edges) && is_lp(offset, false),
                        _ => false,
                    })
                })
        }
        P::BackgroundRepeat | P::MaskRepeat => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|layer| {
                    space_items(layer).is_some_and(|parts| match parts {
                        [single] => kw(
                            single,
                            &[
                                "repeat",
                                "no-repeat",
                                "repeat-x",
                                "repeat-y",
                                "round",
                                "space",
                            ],
                        ),
                        [a, b] => {
                            kw(a, &["repeat", "no-repeat", "round", "space"])
                                && kw(b, &["repeat", "no-repeat", "round", "space"])
                        }
                        _ => false,
                    })
                })
        }
        P::MaskComposite => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["add", "subtract", "intersect", "exclude"]))
        }
        P::MaskMode => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["alpha", "luminance", "match-source"]))
        }
        P::MaskType => kw(v, &["luminance", "alpha"]),
        P::ObjectPosition => is_valid_position_value(v),
        P::MaskPosition => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(is_valid_position_value)
        }
        P::ClipPath => is_valid_clip_path(v),
        P::Fill | P::Stroke => is_valid_svg_paint(v),
        P::StrokeWidth => is_non_neg_num_lp(v) || is_lp(v, true),
        P::ObjectFit => kw(v, &["fill", "contain", "cover", "none", "scale-down"]),
        P::ImageRendering => kw(
            v,
            &[
                "auto",
                "smooth",
                "high-quality",
                "crisp-edges",
                "pixelated",
                "-webkit-optimize-contrast",
            ],
        ),
        P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => is_lp(v, true),
        P::TextAlign => kw(
            v,
            &[
                "start",
                "end",
                "left",
                "right",
                "center",
                "justify",
                "match-parent",
            ],
        ),
        P::TextIndent => is_valid_text_indent(v),
        P::VerticalAlign => {
            kw(
                v,
                &[
                    "baseline",
                    "sub",
                    "super",
                    "text-top",
                    "text-bottom",
                    "middle",
                    "top",
                    "bottom",
                ],
            ) || is_lp(v, false)
        }
        P::FontFamily => is_valid_font_family(v),
        P::FontFeatureSettings => {
            if kw(v, &["normal"]) {
                return true;
            }
            if let Some(raw) = raw_value
                && !top_level_non_zero_numbers_are_ints(raw, false)
            {
                return false;
            }
            let items = comma_items(v);
            !items.is_empty()
                && items.len() <= MAX_INTERNED_FONT_SETTINGS_ENTRIES
                && items.into_iter().all(|entry| {
                    space_items(entry).is_some_and(|parts| match parts {
                        [CssValue::String(tag)] => is_opentype_tag(tag),
                        [CssValue::String(tag), flag] => {
                            is_opentype_tag(tag)
                                && (kw(flag, &["on", "off"]) || is_int(flag, Some(0), None))
                        }
                        _ => false,
                    })
                })
        }
        P::FontVariationSettings => {
            if kw(v, &["normal"]) {
                return true;
            }
            let items = comma_items(v);
            !items.is_empty()
                && items.len() <= MAX_INTERNED_FONT_SETTINGS_ENTRIES
                && items.into_iter().all(|entry| {
                    space_items(entry).is_some_and(|parts| match parts {
                        [CssValue::String(tag), num] => is_opentype_tag(tag) && is_full_number(num),
                        _ => false,
                    })
                })
        }
        P::FontSize => {
            kw(
                v,
                &[
                    "xx-small",
                    "x-small",
                    "small",
                    "medium",
                    "large",
                    "x-large",
                    "xx-large",
                    "xxx-large",
                    "smaller",
                    "larger",
                ],
            ) || is_lp(v, true)
        }
        P::LineHeight => kw(v, &["normal"]) || is_non_neg_num_lp(v) || is_lp(v, true),
        P::FontWeight => {
            kw(v, &["normal", "bold", "bolder", "lighter"])
                || matches!(v, CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n))
                || matches!(v, CssValue::Calc(_))
                    && eval_css_qty(v, &dummy_calc_ctx())
                        .is_some_and(|q| matches!(q, EvalQty::Number(_)))
        }
        P::LetterSpacing | P::WordSpacing => kw(v, &["normal"]) || is_lp(v, false),
        P::TextWrapMode => kw(v, &["wrap", "nowrap"]),
        P::TextWrapStyle => kw(v, &["auto", "balance", "pretty", "stable"]),
        P::OverflowWrap => kw(v, &["normal", "break-word", "anywhere"]),
        P::WordBreak => kw(
            v,
            &[
                "normal",
                "break-all",
                "keep-all",
                "auto-phrase",
                "break-word",
            ],
        ),
        P::TextOverflow => {
            kw(v, &["clip", "ellipsis"])
                || matches!(v, CssValue::String(s) if s.len() <= MAX_INTERNED_TEXT_OVERFLOW_BYTES)
        }
        P::Hyphens => kw(v, &["none", "manual", "auto"]),
        P::WebkitHyphens | P::MozOsxFontSmoothing | P::WebkitBackdropFilter => false,
        P::WhiteSpaceCollapse => kw(
            v,
            &[
                "collapse",
                "preserve",
                "preserve-breaks",
                "preserve-spaces",
                "break-spaces",
            ],
        ),
        P::TabSize => is_non_neg_num(v) || is_len(v, true),
        P::TextTransform => kw(
            v,
            &[
                "none",
                "capitalize",
                "uppercase",
                "lowercase",
                "full-width",
                "full-size-kana",
            ],
        ),
        P::TextShadow => is_valid_shadow_list(v, false),
        P::FontStyle => {
            kw(v, &["normal", "italic", "oblique"])
                || space_items(v).is_some_and(|parts| match parts {
                    [a, b] => {
                        kw(a, &["oblique"])
                            && is_angle_full(b)
                            && (matches!(b, CssValue::Calc(_))
                                || eval_css_qty(b, &dummy_calc_ctx()).is_some_and(
                                    |q| matches!(q, EvalQty::Deg(d) if (-90.0..=90.0).contains(&d)),
                                ))
                    }
                    _ => false,
                })
        }
        P::FontStretch => {
            kw(
                v,
                &[
                    "normal",
                    "ultra-condensed",
                    "extra-condensed",
                    "condensed",
                    "semi-condensed",
                    "semi-expanded",
                    "expanded",
                    "extra-expanded",
                    "ultra-expanded",
                ],
            ) || matches!(v, CssValue::Percentage(p) if p.is_finite() && *p >= 0.0)
                || matches!(v, CssValue::Calc(_))
                    && eval_css_qty(v, &dummy_calc_ctx())
                        .is_some_and(|q| matches!(q, EvalQty::Percent(_)))
        }
        P::FontVariantCaps => kw(
            v,
            &[
                "normal",
                "small-caps",
                "all-small-caps",
                "petite-caps",
                "all-petite-caps",
                "unicase",
                "titling-caps",
            ],
        ),
        P::FontVariantNumeric => eval_font_variant_numeric(v).is_some(),
        P::TextDecorationLine => eval_text_decoration_line(v).is_some(),
        P::TextDecorationStyle => kw(v, &["solid", "double", "dotted", "dashed", "wavy"]),
        P::TextDecorationThickness => kw(v, &["auto", "from-font"]) || is_lp(v, false),
        P::TextUnderlineOffset => kw(v, &["auto"]) || is_lp(v, false),
        P::WebkitFontSmoothing => kw(v, &["auto", "antialiased", "subpixel-antialiased", "none"]),
        P::WebkitLineClamp => kw(v, &["none"]) || is_int(v, Some(1), raw_value),
        P::WebkitBoxOrient => kw(v, &["horizontal", "vertical", "inline-axis", "block-axis"]),
        P::UserSelect | P::WebkitUserSelect => kw(v, &["auto", "none", "text", "all"]),
        P::CaretColor | P::AccentColor => kw(v, &["auto"]) || is_color(v),
        P::ColorScheme => is_valid_color_scheme(v),
        P::Opacity => is_num_or_pct_full(v),
        P::BackgroundBlendMode => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    matches!(i, CssValue::Ident(s) if BlendModeVal::from_css(s, false).is_some())
                })
        }
        P::MixBlendMode => {
            matches!(v, CssValue::Ident(s) if BlendModeVal::from_css(s, true).is_some())
        }
        P::BoxShadow => is_valid_shadow_list(v, true),
        P::OutlineOffset => is_len(v, false),
        P::Filter | P::BackdropFilter => is_valid_filter_list(v),
        P::TransitionProperty => {
            if kw(v, &["none"]) {
                return true;
            }
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["all"]) || is_valid_custom_ident_excluding(i, &["none"]))
        }
        P::TransitionBehavior => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["normal", "allow-discrete"]))
        }
        P::WillChange => {
            if kw(v, &["auto"]) {
                return true;
            }
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(i, &["scroll-position", "contents"])
                        || is_valid_custom_ident_excluding(
                            i,
                            &["will-change", "none", "all", "auto"],
                        )
                })
        }
        P::Contain => {
            kw(v, &["none", "strict", "content"])
                || space_items(v).is_some_and(|items| {
                    if items.is_empty() {
                        return false;
                    }
                    let (mut seen_size, mut seen_layout, mut seen_style, mut seen_paint) =
                        (false, false, false, false);
                    for i in items {
                        if kw(i, &["size", "inline-size"]) {
                            if seen_size {
                                return false;
                            }
                            seen_size = true;
                        } else if kw(i, &["layout"]) {
                            if seen_layout {
                                return false;
                            }
                            seen_layout = true;
                        } else if kw(i, &["style"]) {
                            if seen_style {
                                return false;
                            }
                            seen_style = true;
                        } else if kw(i, &["paint"]) {
                            if seen_paint {
                                return false;
                            }
                            seen_paint = true;
                        } else {
                            return false;
                        }
                    }
                    true
                })
        }
        P::Content => is_valid_content(v),
        P::ForcedColorAdjust => kw(v, &["auto", "none", "preserve-parent-color"]),
        // 简写与逻辑属性均已在上层分派完，此处显式穷举确保未来新增物理属性时编译器强制要求校验分支。
        P::All
        | P::Container
        | P::Inset
        | P::InsetInline
        | P::InsetBlock
        | P::InsetInlineStart
        | P::InsetInlineEnd
        | P::InsetBlockStart
        | P::InsetBlockEnd
        | P::GridArea
        | P::GridColumn
        | P::GridRow
        | P::Grid
        | P::GridTemplate
        | P::FlexFlow
        | P::AnimationRange
        | P::Mask
        | P::Margin
        | P::MarginInline
        | P::MarginBlock
        | P::MarginInlineStart
        | P::MarginInlineEnd
        | P::MarginBlockStart
        | P::MarginBlockEnd
        | P::InlineSize
        | P::BlockSize
        | P::MinInlineSize
        | P::MaxInlineSize
        | P::MinBlockSize
        | P::MaxBlockSize
        | P::Flex
        | P::Animation
        | P::ScrollMargin
        | P::ScrollMarginInline
        | P::ScrollMarginBlock
        | P::ScrollMarginInlineStart
        | P::ScrollMarginInlineEnd
        | P::ScrollMarginBlockStart
        | P::ScrollMarginBlockEnd
        | P::ScrollPadding
        | P::ScrollPaddingInline
        | P::ScrollPaddingBlock
        | P::ScrollPaddingInlineStart
        | P::ScrollPaddingInlineEnd
        | P::ScrollPaddingBlockStart
        | P::ScrollPaddingBlockEnd
        | P::ListStyle
        | P::Columns
        | P::PlaceContent
        | P::PlaceItems
        | P::Gap
        | P::PlaceSelf
        | P::Overflow
        | P::OverflowInline
        | P::OverflowBlock
        | P::OverscrollBehavior
        | P::OverscrollBehaviorInline
        | P::OverscrollBehaviorBlock
        | P::BorderRadius
        | P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
        | P::CornerShape
        | P::CornerStartStartShape
        | P::CornerStartEndShape
        | P::CornerEndEndShape
        | P::CornerEndStartShape
        | P::Border
        | P::BorderInline
        | P::BorderBlock
        | P::BorderInlineStart
        | P::BorderInlineEnd
        | P::BorderBlockStart
        | P::BorderBlockEnd
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::BorderWidth
        | P::BorderInlineWidth
        | P::BorderBlockWidth
        | P::BorderInlineStartWidth
        | P::BorderInlineEndWidth
        | P::BorderBlockStartWidth
        | P::BorderBlockEndWidth
        | P::BorderStyle
        | P::BorderInlineStyle
        | P::BorderBlockStyle
        | P::BorderInlineStartStyle
        | P::BorderInlineEndStyle
        | P::BorderBlockStartStyle
        | P::BorderBlockEndStyle
        | P::BorderColor
        | P::BorderInlineColor
        | P::BorderBlockColor
        | P::BorderInlineStartColor
        | P::BorderInlineEndColor
        | P::BorderBlockStartColor
        | P::BorderBlockEndColor
        | P::Background
        | P::BackgroundPosition
        | P::Padding
        | P::PaddingInline
        | P::PaddingBlock
        | P::PaddingInlineStart
        | P::PaddingInlineEnd
        | P::PaddingBlockStart
        | P::PaddingBlockEnd
        | P::Font
        | P::TextWrap
        | P::WhiteSpace
        | P::TextDecoration
        | P::Outline
        | P::Transition => false,
    }
}

fn is_valid_symbols_fn(v: &CssValue) -> bool {
    super::resolve_apply_fx::format_canonical_symbols_fn(v).is_some()
}

fn is_valid_counter_style(v: &CssValue) -> bool {
    kw(v, &["none"]) || is_valid_custom_ident_excluding(v, &[]) || is_valid_symbols_fn(v)
}

/// 按 CSS Display 3 规范化单/多关键字 `display` 值，返回 `(DisplayVal, canonical_css)`。
pub(crate) fn canonical_display_value(
    v: &CssValue,
) -> Option<(super::computed::DisplayVal, &'static str)> {
    use super::computed::DisplayVal;
    if let CssValue::Ident(raw) = v {
        let lower_buf;
        let single = if raw.bytes().any(|b| b.is_ascii_uppercase()) {
            lower_buf = raw.to_ascii_lowercase();
            lower_buf.as_str()
        } else {
            raw.as_str()
        };
        return Some(match single {
            "block" | "flow" => (DisplayVal::Block, "block"),
            "inline" => (DisplayVal::Inline, "inline"),
            "inline-block" => (DisplayVal::InlineBlock, "inline-block"),
            "flow-root" | "-webkit-box" => (DisplayVal::FlowRoot, "flow-root"),
            "flex" => (DisplayVal::Flex, "flex"),
            "inline-flex" => (DisplayVal::InlineFlex, "inline-flex"),
            "grid" => (DisplayVal::Grid, "grid"),
            "inline-grid" => (DisplayVal::InlineGrid, "inline-grid"),
            "contents" => (DisplayVal::Contents, "contents"),
            "none" => (DisplayVal::None, "none"),
            "table" => (DisplayVal::Table, "table"),
            "inline-table" => (DisplayVal::InlineTable, "inline-table"),
            "table-row" => (DisplayVal::TableRow, "table-row"),
            "table-cell" => (DisplayVal::TableCell, "table-cell"),
            "table-row-group" => (DisplayVal::TableRowGroup, "table-row-group"),
            "table-header-group" => (DisplayVal::TableHeaderGroup, "table-header-group"),
            "table-footer-group" => (DisplayVal::TableFooterGroup, "table-footer-group"),
            "table-column" => (DisplayVal::TableColumn, "table-column"),
            "table-column-group" => (DisplayVal::TableColumnGroup, "table-column-group"),
            "table-caption" => (DisplayVal::TableCaption, "table-caption"),
            "list-item" => (DisplayVal::ListItem, "list-item"),
            "ruby" => (DisplayVal::Inline, "ruby"),
            "ruby-text" => (DisplayVal::Inline, "ruby-text"),
            _ => return None,
        });
    }
    let items = space_items(v)?;
    let mut kws = Vec::with_capacity(items.len());
    for item in items {
        kws.push(as_ident_lower(item)?);
    }
    match kws.as_slice() {
        [a, b] => match (a.as_str(), b.as_str()) {
            ("block", "flow") | ("flow", "block") => Some((DisplayVal::Block, "block")),
            ("inline", "flow") | ("flow", "inline") => Some((DisplayVal::Inline, "inline")),
            ("block", "flow-root") | ("flow-root", "block") => {
                Some((DisplayVal::FlowRoot, "flow-root"))
            }
            ("inline", "flow-root") | ("flow-root", "inline") => {
                Some((DisplayVal::InlineBlock, "inline-block"))
            }
            ("block", "flex") | ("flex", "block") => Some((DisplayVal::Flex, "flex")),
            ("inline", "flex") | ("flex", "inline") => {
                Some((DisplayVal::InlineFlex, "inline-flex"))
            }
            ("block", "grid") | ("grid", "block") => Some((DisplayVal::Grid, "grid")),
            ("inline", "grid") | ("grid", "inline") => {
                Some((DisplayVal::InlineGrid, "inline-grid"))
            }
            ("block", "table") | ("table", "block") => Some((DisplayVal::Table, "table")),
            ("inline", "table") | ("table", "inline") => {
                Some((DisplayVal::InlineTable, "inline-table"))
            }
            ("block", "list-item")
            | ("list-item", "block")
            | ("flow", "list-item")
            | ("list-item", "flow") => Some((DisplayVal::ListItem, "list-item")),
            ("inline", "list-item") | ("list-item", "inline") => {
                Some((DisplayVal::ListItem, "inline list-item"))
            }
            ("flow-root", "list-item") | ("list-item", "flow-root") => {
                Some((DisplayVal::ListItem, "flow-root list-item"))
            }
            ("inline", "ruby") | ("ruby", "inline") => Some((DisplayVal::Inline, "ruby")),
            ("block", "ruby") | ("ruby", "block") => Some((DisplayVal::Block, "block ruby")),
            _ => None,
        },
        [a, b, c] => {
            let mut set = [a.as_str(), b.as_str(), c.as_str()];
            set.sort_unstable();
            match set {
                ["block", "flow", "list-item"] => Some((DisplayVal::ListItem, "list-item")),
                ["flow", "inline", "list-item"] => Some((DisplayVal::ListItem, "inline list-item")),
                ["block", "flow-root", "list-item"] => {
                    Some((DisplayVal::ListItem, "flow-root list-item"))
                }
                ["flow-root", "inline", "list-item"] => {
                    Some((DisplayVal::ListItem, "inline flow-root list-item"))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn is_valid_counter_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "counter" => match args.as_slice() {
            [ident] => is_valid_custom_ident_excluding(ident, &[]),
            [ident, style] => {
                is_valid_custom_ident_excluding(ident, &[]) && is_valid_counter_style(style)
            }
            _ => false,
        },
        "counters" => match args.as_slice() {
            [ident, CssValue::String(_)] => is_valid_custom_ident_excluding(ident, &[]),
            [ident, CssValue::String(_), style] => {
                is_valid_custom_ident_excluding(ident, &[]) && is_valid_counter_style(style)
            }
            _ => false,
        },
        _ => false,
    }
}

/// CSS Content 3 `content` 严格校验：`normal | none | [<content-item>+ [/ <alt-text>]?]`。
fn is_valid_content(v: &CssValue) -> bool {
    if kw(v, &["normal", "none"]) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let slash_pos = items.iter().position(|i| matches!(i, CssValue::Delim('/')));
    let (main_items, alt_items) = if let Some(pos) = slash_pos {
        if pos == 0 || pos + 1 >= items.len() {
            return false;
        }
        if items[pos + 1..]
            .iter()
            .any(|i| matches!(i, CssValue::Delim('/')))
        {
            return false;
        }
        (&items[..pos], Some(&items[pos + 1..]))
    } else {
        (items, None)
    };
    let main_ok = main_items.iter().all(|i| {
        matches!(i, CssValue::String(_))
            || kw(
                i,
                &[
                    "open-quote",
                    "close-quote",
                    "no-open-quote",
                    "no-close-quote",
                ],
            )
            || is_valid_counter_fn(i)
            || is_full_cascade_image_value(i)
    });
    if !main_ok {
        return false;
    }
    alt_items.is_none_or(|alts| {
        alts.iter()
            .all(|i| matches!(i, CssValue::String(_)) || is_valid_counter_fn(i))
    })
}
