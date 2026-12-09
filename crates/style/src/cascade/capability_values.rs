//! S01 能力矩阵的属性值级、简写分量与规则条件校验。
//!
//! 本模块对 [`super::capability::CapabilityMatrix::CURRENT`] 放行的全部 S01 标准属性执行
//! 闭默认（fail-closed）值文法校验，确保不会有 S01 渲染器无法表达的简写分量、多值列表、
//! 枚举外关键字或类型错误值绕过解析期门禁。

use zenui_css::value::{CssColor, CssValue, ListSeparator};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{CalcExpected, check_calc_type};
pub(super) use super::capability_calc::{
    is_angle_unit, is_angle_value, is_length_percentage, is_length_unit, is_length_value,
    is_non_negative_length_percentage, is_non_negative_length_value, is_time_unit,
};
use super::capability_paint::{
    check_s01_animation, check_s01_background, check_s01_border_color, check_s01_border_radius,
    check_s01_border_width_list, check_s01_box_shadow, check_s01_grid_placement,
    check_s01_grid_tracks, check_s01_rotate, check_s01_scale, check_s01_stroke_shorthand,
    check_s01_stroke_style_only, check_s01_transform, check_s01_transition_duration,
    check_s01_transition_property, check_s01_transition_shorthand, check_s01_transition_timing,
    check_s01_translate,
};
use super::property::StandardProperty;

pub(super) fn unsupported(
    prop_name: &str,
    raw_value: &str,
    reason: &'static str,
    suggestion: &'static str,
) -> CapabilityError {
    CapabilityError::new(
        format!("{prop_name}: {raw_value}"),
        CapabilityStatus::Unsupported { reason, suggestion },
    )
}

pub(super) fn deferred(
    prop_name: &str,
    raw_value: &str,
    step: &'static str,
    reason: &'static str,
    suggestion: Option<&'static str>,
) -> CapabilityError {
    CapabilityError::new(
        format!("{prop_name}: {raw_value}"),
        CapabilityStatus::Deferred {
            step,
            reason,
            suggestion,
        },
    )
}

pub(super) fn as_ident_lower(v: &CssValue) -> Option<String> {
    match v {
        CssValue::Ident(s) => Some(s.to_ascii_lowercase()),
        _ => None,
    }
}

pub(super) fn space_items(v: &CssValue) -> Option<&[CssValue]> {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => Some(items.as_slice()),
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
        | CssValue::Empty => None,
        other => Some(std::slice::from_ref(other)),
    }
}

fn is_color_num_pct_channel(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(v, CssValue::Calc(expr) if check_calc_type(expr, CalcExpected::NumberPercentage, true))
        || matches!(v, CssValue::Var { .. })
        || as_ident_lower(v).as_deref() == Some("none")
}

fn is_color_angle_num_channel(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Dimension { value, unit } if value.is_finite() && is_angle_unit(unit))
        || matches!(v, CssValue::Calc(expr) if check_calc_type(expr, CalcExpected::Angle, true) || check_calc_type(expr, CalcExpected::Number, true))
        || matches!(v, CssValue::Var { .. })
        || as_ident_lower(v).as_deref() == Some("none")
}

fn check_three_channel_fn(
    args: &[CssValue],
    c1: fn(&CssValue) -> bool,
    c2: fn(&CssValue) -> bool,
    c3: fn(&CssValue) -> bool,
) -> bool {
    let [single] = args else {
        return false;
    };
    let Some(items) = space_items(single) else {
        return false;
    };
    match items {
        [a, b, c] => c1(a) && c2(b) && c3(c),
        [a, b, c, CssValue::Delim('/'), alpha] => {
            c1(a) && c2(b) && c3(c) && is_color_num_pct_channel(alpha)
        }
        _ => false,
    }
}

pub(super) fn is_color_value(v: &CssValue) -> bool {
    let check_opt_alpha = |a: Option<&CssValue>| a.is_none_or(is_color_num_pct_channel);
    let check_opt_mix_pct = |p: Option<&CssValue>| {
        p.is_none_or(|v| {
            matches!(v, CssValue::Percentage(pct) if pct.is_finite())
                || matches!(v, CssValue::Var { .. })
                || matches!(v, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Percentage, true))
        })
    };
    match v {
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            is_color_value(&left.color)
                && is_color_value(&right.color)
                && check_opt_mix_pct(left.percentage.as_ref())
                && check_opt_mix_pct(right.percentage.as_ref())
        }
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            is_color_num_pct_channel(r)
                && is_color_num_pct_channel(g)
                && is_color_num_pct_channel(b)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
            is_color_angle_num_channel(h)
                && is_color_num_pct_channel(s)
                && is_color_num_pct_channel(l)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            is_color_num_pct_channel(l)
                && is_color_num_pct_channel(c)
                && is_color_angle_num_channel(h)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(_) | CssValue::Var { .. } => true,
        CssValue::Function { name, args } => match name.to_ascii_lowercase().as_str() {
            "oklab" | "lab" => check_three_channel_fn(
                args,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
            ),
            "lch" => check_three_channel_fn(
                args,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
                is_color_angle_num_channel,
            ),
            "hwb" => check_three_channel_fn(
                args,
                is_color_angle_num_channel,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
            ),
            "color" => {
                let [single] = args.as_slice() else {
                    return false;
                };
                let Some(items) = space_items(single) else {
                    return false;
                };
                let valid_space = |s: &CssValue| {
                    matches!(
                        as_ident_lower(s).as_deref(),
                        Some(
                            "srgb"
                                | "srgb-linear"
                                | "display-p3"
                                | "a98-rgb"
                                | "prophoto-rgb"
                                | "rec2020"
                                | "xyz"
                                | "xyz-d50"
                                | "xyz-d65"
                        )
                    )
                };
                match items {
                    [space, a, b, c] => {
                        valid_space(space)
                            && is_color_num_pct_channel(a)
                            && is_color_num_pct_channel(b)
                            && is_color_num_pct_channel(c)
                    }
                    [space, a, b, c, CssValue::Delim('/'), alpha] => {
                        valid_space(space)
                            && is_color_num_pct_channel(a)
                            && is_color_num_pct_channel(b)
                            && is_color_num_pct_channel(c)
                            && is_color_num_pct_channel(alpha)
                    }
                    _ => false,
                }
            }
            "light-dark" => args.len() == 2 && is_color_value(&args[0]) && is_color_value(&args[1]),
            _ => false,
        },
        _ => false,
    }
}

