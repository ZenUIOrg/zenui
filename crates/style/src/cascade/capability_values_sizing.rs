//! S01/S02 能力矩阵的尺寸、弹性、网格模板、对齐简写与字体/配色校验。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::CapabilityError;
use super::capability_calc::{
    as_ident_lower, eval_const_number, function_first_arg_numbers_are_integers,
    is_finite_calc_number, is_non_negative_length_percentage, space_items,
};
use super::capability_values::{check_property_value, unsupported};
use super::property::StandardProperty;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SizeKind {
    Primary,
    Min,
    Max,
    FlexBasis,
}

pub(super) fn check_s01_size(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    kind: SizeKind,
) -> Result<(), CapabilityError> {
    let allow_none = kind == SizeKind::Max;
    let allow_content = kind == SizeKind::FlexBasis;
    let allow_intrinsic = matches!(kind, SizeKind::Primary | SizeKind::FlexBasis);
    if let Some(kw) = as_ident_lower(value) {
        if kw == "auto" && !allow_none {
            return Ok(());
        }
        if kw == "none" && allow_none {
            return Ok(());
        }
        if kw == "content" && allow_content {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "min-content" | "max-content" | "fit-content" | "stretch"
        ) {
            if allow_intrinsic {
                return Ok(());
            }
            return Err(unsupported!(
                prop_name,
                raw_value,
                "intrinsic sizing keywords (`min-content`, `max-content`, `fit-content`, `stretch`) are not supported on `min-*`/`max-*` limits by the Taffy 0.15 layout model",
                "use an explicit length, percentage, `calc(...)`, or `auto`/`none` on `min-*`/`max-*`, and apply intrinsic sizing keywords on `width`/`height`/`inline-size`/`block-size`/`flex-basis`",
            ));
        }
    }
    if is_non_negative_length_percentage(value) {
        return Ok(());
    }
    if super::calc_size::is_valid_calc_size_for_prop(
        value,
        !allow_none,
        allow_content,
        !allow_content,
    ) {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`calc-size()` intrinsic sizing calculation is outside ZenUI's desktop layout model",
            "use an explicit length, percentage, `calc(...)`, `min-content`, `max-content`, `fit-content`, `stretch`, or `auto`/`none`",
        ));
    }
    Err(unsupported!(
        prop_name,
        raw_value,
        "invalid CSS sizing value",
        "use a CSS length, percentage, `calc(...)`, `var(--...)`, or a supported sizing keyword",
    ))
}

pub(super) fn check_s01_flex(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if matches!(as_ident_lower(value).as_deref(), Some("none" | "auto")) {
        return Ok(());
    }
    if matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
    {
        return Ok(());
    }
    if let Some(items) = space_items(value) {
        let is_non_neg_num = |v: &CssValue| {
            matches!(v, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(v, CssValue::Calc(e) if is_finite_calc_number(e))
                || matches!(v, CssValue::Var { .. })
        };
        let is_basis = |v: &CssValue| {
            is_non_negative_length_percentage(v)
                || matches!(
                    as_ident_lower(v).as_deref(),
                    Some(
                        "auto"
                            | "content"
                            | "min-content"
                            | "max-content"
                            | "fit-content"
                            | "stretch"
                    )
                )
        };
        // CSS Flexbox 1：前置 `<flex-basis>` 不允许无单位数字（如 `flex: 0 1 1` 非法）；
        // 纯数值 `calc()`（如 `flex: calc(0) 1 1`）已由 `is_basis` 拒绝，同时放行动态 `flex: calc(var(--x)) 1 1`。
        let is_leading_basis = |v: &CssValue| !matches!(v, CssValue::Number(_)) && is_basis(v);
        let is_valid_multi_flex = match items {
            [a] => is_leading_basis(a),
            [a, b] => {
                (is_non_neg_num(a) && (is_non_neg_num(b) || is_basis(b)))
                    || (is_leading_basis(a) && is_non_neg_num(b))
            }
            [a, b, c] => {
                (is_non_neg_num(a) && is_non_neg_num(b) && is_basis(c))
                    || (is_leading_basis(a) && is_non_neg_num(b) && is_non_neg_num(c))
            }
            _ => false,
        };
        if is_valid_multi_flex {
            return Ok(());
        }
    }
    Err(unsupported!(
        "flex",
        raw_value,
        "invalid `flex` shorthand value",
        "use `none`, `auto`, a non-negative grow factor, or `<flex-grow> [<flex-shrink>] [<flex-basis>]`",
    ))
}

pub(super) fn check_s01_aspect_ratio(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let is_positive_num = |v: &CssValue| {
        matches!(v, CssValue::Number(n) if n.is_finite() && *n > 0.0)
            || matches!(
                v,
                CssValue::Calc(e)
                    if is_finite_calc_number(e) && eval_const_number(e).is_none_or(|n| n > 0.0)
            )
            || matches!(v, CssValue::Var { .. })
    };
    let is_ratio_slice = |slice: &[CssValue]| match slice {
        [
            CssValue::Ratio {
                numerator,
                denominator,
            },
        ] => {
            numerator.is_finite()
                && denominator.is_finite()
                && *numerator > 0.0
                && *denominator > 0.0
        }
        [single] => is_positive_num(single),
        [num, CssValue::Delim('/'), den] => is_positive_num(num) && is_positive_num(den),
        _ => false,
    };
    if as_ident_lower(value).as_deref() == Some("auto")
        || matches!(
            value,
            CssValue::Ratio {
                numerator,
                denominator
            } if numerator.is_finite() && denominator.is_finite() && *numerator > 0.0 && *denominator > 0.0
        )
        || space_items(value).is_some_and(is_ratio_slice)
    {
        return Ok(());
    }
    if let Some(items) = space_items(value) {
        let is_auto_and_ratio = match items {
            [first, rest @ ..] if as_ident_lower(first).as_deref() == Some("auto") => {
                is_ratio_slice(rest)
            }
            [rest @ .., last] if as_ident_lower(last).as_deref() == Some("auto") => {
                is_ratio_slice(rest)
            }
            _ => false,
        };
        if is_auto_and_ratio {
            return Ok(());
        }
    }
    Err(unsupported!(
        "aspect-ratio",
        raw_value,
        "`aspect-ratio` expects `auto`, a positive ratio, or `auto <ratio>`",
        "use `auto`, `1 / 1`, `16 / 9`, or `auto 16 / 9`",
    ))
}

pub(super) fn check_s02_place_shorthand(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    first_prop: StandardProperty,
    second_prop: StandardProperty,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid `place-*` shorthand value",
            "provide 1 or 2 alignment keywords",
        ));
    };
    match items {
        [only] => {
            if !matches!(only, CssValue::Var { .. }) {
                check_property_value(first_prop, only, raw_value)?;
                check_property_value(second_prop, only, raw_value)?;
            }
            Ok(())
        }
        [first, second] => {
            if !matches!(first, CssValue::Var { .. }) {
                check_property_value(first_prop, first, raw_value)?;
            }
            if !matches!(second, CssValue::Var { .. }) {
                check_property_value(second_prop, second, raw_value)?;
            }
            Ok(())
        }
        _ => Err(unsupported!(
            prop_name,
            raw_value,
            "`place-*` expects 1 or 2 alignment keywords",
            "provide 1 or 2 supported alignment keywords (e.g. `center`, `start end`)",
        )),
    }
}