pub(super) fn is_border_width_token(v: &CssValue) -> bool {
    is_non_negative_length_value(v)
        || matches!(
            as_ident_lower(v).as_deref(),
            Some("thin" | "medium" | "thick")
        )
}

pub(super) fn is_finite_number(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Calc(expr) if check_calc_type(expr, CalcExpected::Number, true))
        || matches!(v, CssValue::Var { .. })
}

pub(super) fn is_number_or_percentage(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(v, CssValue::Calc(expr) if check_calc_type(expr, CalcExpected::NumberPercentage, true))
        || matches!(v, CssValue::Var { .. })
}

pub(super) fn is_integer_value(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite() && n.fract() == 0.0)
        || matches!(v, CssValue::Calc(expr) if check_calc_type(expr, CalcExpected::Number, true))
        || matches!(v, CssValue::Var { .. })
}

/// 缓动函数在 S01 能力矩阵中的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimingStatus {
    /// S01 支持的连续缓动曲线（关键字、`cubic-bezier(...)` 或 `var(...)`）。
    Supported,
    /// 语法合法的阶跃缓动（`step-start`、`step-end`、`steps(...)`），延后至 S06。
    DeferredSteps,
    /// 非法缓动语法或越界参数。
    Unsupported,
}

pub(super) fn classify_timing_function(v: &CssValue) -> TimingStatus {
    match v {
        CssValue::Var { .. } => TimingStatus::Supported,
        CssValue::Ident(kw) => match kw.to_ascii_lowercase().as_str() {
            "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" => TimingStatus::Supported,
            "step-start" | "step-end" => TimingStatus::DeferredSteps,
            _ => TimingStatus::Unsupported,
        },
        CssValue::Function { name, args } => match name.to_ascii_lowercase().as_str() {
            "cubic-bezier" => {
                if args.len() != 4 || !args.iter().all(is_finite_number) {
                    return TimingStatus::Unsupported;
                }
                for x in [&args[0], &args[2]] {
                    if let CssValue::Number(n) = x
                        && !(0.0..=1.0).contains(n)
                    {
                        return TimingStatus::Unsupported;
                    }
                }
                TimingStatus::Supported
            }
            "steps" => {
                if !(1..=2).contains(&args.len()) {
                    return TimingStatus::Unsupported;
                }
                let count_ok = match &args[0] {
                    CssValue::Number(n) => n.is_finite() && n.fract() == 0.0 && *n >= 1.0,
                    CssValue::Calc(e) => check_calc_type(e, CalcExpected::Number, true),
                    CssValue::Var { .. } => true,
                    _ => false,
                };
                if !count_ok {
                    return TimingStatus::Unsupported;
                }
                if let Some(pos) = args.get(1) {
                    let Some(kw) = as_ident_lower(pos) else {
                        return TimingStatus::Unsupported;
                    };
                    if !matches!(
                        kw.as_str(),
                        "jump-start" | "jump-end" | "jump-none" | "jump-both" | "start" | "end"
                    ) {
                        return TimingStatus::Unsupported;
                    }
                    if kw == "jump-none"
                        && let CssValue::Number(n) = &args[0]
                        && *n < 2.0
                    {
                        return TimingStatus::Unsupported;
                    }
                }
                TimingStatus::DeferredSteps
            }
            _ => TimingStatus::Unsupported,
        },
        _ => TimingStatus::Unsupported,
    }
}

fn check_keyword_allowlist(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    allowed: &[&str],
    reason: &'static str,
    suggestion: &'static str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && allowed.contains(&kw.as_str())
    {
        return Ok(());
    }
    Err(unsupported(prop_name, raw_value, reason, suggestion))
}

fn check_length_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
    allow_auto: bool,
    allow_percent: bool,
    non_negative: bool,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "expected a valid CSS length value",
            "provide 1 to 4 space-separated lengths or percentages",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unexpected number of length components",
            "provide a valid number of CSS length components for this property",
        ));
    }
    for item in items {
        let ok = match (allow_percent, non_negative) {
            (true, true) => is_non_negative_length_percentage(item),
            (true, false) => is_length_percentage(item),
            (false, true) => is_non_negative_length_value(item),
            (false, false) => is_length_value(item),
        } || (allow_auto && as_ident_lower(item).as_deref() == Some("auto"));
        if !ok {
            return Err(unsupported(
                prop_name,
                raw_value,
                if non_negative {
                    "invalid or negative CSS length component"
                } else {
                    "invalid CSS length component"
                },
                "use a CSS length (e.g. `8px`, `1rem`, `50%`, `0`, `calc(...)`) or `var(--...)`",
            ));
        }
    }
    Ok(())
}

/// 对全部 S01 `Supported` 标准属性执行闭默认（fail-closed）值级与简写分量准入检查。
pub(super) fn check_property_value(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let prop_name = prop.css_name();
    // `animation` 对 `var(...)` 只放行 `--animate-spin` 与 `--animate-pulse`，因此先处理。
    if matches!(prop, StandardProperty::Animation) {
        return check_s01_animation(value, raw_value);
    }
    if matches!(value, CssValue::Wide(_) | CssValue::Var { .. }) {
        return Ok(());
    }

    use StandardProperty as P;
    match prop {
        P::Display => check_s01_display(value, raw_value),
        P::Position => check_s01_position(value, raw_value),
        P::ScrollbarWidth => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["auto", "thin", "none"],
            "`scrollbar-width` only accepts `auto`, `thin`, or `none`",
            "use `auto`, `thin`, or `none`",
        ),
        P::ContainerType => check_s01_container_type(prop_name, value, raw_value),
        P::ContainerName => check_s01_container_name(value, raw_value),
        P::Container => check_s01_container_shorthand(value, raw_value),
        P::Cursor => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &[
                "default",
                "text",
                "pointer",
                "grab",
                "grabbing",
                "col-resize",
                "row-resize",
                "not-allowed",
            ],
            "cursor value is outside ZenUI's closed S01 `Cursor` vocabulary",
            "use `default`, `text`, `pointer`, `grab`, `grabbing`, `col-resize`, `row-resize`, or `not-allowed`",
        ),
        P::TextAlign => {
            if as_ident_lower(value).as_deref() == Some("justify") {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S08",
                    "`text-align: justify` lands with typographic justification in step S08",
                    Some("use `start`, `end`, `left`, `right`, or `center` in S01"),
                ));
            }
            check_keyword_allowlist(
                prop_name,
                value,
                raw_value,
                &["start", "end", "left", "right", "center"],
                "unsupported `text-align` value in S01",
                "use `start`, `end`, `left`, `right`, or `center`",
            )
        }
        P::TextWrap | P::TextWrapMode => check_s01_text_wrap(prop_name, value, raw_value),
        P::TextOverflow => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["clip", "ellipsis"],
            "`text-overflow` only accepts `clip` or `ellipsis`",
            "use `clip` or `ellipsis`",
        ),
        P::WhiteSpace => check_s01_white_space(value, raw_value),
        P::WordBreak => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["normal", "break-all", "keep-all"],
            "unsupported `word-break` value in S01",
            "use `normal`, `break-all`, or `keep-all`",
        ),
        P::OverflowWrap => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["normal", "break-word", "anywhere"],
            "unsupported `overflow-wrap` value in S01",
            "use `normal`, `break-word`, or `anywhere`",
        ),
        P::TextDecoration | P::TextDecorationLine => {
            check_s01_text_decoration(prop_name, value, raw_value)
        }
        P::Overflow => check_s01_overflow(prop_name, value, raw_value, 2),
        P::OverflowX | P::OverflowY => check_s01_overflow(prop_name, value, raw_value, 1),
        P::FlexDirection => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["row", "row-reverse", "column", "column-reverse"],
            "invalid `flex-direction` value",
            "use `row`, `row-reverse`, `column`, or `column-reverse`",
        ),
        P::FlexWrap => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["nowrap", "wrap", "wrap-reverse"],
            "invalid `flex-wrap` value",
            "use `nowrap`, `wrap`, or `wrap-reverse`",
        ),
        P::AlignItems => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &[
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "flex-start",
                "flex-end",
                "baseline",
            ],
            "unsupported `align-items` value in S01",
            "use `stretch`, `center`, `start`, `end`, `flex-start`, `flex-end`, or `baseline`",
        ),
        P::JustifyContent => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &[
                "normal",
                "start",
                "end",
                "flex-start",
                "flex-end",
                "center",
                "left",
                "right",
                "space-between",
                "space-around",
                "space-evenly",
                "stretch",
            ],
            "unsupported `justify-content` value in S01",
            "use `flex-start`, `flex-end`, `center`, `space-between`, `space-around`, `space-evenly`, or `stretch`",
        ),
        P::AlignSelf => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &[
                "auto",
                "start",
                "end",
                "flex-start",
                "flex-end",
                "center",
                "stretch",
            ],
            "unsupported `align-self` value in S01",
            "use `auto`, `start`, `end`, `flex-start`, `flex-end`, `center`, or `stretch`",
        ),
        P::GridAutoFlow => check_s01_grid_auto_flow(value, raw_value),
        P::ObjectFit => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["contain", "cover", "fill", "none", "scale-down"],
            "invalid `object-fit` value",
            "use `contain`, `cover`, `fill`, `none`, or `scale-down`",
        ),
        P::ObjectPosition => check_s01_object_position(value, raw_value),
        P::Width | P::Height | P::MinWidth | P::MinHeight => {
            check_s01_size(prop_name, value, raw_value, false)
        }
        P::MaxWidth | P::MaxHeight => check_s01_size(prop_name, value, raw_value, true),
        P::Flex => check_s01_flex(value, raw_value),
        P::FlexGrow | P::FlexShrink => {
            if matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(value, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
            {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "expected a non-negative number",
                    "provide a non-negative number such as `0` or `1`",
                ))
            }
        }
        P::AspectRatio => check_s01_aspect_ratio(value, raw_value),
        P::ZIndex => {
            if as_ident_lower(value).as_deref() == Some("auto") || is_integer_value(value) {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "`z-index` expects an integer or `auto`",
                    "use an integer (e.g. `10`) or `auto`",
                ))
            }
        }
        P::Inset => check_length_list(prop_name, value, raw_value, 4, true, true, false),
        P::InsetInline | P::InsetBlock => {
            check_length_list(prop_name, value, raw_value, 2, true, true, false)
        }
        P::InsetInlineStart
        | P::InsetInlineEnd
        | P::InsetBlockStart
        | P::InsetBlockEnd
        | P::Top
        | P::Right
        | P::Bottom
        | P::Left => check_length_list(prop_name, value, raw_value, 1, true, true, false),
        P::Padding => check_length_list(prop_name, value, raw_value, 4, false, true, true),
        P::PaddingInline | P::PaddingBlock => {
            check_length_list(prop_name, value, raw_value, 2, false, true, true)
        }
        P::PaddingInlineStart
        | P::PaddingInlineEnd
        | P::PaddingBlockStart
        | P::PaddingBlockEnd
        | P::PaddingTop
        | P::PaddingRight
        | P::PaddingBottom
        | P::PaddingLeft => check_length_list(prop_name, value, raw_value, 1, false, true, true),
        P::Gap => check_s01_gap(prop_name, value, raw_value, 2),
        P::ColumnGap | P::RowGap => check_s01_gap(prop_name, value, raw_value, 1),
        P::FontSize => check_length_list(prop_name, value, raw_value, 1, false, true, true),
        P::LineHeight => check_s01_line_height(value, raw_value),
        P::FontWeight => check_s01_font_weight(value, raw_value),
        P::LetterSpacing => {
            if as_ident_lower(value).as_deref() == Some("normal") || is_length_value(value) {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "`letter-spacing` expects a CSS length or `normal`",
                    "use `normal` or a length such as `0.05em`",
                ))
            }
        }
        P::Opacity => {
            if is_number_or_percentage(value) {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "`opacity` expects a number or percentage",
                    "use a number in `0..=1` or a percentage such as `50%`",
                ))
            }
        }
        P::Color | P::BackgroundColor => {
            if is_color_value(value) {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "expected a single CSS color value",
                    "use a hex/named/oklch/rgb/hsl/`color-mix()` color, `currentColor`, or `var(--...)`",
                ))
            }
        }
        P::OutlineColor => {
            if is_color_value(value) || matches!(as_ident_lower(value).as_deref(), Some("auto")) {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "expected a single CSS color value or `auto`",
                    "use `auto`, a hex/named/oklch/rgb/hsl/`color-mix()` color, `currentColor`, or `var(--...)`",
                ))
            }
        }
        P::BorderColor => check_s01_border_color(value, raw_value),
        P::BorderRadius => check_s01_border_radius(value, raw_value),
        P::BorderStyle | P::OutlineStyle => {
            check_s01_stroke_style_only(prop_name, value, raw_value)
        }
        P::Border | P::Outline => check_s01_stroke_shorthand(prop_name, value, raw_value),
        P::BorderWidth => check_s01_border_width_list(prop_name, value, raw_value, 4),
        P::BorderInlineWidth | P::BorderBlockWidth => {
            check_s01_border_width_list(prop_name, value, raw_value, 2)
        }
        P::BorderInlineStartWidth
        | P::BorderInlineEndWidth
        | P::BorderBlockStartWidth
        | P::BorderBlockEndWidth
        | P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::OutlineWidth => check_s01_border_width_list(prop_name, value, raw_value, 1),
        P::OutlineOffset => check_length_list(prop_name, value, raw_value, 1, false, false, false),
        P::StrokeWidth => {
            if is_non_negative_length_percentage(value)
                || matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(value, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
            {
                Ok(())
            } else {
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "`stroke-width` expects a non-negative number, length, or percentage",
                    "use a non-negative numeric or length stroke width such as `2` or `1.5px`",
                ))
            }
        }
        P::Background => check_s01_background(value, raw_value),
        P::BoxShadow => check_s01_box_shadow(value, raw_value),
        P::Transform => check_s01_transform(value, raw_value),
        P::Translate => check_s01_translate(value, raw_value),
        P::Scale => check_s01_scale(value, raw_value),
        P::Rotate => check_s01_rotate(value, raw_value),
        P::TransitionProperty => check_s01_transition_property(value, raw_value),
        P::TransitionDuration => check_s01_transition_duration(value, raw_value),
        P::TransitionTimingFunction => check_s01_transition_timing(value, raw_value),
        P::Transition => check_s01_transition_shorthand(value, raw_value),
        P::GridColumn | P::GridRow => check_s01_grid_placement(prop_name, value, raw_value, true),
        P::GridColumnStart | P::GridColumnEnd | P::GridRowStart | P::GridRowEnd => {
            check_s01_grid_placement(prop_name, value, raw_value, false)
        }
        P::GridTemplateColumns | P::GridTemplateRows => {
            check_s01_grid_tracks(prop_name, value, raw_value, true)
        }
        P::GridAutoColumns | P::GridAutoRows => {
            check_s01_grid_tracks(prop_name, value, raw_value, false)
        }
        // 所有 S01 `Supported` 标准属性都必须在上方显式校验；此处闭默认拒绝，防止后续步骤遗漏值校验器。
        _ => Err(unsupported(
            prop_name,
            raw_value,
            "missing S01 value validator for property",
            "register an explicit value validator in the S01 capability matrix",
        )),
    }
}