pub(super) fn check_s02_font_family(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let entries: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => {
            return Err(unsupported!(
                "font-family",
                raw_value,
                "empty `font-family` list",
                "specify one or more registered or generic font family names",
            ));
        }
        other => std::slice::from_ref(other),
    };
    if !entries.is_empty()
        && entries.iter().all(|entry| {
            super::value::css_value_contains_var(entry)
                || super::shorthand_bg_font::is_valid_single_family_entry(entry)
        })
    {
        Ok(())
    } else {
        Err(unsupported!(
            "font-family",
            raw_value,
            "invalid `font-family` syntax",
            "use comma-separated font family names or generic families (e.g. `\"Inter\", sans-serif`)",
        ))
    }
}

pub(super) fn check_s02_color_scheme(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    if super::decl_validate_fn::eval_color_scheme(value).is_some() {
        Ok(())
    } else {
        Err(unsupported!(
            "color-scheme",
            raw_value,
            "invalid `color-scheme` value",
            "use `normal`, `light`, `dark`, `light dark`, `only light`, or `only dark`",
        ))
    }
}

pub(super) fn check_s02_grid_template_areas(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    if super::shorthand_grid_flex::parse_and_format_grid_template_areas(value).is_some() {
        Ok(())
    } else {
        Err(unsupported!(
            "grid-template-areas",
            raw_value,
            "invalid `grid-template-areas` value (rows must have equal column counts and named areas must be rectangular)",
            "use `none` or equal-width quoted row strings such as `\"a a\" \"b c\"`",
        ))
    }
}

pub(super) fn check_s02_grid_template_or_grid(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
    is_grid: bool,
) -> Result<(), CapabilityError> {
    let prop_name = prop.css_name();
    if !function_first_arg_numbers_are_integers(raw_value, "repeat") {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`repeat()` track count must be a CSS `<integer>` token",
            "use a positive integer such as `repeat(2, 1fr)`",
        ));
    }
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid grid shorthand syntax",
            "use `none`, `<rows> / <columns>`, or area template syntax",
        ));
    };
    let expanded = if is_grid {
        super::shorthand_grid_flex::expand_grid_shorthand(items)
    } else {
        super::shorthand_grid_flex::expand_grid_template(items)
    };
    let Some(decls) = expanded else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid grid shorthand syntax",
            "use `none`, `<rows> / <columns>`, area template strings, or `auto-flow` syntax",
        ));
    };
    for (target, sub_val) in decls {
        let sub_raw = super::shorthand::serialize_css_value_raw(&sub_val);
        check_property_value(target, &sub_val, &sub_raw)?;
    }
    Ok(())
}

pub(super) fn check_s01_gap(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid `gap` value",
            "use `normal` or 1–2 CSS lengths/percentages",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported!(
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
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid `gap` length component",
            "use a non-negative CSS length, percentage, `calc(...)`, or `normal`",
        ));
    }
    Ok(())
}

pub(super) fn check_s01_line_height(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("normal")
        || is_non_negative_length_percentage(value)
        || matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
    {
        return Ok(());
    }
    Err(unsupported!(
        "line-height",
        raw_value,
        "`line-height` expects `normal`, a non-negative number, length, or percentage",
        "use `normal`, a unitless ratio (e.g. `1.5`), or a length (e.g. `24px`)",
    ))
}

pub(super) fn check_s01_font_weight(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(
        as_ident_lower(value).as_deref(),
        Some("normal" | "bold" | "bolder" | "lighter")
    ) || matches!(value, CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n))
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
    {
        return Ok(());
    }
    Err(unsupported!(
        "font-weight",
        raw_value,
        "`font-weight` expects `normal`, `bold`, `bolder`, `lighter`, or a weight in `1..=1000`",
        "use `normal`, `bold`, or a numeric weight such as `500` or `600`",
    ))
}