fn check_s01_display(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "flex" | "grid" | "none") {
            return Ok(());
        }
        if matches!(kw.as_str(), "block" | "flow-root") {
            return Err(deferred(
                "display",
                raw_value,
                "S02",
                "`display: block` and `display: flow-root` land with the S02 block-flow box model",
                Some("use `display: flex`, `display: grid`, or `display: none` in S01"),
            ));
        }
        if kw == "-webkit-box" {
            return Err(deferred(
                "display",
                raw_value,
                "S03",
                "`display: -webkit-box` line clamping (`line-clamp-*`) lands with extended typography in step S03",
                Some("use `truncate` or `display: flex` in S01"),
            ));
        }
    }
    Err(unsupported(
        "display",
        raw_value,
        "ZenUI S01 only supports `display: flex`, `grid`, or `none` (inline/table/multi-keyword display modes are unsupported)",
        "use `display: flex` (with `w-fit` for shrink-to-content inline-flex replacements), `display: grid`, or `display: none`",
    ))
}

fn check_s01_position(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "static" | "relative" | "absolute") {
            return Ok(());
        }
        if matches!(kw.as_str(), "fixed" | "sticky") {
            return Err(deferred(
                "position",
                raw_value,
                "S02",
                "`position: fixed` and `position: sticky` are planned for step S02",
                Some("use `position: absolute` inside an `overlay` or `relative` container in S01"),
            ));
        }
    }
    Err(unsupported(
        "position",
        raw_value,
        "unsupported `position` value",
        "use `static`, `relative`, or `absolute`",
    ))
}

fn check_s01_container_type(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "inline-size" | "size") {
            return Ok(());
        }
        if kw == "normal" {
            return Err(deferred(
                prop_name,
                raw_value,
                "S02",
                "`container-type: normal` reset lands in step S02 (S01 supports `inline-size` and `size`)",
                Some("omit `container-type` or use `inline-size` / `size` in S01"),
            ));
        }
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "unsupported `container-type` value in S01",
        "use `inline-size` or `size`",
    ))
}

/// 提取合法的 `<custom-ident>`（包含被属性无关值解析器归类为命名色/系统色/currentColor 的标识符，
/// 如 `field`、`canvas`、`mark`、`red`），同时排除 CSS 全局关键字。
fn as_custom_ident_lower(v: &CssValue) -> Option<String> {
    match v {
        CssValue::Ident(s) => Some(s.to_ascii_lowercase()),
        CssValue::Color(CssColor::Named { name, .. }) => Some(name.to_ascii_lowercase()),
        CssValue::Color(CssColor::System(sys)) => Some(format!("{sys:?}").to_ascii_lowercase()),
        CssValue::Color(CssColor::CurrentColor) => Some("currentcolor".to_owned()),
        _ => None,
    }
}

fn check_s01_container_name(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "container-name",
            raw_value,
            "`container-name` expects `none` or one or more CSS identifiers",
            "use a valid identifier such as `card` or `none`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported(
            "container-name",
            raw_value,
            "`container-name` expects `none` or one or more CSS identifiers",
            "use a valid identifier such as `card` or `none`",
        ));
    }
    for item in items {
        let Some(ident) = as_custom_ident_lower(item) else {
            return Err(unsupported(
                "container-name",
                raw_value,
                "`container-name` expects identifiers",
                "use a valid container identifier such as `card`",
            ));
        };
        if ident == "none" && items.len() > 1 {
            return Err(unsupported(
                "container-name",
                raw_value,
                "`none` cannot be combined with other `container-name` identifiers",
                "use `none` alone or specify custom container identifiers",
            ));
        }
        if matches!(ident.as_str(), "and" | "or" | "not" | "default") {
            return Err(unsupported(
                "container-name",
                raw_value,
                "reserved query keyword cannot be used as a `container-name`",
                "choose a container name other than `and`, `or`, `not`, or `default`",
            ));
        }
    }
    Ok(())
}

fn check_s01_container_shorthand(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "container",
            raw_value,
            "invalid `container` shorthand",
            "use `container: <name> / inline-size` or `container-type: inline-size`",
        ));
    };
    if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
        let names = &items[..slash];
        let types = &items[slash + 1..];
        if names.is_empty() || types.len() != 1 {
            return Err(unsupported(
                "container",
                raw_value,
                "`container` shorthand requires `<name> / <type>`",
                "use `container: card / inline-size`",
            ));
        }
        let name_val = if names.len() == 1 {
            names[0].clone()
        } else {
            CssValue::List {
                separator: ListSeparator::Space,
                items: names.to_vec(),
            }
        };
        check_s01_container_name(&name_val, raw_value)?;
        return check_s01_container_type("container", &types[0], raw_value);
    }
    // CSS Containment Level 3：`container: <name>` 省略 `/ <type>` 时等价于把 `container-type`
    // 重置为 `normal`，因此合法容器名在 S01 属于 S02 延后项而非 `container-type`。
    check_s01_container_name(value, raw_value)?;
    Err(deferred(
        "container",
        raw_value,
        "S02",
        "omitting `/ <container-type>` in `container` resets `container-type` to `normal`, which lands in step S02",
        Some("use `container: <name> / inline-size` or `container-type: inline-size` in S01"),
    ))
}

fn check_s01_text_wrap(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let is_mode_only = prop_name == "text-wrap-mode";
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "wrap" | "nowrap") || (!is_mode_only && kw == "auto") {
            return Ok(());
        }
        if !is_mode_only && matches!(kw.as_str(), "balance" | "pretty" | "stable") {
            return Err(deferred(
                prop_name,
                raw_value,
                "S08",
                "typographic line wrapping styles (`balance`/`pretty`/`stable`) land in step S08",
                Some("use `text-wrap: wrap`, `nowrap`, or `auto` until S08"),
            ));
        }
    }
    if !is_mode_only
        && let Some(items) = space_items(value)
        && items.len() == 2
    {
        let k0 = as_ident_lower(&items[0]);
        let k1 = as_ident_lower(&items[1]);
        let is_mode = |k: Option<&str>| matches!(k, Some("wrap" | "nowrap"));
        let is_deferred_style =
            |k: Option<&str>| matches!(k, Some("balance" | "pretty" | "stable"));
        if (is_mode(k0.as_deref()) && k1.as_deref() == Some("auto"))
            || (k0.as_deref() == Some("auto") && is_mode(k1.as_deref()))
        {
            return Ok(());
        }
        if (is_mode(k0.as_deref()) && is_deferred_style(k1.as_deref()))
            || (is_deferred_style(k0.as_deref()) && is_mode(k1.as_deref()))
        {
            return Err(deferred(
                prop_name,
                raw_value,
                "S08",
                "typographic line wrapping styles (`balance`/`pretty`/`stable`) land in step S08",
                Some("use `text-wrap: wrap`, `nowrap`, or `auto` until S08"),
            ));
        }
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "unsupported `text-wrap` value in S01",
        "use `wrap`, `nowrap`, or `auto`",
    ))
}

fn check_s01_text_decoration(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "none" | "underline" | "line-through") {
            return Ok(());
        }
        if matches!(kw.as_str(), "overline" | "blink") {
            return Err(deferred(
                prop_name,
                raw_value,
                "S03",
                "`overline` and `blink` text decorations land in step S03 (S01 supports `none`, `underline`, and `line-through`)",
                Some("use `underline`, `line-through`, or `none` in S01"),
            ));
        }
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unsupported `text-decoration` value in S01",
            "use `none`, `underline`, or `line-through`",
        ));
    };
    if prop_name == "text-decoration-line" {
        if items.len() > 1 {
            let mut seen = [false; 4];
            let valid_lines = items.iter().all(|it| {
                if matches!(it, CssValue::Var { .. }) {
                    return true;
                }
                let idx = match as_ident_lower(it).as_deref() {
                    Some("underline") => 0,
                    Some("overline") => 1,
                    Some("line-through") => 2,
                    Some("blink") => 3,
                    _ => return false,
                };
                let dup = seen[idx];
                seen[idx] = true;
                !dup
            });
            if valid_lines {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S03",
                    "multi-line `text-decoration-line` combinations land in step S03 (S01 supports single `none`, `underline`, or `line-through`)",
                    Some("use a single `underline`, `line-through`, or `none` value in S01"),
                ));
            }
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `text-decoration-line` value",
            "use `none`, `underline`, or `line-through`",
        ));
    }

    // `text-decoration` 简写按槽位唯一性校验（不重复的 line 关键字或单个 `none`、至多一个 style/color/thickness）。
    let mut seen_lines = [false; 4];
    let mut saw_none = false;
    let mut saw_style = false;
    let mut saw_color = false;
    let mut saw_thickness = false;
    for it in items {
        if matches!(it, CssValue::Var { .. }) {
            continue;
        }
        if let Some(kw) = as_ident_lower(it) {
            match kw.as_str() {
                "none" => {
                    if saw_none || seen_lines.iter().any(|&b| b) {
                        return Err(unsupported(
                            prop_name,
                            raw_value,
                            "`none` cannot combine with other line keywords in `text-decoration`",
                            "use `none`, `underline`, or `line-through`",
                        ));
                    }
                    saw_none = true;
                    continue;
                }
                "underline" | "overline" | "line-through" | "blink" => {
                    let idx = match kw.as_str() {
                        "underline" => 0,
                        "overline" => 1,
                        "line-through" => 2,
                        "blink" => 3,
                        _ => unreachable!(),
                    };
                    if saw_none || seen_lines[idx] {
                        return Err(unsupported(
                            prop_name,
                            raw_value,
                            "duplicate or conflicting line keyword in `text-decoration`",
                            "use `none`, `underline`, or `line-through`",
                        ));
                    }
                    seen_lines[idx] = true;
                    continue;
                }
                "solid" | "double" | "dotted" | "dashed" | "wavy" => {
                    if saw_style {
                        return Err(unsupported(
                            prop_name,
                            raw_value,
                            "duplicate style keyword in `text-decoration`",
                            "specify at most one decoration style",
                        ));
                    }
                    saw_style = true;
                    continue;
                }
                "auto" | "from-font" => {
                    if saw_thickness {
                        return Err(unsupported(
                            prop_name,
                            raw_value,
                            "duplicate thickness component in `text-decoration`",
                            "specify at most one decoration thickness",
                        ));
                    }
                    saw_thickness = true;
                    continue;
                }
                _ => {}
            }
        }
        if !saw_color && is_color_value(it) {
            saw_color = true;
            continue;
        }
        if !saw_thickness && is_non_negative_length_percentage(it) {
            saw_thickness = true;
            continue;
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "unsupported `text-decoration` value in S01",
            "use `none`, `underline`, or `line-through`",
        ));
    }
    Err(deferred(
        prop_name,
        raw_value,
        "S03",
        "multi-line and styled/colored/thick `text-decoration` shorthands land in step S03 (S01 supports single `none`, `underline`, or `line-through`)",
        Some("use a single `underline`, `line-through`, or `none` value in S01"),
    ))
}

fn check_s01_overflow(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `overflow` value",
            "use `visible`, `hidden`, `scroll`, or `auto`",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unexpected number of `overflow` keywords",
            "use 1 or 2 values from `visible`, `hidden`, `scroll`, `auto`",
        ));
    }
    let mut saw_clip = false;
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        match as_ident_lower(item).as_deref() {
            Some("visible" | "hidden" | "scroll" | "auto") => {}
            Some("clip") => saw_clip = true,
            _ => {
                return Err(unsupported(
                    prop_name,
                    raw_value,
                    "unsupported `overflow` value",
                    "use `visible`, `hidden`, `scroll`, or `auto`",
                ));
            }
        }
    }
    if saw_clip {
        return Err(deferred(
            prop_name,
            raw_value,
            "S02",
            "`overflow: clip` lands in step S02 (S01 supports `visible`, `hidden`, `scroll`, and `auto`)",
            Some("use `overflow: hidden` in S01"),
        ));
    }
    Ok(())
}

fn check_s01_grid_auto_flow(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "grid-auto-flow",
            raw_value,
            "invalid `grid-auto-flow` value",
            "use `row`, `column`, `dense`, `row dense`, or `column dense`",
        ));
    };
    let kws: Vec<Option<String>> = items.iter().map(as_ident_lower).collect();
    let ok = match kws.as_slice() {
        [Some(a)] => matches!(a.as_str(), "row" | "column" | "dense"),
        [Some(a), Some(b)] => {
            (matches!(a.as_str(), "row" | "column") && b == "dense")
                || (a == "dense" && matches!(b.as_str(), "row" | "column"))
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(unsupported(
            "grid-auto-flow",
            raw_value,
            "invalid `grid-auto-flow` value",
            "use `row`, `column`, `dense`, `row dense`, or `column dense`",
        ))
    }
}

fn check_s01_white_space(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "normal" | "nowrap") {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "pre" | "pre-line" | "pre-wrap" | "break-spaces"
        ) {
            return Err(deferred(
                "white-space",
                raw_value,
                "S03",
                "whitespace-preserving modes (`pre`, `pre-line`, `pre-wrap`, `break-spaces`) land in step S03 (S01 supports `normal` and `nowrap`)",
                Some("use `white-space: normal` or `white-space: nowrap` in S01"),
            ));
        }
    }
    Err(unsupported(
        "white-space",
        raw_value,
        "unsupported `white-space` value in S01",
        "use `normal` or `nowrap`",
    ))
}

fn check_s01_object_position(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "object-position",
            raw_value,
            "invalid `object-position` value",
            "use 1 or 2 alignment keywords (`left`, `right`, `top`, `bottom`, `center`)",
        ));
    };
    if items.is_empty() || items.len() > 2 {
        return Err(unsupported(
            "object-position",
            raw_value,
            "`object-position` supports 1 or 2 alignment keywords in S01",
            "use `center`, `top`, `bottom`, `left`, `right`, or a valid horizontal+vertical pair",
        ));
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Axis {
        Horiz,
        Vert,
        Center,
        Dynamic,
    }
    let classify = |v: &CssValue| -> Option<Axis> {
        if matches!(v, CssValue::Var { .. }) {
            return Some(Axis::Dynamic);
        }
        match as_ident_lower(v).as_deref() {
            Some("left" | "right") => Some(Axis::Horiz),
            Some("top" | "bottom") => Some(Axis::Vert),
            Some("center") => Some(Axis::Center),
            _ => None,
        }
    };
    match items {
        [a] if classify(a).is_some() => Ok(()),
        [a, b] => match (classify(a), classify(b)) {
            (Some(Axis::Horiz), Some(Axis::Horiz)) | (Some(Axis::Vert), Some(Axis::Vert)) => {
                Err(unsupported(
                    "object-position",
                    raw_value,
                    "`object-position` cannot pair two keywords on the same axis",
                    "pair one horizontal keyword (`left`/`right`) with one vertical keyword (`top`/`bottom`) or `center`",
                ))
            }
            (Some(_), Some(_)) => Ok(()),
            _ => Err(unsupported(
                "object-position",
                raw_value,
                "unsupported `object-position` component in S01",
                "use `left`, `right`, `top`, `bottom`, or `center`",
            )),
        },
        _ => Err(unsupported(
            "object-position",
            raw_value,
            "unsupported `object-position` component in S01",
            "use `left`, `right`, `top`, `bottom`, or `center`",
        )),
    }
}

fn check_s01_size(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    allow_none: bool,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if kw == "auto" && !allow_none {
            return Ok(());
        }
        if kw == "none" && allow_none {
            return Ok(());
        }
        if matches!(kw.as_str(), "min-content" | "max-content" | "fit-content") {
            return Err(deferred(
                prop_name,
                raw_value,
                "S02",
                "intrinsic sizing keywords (`min-content`, `max-content`, `fit-content`) land in step S02",
                Some("use an explicit length, percentage, `calc(...)`, or `auto` in S01"),
            ));
        }
    }
    if is_non_negative_length_percentage(value) {
        return Ok(());
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "invalid CSS sizing value",
        "use a CSS length, percentage, `calc(...)`, `var(--...)`, or `auto`/`none`",
    ))
}

fn check_s01_flex(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0) {
        return Ok(());
    }
    if as_ident_lower(value).as_deref() == Some("auto") {
        return Err(deferred(
            "flex",
            raw_value,
            "S02",
            "`flex: auto` sets `flex-basis: auto` which lands with `flex-basis` in step S02",
            Some("use `flex: 1`, `flex: none`, or `flex-grow`/`flex-shrink` in S01"),
        ));
    }
    if let Some(items) = space_items(value) {
        let is_zero_basis = |v: &CssValue| {
            matches!(v, CssValue::Number(n) if *n == 0.0)
                || matches!(v, CssValue::Percentage(p) if *p == 0.0)
                || matches!(v, CssValue::Dimension { value, unit } if *value == 0.0 && is_length_unit(unit))
        };
        let is_flex1 = items.len() == 3
            && matches!(items[0], CssValue::Number(g) if g.is_finite() && g >= 0.0)
            && matches!(items[1], CssValue::Number(s) if s.is_finite() && s >= 0.0)
            && is_zero_basis(&items[2]);
        let is_flex_none = items.len() == 3
            && matches!(items[0], CssValue::Number(g) if g == 0.0)
            && matches!(items[1], CssValue::Number(s) if s == 0.0)
            && as_ident_lower(&items[2]).as_deref() == Some("auto");
        if is_flex1 || is_flex_none {
            return Ok(());
        }
        let is_non_neg_num = |v: &CssValue| {
            matches!(v, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(v, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
                || matches!(v, CssValue::Var { .. })
        };
        let is_basis = |v: &CssValue| {
            is_non_negative_length_percentage(v)
                || matches!(
                    as_ident_lower(v).as_deref(),
                    Some("auto" | "content" | "min-content" | "max-content" | "fit-content")
                )
        };
        let is_valid_multi_flex = match items {
            [a] => is_basis(a),
            [a, b] => {
                (is_non_neg_num(a) && (is_non_neg_num(b) || is_basis(b)))
                    || (is_basis(a) && is_non_neg_num(b))
            }
            [a, b, c] => {
                (is_non_neg_num(a) && is_non_neg_num(b) && is_basis(c))
                    || (is_basis(a) && is_non_neg_num(b) && is_non_neg_num(c))
            }
            _ => false,
        };
        if is_valid_multi_flex {
            return Err(deferred(
                "flex",
                raw_value,
                "S02",
                "multi-value `flex` shorthands with explicit or `auto` `flex-basis` land in step S02",
                Some(
                    "use `flex: 1`, `flex: none`, or `flex-grow`/`flex-shrink` with `width` in S01",
                ),
            ));
        }
    }
    Err(unsupported(
        "flex",
        raw_value,
        "invalid `flex` shorthand value",
        "use `flex: 1`, `flex: none`, or `flex-grow`/`flex-shrink`",
    ))
}

fn check_s01_aspect_ratio(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("auto")
        || matches!(value, CssValue::Number(n) if n.is_finite() && *n > 0.0)
        || matches!(
            value,
            CssValue::Ratio {
                numerator,
                denominator
            } if numerator.is_finite() && denominator.is_finite() && *numerator > 0.0 && *denominator > 0.0
        )
        || matches!(value, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
    {
        return Ok(());
    }
    Err(unsupported(
        "aspect-ratio",
        raw_value,
        "`aspect-ratio` expects `auto`, a positive number, or `numerator / denominator`",
        "use `auto`, `1 / 1`, or `16 / 9`",
    ))
}

fn check_s01_gap(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `gap` value",
            "use `normal` or 1–2 CSS lengths/percentages",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unexpected number of `gap` values",
            "provide 1 or 2 CSS lengths/percentages",
        ));
    }
    for item in items {
        if as_ident_lower(item).as_deref() == Some("normal")
            || is_non_negative_length_percentage(item)
        {
            continue;
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `gap` length component",
            "use a non-negative CSS length, percentage, `calc(...)`, or `normal`",
        ));
    }
    Ok(())
}

fn check_s01_line_height(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("normal")
        || is_non_negative_length_percentage(value)
        || matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
        || matches!(value, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
    {
        return Ok(());
    }
    Err(unsupported(
        "line-height",
        raw_value,
        "`line-height` expects `normal`, a non-negative number, length, or percentage",
        "use `normal`, a unitless ratio (e.g. `1.5`), or a length (e.g. `24px`)",
    ))
}

fn check_s01_font_weight(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if matches!(
        as_ident_lower(value).as_deref(),
        Some("normal" | "bold" | "bolder" | "lighter")
    ) || matches!(value, CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n))
        || matches!(value, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
    {
        return Ok(());
    }
    Err(unsupported(
        "font-weight",
        raw_value,
        "`font-weight` expects `normal`, `bold`, `bolder`, `lighter`, or a weight in `1..=1000`",
        "use `normal`, `bold`, or a numeric weight such as `500` or `600`",
    ))
}
