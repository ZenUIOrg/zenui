//! 复合 CSS 简写属性（border/outline/flex/background/font/transition/animation 等）展开与记号序列化。

use zenui_css::value::{
    CalcConst, CalcExpr, CalcMathArg, CssValue, CssWideKeyword, ListSeparator, Unit,
};

use super::calc_eval::{EvalQty, eval_css_qty};
use super::capability_calc::{calc_contains_percentage, is_full_cascade_length_unit};
use super::color_eval::color_space_css_name;
use super::decl_validate::dummy_calc_ctx;
use super::property::StandardProperty;
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::{shorthand_targets, space_items};
use super::shorthand_bg_font::wrap_comma_layers;
use super::types::CascadeDirection;

fn is_line_style_ident(v: &CssValue, is_outline: bool) -> bool {
    let CssValue::Ident(s) = v else {
        return false;
    };
    match s.to_ascii_lowercase().as_str() {
        "none" | "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset"
        | "outset" => true,
        "hidden" => !is_outline,
        "auto" => is_outline,
        _ => false,
    }
}

pub(super) fn is_length_unit(unit: &Unit) -> bool {
    is_full_cascade_length_unit(unit)
}

pub(super) fn calc_eval_kind(v: &CssValue) -> Option<EvalQty> {
    if !matches!(v, CssValue::Calc(_)) {
        return None;
    }
    eval_css_qty(v, &dummy_calc_ctx())
}

fn is_border_width_val(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Calc(_) => true,
        CssValue::Number(n) if *n == 0.0 => true,
        CssValue::Ident(s) => {
            matches!(s.to_ascii_lowercase().as_str(), "thin" | "medium" | "thick")
        }
        _ => false,
    }
}

pub(super) fn is_color_val(v: &CssValue) -> bool {
    match v {
        CssValue::Color(_) => true,
        CssValue::Ident(s) => {
            s.eq_ignore_ascii_case("currentcolor")
                || zenui_css::value::lookup_named_color_index(s).is_some()
                || zenui_css::value::SystemColor::from_css(s).is_some()
        }
        CssValue::Function { name, .. } => matches!(
            name.to_ascii_lowercase().as_str(),
            "rgb"
                | "rgba"
                | "hsl"
                | "hsla"
                | "hwb"
                | "lab"
                | "lch"
                | "oklab"
                | "oklch"
                | "color"
                | "color-mix"
                | "light-dark"
        ),
        _ => false,
    }
}

fn is_valid_flex_basis(v: &CssValue, allow_unitless_zero: bool) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => allow_unitless_zero && *n == 0.0,
        CssValue::Calc(_) => calc_eval_kind(v).is_some_and(|q| q.is_length_percentage()),
        CssValue::Ident(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "auto" | "content" | "min-content" | "max-content" | "fit-content" | "stretch"
        ),
        _ => false,
    }
}

fn is_flex_number_val(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Calc(_) => calc_eval_kind(v).is_some_and(|q| q.to_number().is_some()),
        _ => false,
    }
}

pub(super) fn is_length_or_pct_val(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_length_unit(unit),
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => calc_eval_kind(v).is_some_and(|q| q.is_length_percentage()),
        _ => false,
    }
}

pub(super) fn is_non_neg_length_or_pct_val(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => calc_eval_kind(v).is_some_and(|q| q.is_length_percentage()),
        _ => false,
    }
}

/// 按 CSS Box Alignment 3 拆分 1~2 个对齐分量（支持 `safe center`、`first baseline`、`legacy right` 等多记号值）。
pub(crate) fn expand_place_shorthand(
    items: &[CssValue],
    first_prop: StandardProperty,
    second_prop: StandardProperty,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if items.is_empty() || items.len() > 4 {
        return None;
    }
    let first_len = match items.first() {
        Some(CssValue::Ident(s))
            if matches!(
                s.to_ascii_lowercase().as_str(),
                "safe" | "unsafe" | "first" | "last"
            ) =>
        {
            2
        }
        _ => 1,
    };
    if items.len() < first_len {
        return None;
    }
    let first_val = slice_to_css_value(&items[..first_len])?;
    let second_val = if first_len == items.len() {
        let is_baseline_pos = matches!(&first_val, CssValue::Ident(s) if s.eq_ignore_ascii_case("baseline"))
            || matches!(
                &first_val,
                CssValue::List {
                    separator: ListSeparator::Space,
                    items: pair,
                } if matches!(
                    pair.as_slice(),
                    [CssValue::Ident(a), CssValue::Ident(b)]
                        if (a.eq_ignore_ascii_case("first") || a.eq_ignore_ascii_case("last"))
                            && b.eq_ignore_ascii_case("baseline")
                )
            );
        if first_prop == StandardProperty::AlignContent
            && second_prop == StandardProperty::JustifyContent
            && is_baseline_pos
        {
            CssValue::Ident("start".to_owned())
        } else {
            first_val.clone()
        }
    } else {
        slice_to_css_value(&items[first_len..])?
    };
    Some(vec![(first_prop, first_val), (second_prop, second_val)])
}

pub(crate) fn expand_border_shorthand(
    prop: StandardProperty,
    items: &[CssValue],
    dir: CascadeDirection,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if items.is_empty() || items.len() > 3 {
        return None;
    }
    let mut width = None;
    let mut style = None;
    let mut color = None;
    for item in items {
        if style.is_none() && is_line_style_ident(item, false) {
            style = Some(item.clone());
        } else if width.is_none() && is_border_width_val(item) {
            width = Some(item.clone());
        } else if color.is_none() && is_color_val(item) {
            color = Some(item.clone());
        } else {
            return None;
        }
    }
    let w = width.unwrap_or_else(|| CssValue::Ident("medium".to_owned()));
    let s = style.unwrap_or_else(|| CssValue::Ident("none".to_owned()));
    let c = color.unwrap_or(CssValue::Color(zenui_css::value::CssColor::CurrentColor(
        None,
    )));

    let targets = shorthand_targets(prop, dir);
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let name = target.css_name();
        let val = if name.ends_with("-width") {
            w.clone()
        } else if name.ends_with("-style") {
            s.clone()
        } else {
            c.clone()
        };
        out.push((target, val));
    }
    Some(out)
}

pub(crate) fn expand_outline_shorthand(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() || items.len() > 3 {
        return None;
    }
    let mut width = None;
    let mut style = None;
    let mut color = None;
    for item in items {
        if style.is_none() && is_line_style_ident(item, true) {
            style = Some(item.clone());
        } else if width.is_none() && is_border_width_val(item) {
            width = Some(item.clone());
        } else if color.is_none() && is_color_val(item) {
            color = Some(item.clone());
        } else {
            return None;
        }
    }
    Some(vec![
        (
            P::OutlineWidth,
            width.unwrap_or_else(|| CssValue::Ident("medium".to_owned())),
        ),
        (
            P::OutlineStyle,
            style.unwrap_or_else(|| CssValue::Ident("none".to_owned())),
        ),
        (
            P::OutlineColor,
            color.unwrap_or(CssValue::Color(zenui_css::value::CssColor::CurrentColor(
                None,
            ))),
        ),
    ])
}

pub(crate) fn expand_flex_shorthand(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let zero_pct = CssValue::Percentage(0.0);
    let auto = CssValue::Ident("auto".to_owned());
    match items {
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("none") => Some(vec![
            (P::FlexGrow, CssValue::Number(0.0)),
            (P::FlexShrink, CssValue::Number(0.0)),
            (P::FlexBasis, auto),
        ]),
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("auto") => Some(vec![
            (P::FlexGrow, CssValue::Number(1.0)),
            (P::FlexShrink, CssValue::Number(1.0)),
            (P::FlexBasis, auto),
        ]),
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("initial") => Some(vec![
            (P::FlexGrow, CssValue::Number(0.0)),
            (P::FlexShrink, CssValue::Number(1.0)),
            (P::FlexBasis, auto),
        ]),
        [a] => {
            if is_flex_number_val(a) {
                Some(vec![
                    (P::FlexGrow, a.clone()),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, zero_pct),
                ])
            } else if is_valid_flex_basis(a, false) {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(1.0)),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, a.clone()),
                ])
            } else {
                None
            }
        }
        [a, b] => {
            if is_flex_number_val(a) && is_flex_number_val(b) {
                Some(vec![
                    (P::FlexGrow, a.clone()),
                    (P::FlexShrink, b.clone()),
                    (P::FlexBasis, zero_pct),
                ])
            } else if is_flex_number_val(a) && is_valid_flex_basis(b, false) {
                Some(vec![
                    (P::FlexGrow, a.clone()),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, b.clone()),
                ])
            } else if is_valid_flex_basis(a, false) && is_flex_number_val(b) {
                Some(vec![
                    (P::FlexGrow, b.clone()),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, a.clone()),
                ])
            } else {
                None
            }
        }
        [a, b, c] => {
            if is_flex_number_val(a) && is_flex_number_val(b) && is_valid_flex_basis(c, true) {
                Some(vec![
                    (P::FlexGrow, a.clone()),
                    (P::FlexShrink, b.clone()),
                    (P::FlexBasis, c.clone()),
                ])
            } else if is_valid_flex_basis(a, false)
                && is_flex_number_val(b)
                && is_flex_number_val(c)
            {
                Some(vec![
                    (P::FlexGrow, b.clone()),
                    (P::FlexShrink, c.clone()),
                    (P::FlexBasis, a.clone()),
                ])
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(crate) fn expand_grid_line_shorthand(
    items: &[CssValue],
    start_prop: StandardProperty,
    end_prop: StandardProperty,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if items.is_empty() {
        return None;
    }
    let mut slashes = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| matches!(v, CssValue::Delim('/')).then_some(i));
    if let Some(slash) = slashes.next() {
        if slashes.next().is_some() {
            return None;
        }
        let lhs = slice_to_css_value(&items[..slash])?;
        let rhs = slice_to_css_value(&items[slash + 1..])?;
        Some(vec![(start_prop, lhs), (end_prop, rhs)])
    } else {
        let single = slice_to_css_value(items)?;
        // CSS Grid 2：省略 `/` 时若首值为单个 `<custom-ident>`（非 `auto`/`span` 及全局关键字），
        // 则 `end` 复写同一 `<custom-ident>`；其余形态（整数、`span`、`auto`）置为 `auto`。
        let end = match items {
            [item]
                if super::value::extract_custom_ident_excluding(item, &["auto", "span"])
                    .is_some() =>
            {
                single.clone()
            }
            _ => CssValue::Ident("auto".to_owned()),
        };
        Some(vec![(start_prop, single), (end_prop, end)])
    }
}

pub(crate) fn expand_text_decoration(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    let mut lines: Vec<CssValue> = Vec::new();
    let mut seen_line_none = false;
    let mut line_run_closed = false;
    let mut seen_style = false;
    let mut seen_color = false;
    let mut seen_thickness = false;
    let mut style = CssValue::Ident("solid".to_owned());
    let mut color = CssValue::Color(zenui_css::value::CssColor::CurrentColor(None));
    let mut thickness = CssValue::Ident("auto".to_owned());

    for item in items {
        if let CssValue::Ident(s) = item {
            let lower = s.to_ascii_lowercase();
            match lower.as_str() {
                "none" | "spelling-error" | "grammar-error" => {
                    if seen_line_none || !lines.is_empty() || line_run_closed {
                        return None;
                    }
                    seen_line_none = true;
                    lines.push(item.clone());
                }
                "underline" | "overline" | "line-through" | "blink" => {
                    if seen_line_none
                        || line_run_closed
                        || lines.iter().any(
                            |x| matches!(x, CssValue::Ident(k) if k.eq_ignore_ascii_case(&lower)),
                        )
                    {
                        return None;
                    }
                    lines.push(item.clone());
                }
                "solid" | "double" | "dotted" | "dashed" | "wavy" => {
                    if seen_style {
                        return None;
                    }
                    if !lines.is_empty() {
                        line_run_closed = true;
                    }
                    seen_style = true;
                    style = item.clone();
                }
                "auto" | "from-font" => {
                    if seen_thickness {
                        return None;
                    }
                    if !lines.is_empty() {
                        line_run_closed = true;
                    }
                    seen_thickness = true;
                    thickness = item.clone();
                }
                _ if is_color_val(item) => {
                    if seen_color {
                        return None;
                    }
                    if !lines.is_empty() {
                        line_run_closed = true;
                    }
                    seen_color = true;
                    color = item.clone();
                }
                _ => return None,
            }
        } else if is_color_val(item) {
            if seen_color {
                return None;
            }
            if !lines.is_empty() {
                line_run_closed = true;
            }
            seen_color = true;
            color = item.clone();
        } else if is_length_or_pct_val(item) {
            if seen_thickness {
                return None;
            }
            if !lines.is_empty() {
                line_run_closed = true;
            }
            seen_thickness = true;
            thickness = item.clone();
        } else {
            return None;
        }
    }
    let line_val = if lines.is_empty() {
        CssValue::Ident("none".to_owned())
    } else if lines.len() == 1 {
        lines.remove(0)
    } else {
        CssValue::List {
            separator: ListSeparator::Space,
            items: lines,
        }
    };
    Some(vec![
        (P::TextDecorationLine, line_val),
        (P::TextDecorationStyle, style),
        (P::TextDecorationColor, color),
        (P::TextDecorationThickness, thickness),
    ])
}

pub(crate) fn expand_text_wrap(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut mode: Option<&'static str> = None;
    let mut style: Option<&'static str> = None;
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        match s.to_ascii_lowercase().as_str() {
            "wrap" if mode.is_none() => mode = Some("wrap"),
            "nowrap" if mode.is_none() => mode = Some("nowrap"),
            "auto" if style.is_none() => style = Some("auto"),
            "balance" if style.is_none() => style = Some("balance"),
            "pretty" if style.is_none() => style = Some("pretty"),
            "stable" if style.is_none() => style = Some("stable"),
            _ => return None,
        }
    }
    Some(vec![
        (
            P::TextWrapMode,
            CssValue::Ident(mode.unwrap_or("wrap").to_owned()),
        ),
        (
            P::TextWrapStyle,
            CssValue::Ident(style.unwrap_or("auto").to_owned()),
        ),
    ])
}

pub(crate) fn expand_white_space(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if let [CssValue::Ident(s)] = items {
        let legacy = match s.to_ascii_lowercase().as_str() {
            "normal" => Some(("collapse", "wrap")),
            "nowrap" => Some(("collapse", "nowrap")),
            "pre" => Some(("preserve", "nowrap")),
            "pre-wrap" => Some(("preserve", "wrap")),
            "pre-line" => Some(("preserve-breaks", "wrap")),
            "break-spaces" => Some(("break-spaces", "wrap")),
            _ => None,
        };
        if let Some((collapse, mode)) = legacy {
            return Some(vec![
                (P::WhiteSpaceCollapse, CssValue::Ident(collapse.to_owned())),
                (P::TextWrapMode, CssValue::Ident(mode.to_owned())),
            ]);
        }
    }
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut collapse: Option<&'static str> = None;
    let mut mode: Option<&'static str> = None;
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        match s.to_ascii_lowercase().as_str() {
            "collapse" if collapse.is_none() => collapse = Some("collapse"),
            "preserve" if collapse.is_none() => collapse = Some("preserve"),
            "preserve-breaks" if collapse.is_none() => collapse = Some("preserve-breaks"),
            "preserve-spaces" if collapse.is_none() => collapse = Some("preserve-spaces"),
            "break-spaces" if collapse.is_none() => collapse = Some("break-spaces"),
            "wrap" if mode.is_none() => mode = Some("wrap"),
            "nowrap" if mode.is_none() => mode = Some("nowrap"),
            _ => return None,
        }
    }
    Some(vec![
        (
            P::WhiteSpaceCollapse,
            CssValue::Ident(collapse.unwrap_or("collapse").to_owned()),
        ),
        (
            P::TextWrapMode,
            CssValue::Ident(mode.unwrap_or("wrap").to_owned()),
        ),
    ])
}

fn is_timing_fn_value(v: &CssValue) -> bool {
    match v {
        CssValue::Function { name, .. } => matches!(
            name.to_ascii_lowercase().as_str(),
            "cubic-bezier" | "steps" | "linear"
        ),
        CssValue::Ident(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "ease" | "linear" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end"
        ),
        _ => false,
    }
}

pub(crate) fn expand_transition_shorthand(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut props = Vec::with_capacity(layers.len());
    let mut durs = Vec::with_capacity(layers.len());
    let mut timings = Vec::with_capacity(layers.len());
    let mut delays = Vec::with_capacity(layers.len());
    let mut behaviors = Vec::with_capacity(layers.len());
    let allow_none = layers.len() == 1;
    for layer in layers {
        let (p, d, t, dl, b) = parse_single_transition(&space_items(layer), allow_none)?;
        props.push(p);
        durs.push(d);
        timings.push(t);
        delays.push(dl);
        behaviors.push(b);
    }
    Some(vec![
        (P::TransitionProperty, wrap_comma_layers(props)),
        (P::TransitionDuration, wrap_comma_layers(durs)),
        (P::TransitionTimingFunction, wrap_comma_layers(timings)),
        (P::TransitionDelay, wrap_comma_layers(delays)),
        (P::TransitionBehavior, wrap_comma_layers(behaviors)),
    ])
}

fn parse_single_transition(
    items: &[CssValue],
    allow_none: bool,
) -> Option<(CssValue, CssValue, CssValue, CssValue, CssValue)> {
    if items.is_empty() {
        return None;
    }
    let mut prop = CssValue::Ident("all".to_owned());
    let mut dur = CssValue::Dimension {
        value: 0.0,
        unit: Unit::S,
    };
    let mut delay = CssValue::Dimension {
        value: 0.0,
        unit: Unit::S,
    };
    let mut timing = CssValue::Ident("ease".to_owned());
    let mut behavior = CssValue::Ident("normal".to_owned());
    let mut seen_dur = false;
    let mut seen_delay = false;
    let mut seen_timing = false;
    let mut seen_behavior = false;
    let mut seen_prop = false;

    for item in items {
        match item {
            CssValue::Dimension {
                value,
                unit: Unit::S | Unit::Ms,
            } if value.is_finite() => {
                // CSS Transitions 1 `<time [0s,∞]> || <time>`：负字面量无法匹配 duration，
                // 仅能落入 delay 槽位（对齐 Chrome 158 与 `capability_motion`）。
                if *value < 0.0 {
                    if seen_delay {
                        return None;
                    }
                    seen_delay = true;
                    delay = item.clone();
                } else if !seen_dur {
                    seen_dur = true;
                    dur = item.clone();
                } else if !seen_delay {
                    seen_delay = true;
                    delay = item.clone();
                } else {
                    return None;
                }
            }
            CssValue::Calc(_) if matches!(calc_eval_kind(item), Some(EvalQty::Ms(_))) => {
                if !seen_dur {
                    seen_dur = true;
                    dur = item.clone();
                } else if !seen_delay {
                    seen_delay = true;
                    delay = item.clone();
                } else {
                    return None;
                }
            }
            _ if !seen_timing && is_timing_fn_value(item) => {
                seen_timing = true;
                timing = item.clone();
            }
            CssValue::Ident(s)
                if !seen_behavior
                    && (s.eq_ignore_ascii_case("normal")
                        || s.eq_ignore_ascii_case("allow-discrete")) =>
            {
                seen_behavior = true;
                behavior = item.clone();
            }
            _ if super::value::extract_custom_ident_excluding(
                item,
                if allow_none { &[] } else { &["none"] },
            )
            .is_some() =>
            {
                if seen_prop {
                    return None;
                }
                seen_prop = true;
                prop = item.clone();
            }
            _ => return None,
        }
    }
    Some((prop, dur, timing, delay, behavior))
}

pub(crate) fn expand_animation_shorthand(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut names = Vec::with_capacity(layers.len());
    let mut durs = Vec::with_capacity(layers.len());
    let mut timings = Vec::with_capacity(layers.len());
    let mut delays = Vec::with_capacity(layers.len());
    let mut iters = Vec::with_capacity(layers.len());
    let mut dirs = Vec::with_capacity(layers.len());
    let mut fills = Vec::with_capacity(layers.len());
    let mut plays = Vec::with_capacity(layers.len());
    for layer in layers {
        let p = parse_single_animation(&space_items(layer))?;
        names.push(p.0);
        durs.push(p.1);
        timings.push(p.2);
        delays.push(p.3);
        iters.push(p.4);
        dirs.push(p.5);
        fills.push(p.6);
        plays.push(p.7);
    }
    // CSS Animations 2：reset-only 长手 `animation-timeline` 与 `animation-range-*`
    // 总是重置为单一初始值（`auto` / `normal`），不随图层数重复。
    Some(vec![
        (P::AnimationName, wrap_comma_layers(names)),
        (P::AnimationDuration, wrap_comma_layers(durs)),
        (P::AnimationTimingFunction, wrap_comma_layers(timings)),
        (P::AnimationDelay, wrap_comma_layers(delays)),
        (P::AnimationIterationCount, wrap_comma_layers(iters)),
        (P::AnimationDirection, wrap_comma_layers(dirs)),
        (P::AnimationFillMode, wrap_comma_layers(fills)),
        (P::AnimationPlayState, wrap_comma_layers(plays)),
        (P::AnimationTimeline, CssValue::Ident("auto".to_owned())),
        (P::AnimationRangeStart, CssValue::Ident("normal".to_owned())),
        (P::AnimationRangeEnd, CssValue::Ident("normal".to_owned())),
    ])
}

#[allow(clippy::type_complexity)]
fn parse_single_animation(
    items: &[CssValue],
) -> Option<(
    CssValue,
    CssValue,
    CssValue,
    CssValue,
    CssValue,
    CssValue,
    CssValue,
    CssValue,
)> {
    if items.is_empty() {
        return None;
    }
    let mut name = CssValue::Ident("none".to_owned());
    let mut dur = CssValue::Ident("auto".to_owned());
    let mut delay = CssValue::Dimension {
        value: 0.0,
        unit: Unit::S,
    };
    let mut timing = CssValue::Ident("ease".to_owned());
    let mut iter_count = CssValue::Number(1.0);
    let mut direction = CssValue::Ident("normal".to_owned());
    let mut fill_mode = CssValue::Ident("none".to_owned());
    let mut play_state = CssValue::Ident("running".to_owned());

    let mut seen_dur = false;
    let mut seen_delay = false;
    let mut seen_timing = false;
    let mut seen_iter = false;
    let mut seen_dir = false;
    let mut seen_fill = false;
    let mut seen_play = false;
    let mut seen_name = false;

    for item in items {
        match item {
            CssValue::Dimension {
                value,
                unit: Unit::S | Unit::Ms,
            } if value.is_finite() => {
                if *value < 0.0 {
                    if seen_delay {
                        return None;
                    }
                    seen_delay = true;
                    delay = item.clone();
                } else if !seen_dur {
                    seen_dur = true;
                    dur = item.clone();
                } else if !seen_delay {
                    seen_delay = true;
                    delay = item.clone();
                } else {
                    return None;
                }
            }
            CssValue::Calc(_) if matches!(calc_eval_kind(item), Some(EvalQty::Ms(_))) => {
                if !seen_dur {
                    seen_dur = true;
                    dur = item.clone();
                } else if !seen_delay {
                    seen_delay = true;
                    delay = item.clone();
                } else {
                    return None;
                }
            }
            CssValue::Number(n) if n.is_finite() && *n >= 0.0 => {
                if seen_iter {
                    return None;
                }
                seen_iter = true;
                iter_count = item.clone();
            }
            CssValue::Calc(_) if matches!(calc_eval_kind(item), Some(EvalQty::Number(_))) => {
                if seen_iter {
                    return None;
                }
                seen_iter = true;
                iter_count = item.clone();
            }
            _ if !seen_timing && is_timing_fn_value(item) => {
                seen_timing = true;
                timing = item.clone();
            }
            CssValue::String(s) if !s.is_empty() => {
                if seen_name {
                    return None;
                }
                seen_name = true;
                name = item.clone();
            }
            _ if super::value::extract_ident_text(item).is_some() => {
                let s = super::value::extract_ident_text(item)?;
                match s.to_ascii_lowercase().as_str() {
                    "auto" if !seen_dur => {
                        seen_dur = true;
                        dur = CssValue::Ident("auto".to_owned());
                    }
                    "infinite" if !seen_iter => {
                        seen_iter = true;
                        iter_count = item.clone();
                    }
                    "normal" | "reverse" | "alternate" | "alternate-reverse" if !seen_dir => {
                        seen_dir = true;
                        direction = item.clone();
                    }
                    "none" | "forwards" | "backwards" | "both" if !seen_fill => {
                        seen_fill = true;
                        fill_mode = item.clone();
                    }
                    "running" | "paused" if !seen_play => {
                        seen_play = true;
                        play_state = item.clone();
                    }
                    "none" if !seen_name => {
                        seen_name = true;
                        name = item.clone();
                    }
                    _ if super::value::extract_custom_ident_excluding(item, &[]).is_some()
                        && !seen_name =>
                    {
                        seen_name = true;
                        name = item.clone();
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some((
        name, dur, timing, delay, iter_count, direction, fill_mode, play_state,
    ))
}

pub(crate) fn expand_list_style(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() || items.len() > 3 {
        return None;
    }
    let mut ty = CssValue::Ident("disc".to_owned());
    let mut pos = CssValue::Ident("outside".to_owned());
    let mut img = CssValue::Ident("none".to_owned());
    let mut seen_type = false;
    let mut seen_pos = false;
    let mut seen_img = false;
    let mut none_count = 0u8;

    for item in items {
        match item {
            CssValue::Ident(s)
                if !seen_pos
                    && (s.eq_ignore_ascii_case("inside") || s.eq_ignore_ascii_case("outside")) =>
            {
                seen_pos = true;
                pos = item.clone();
            }
            CssValue::Ident(s) if s.eq_ignore_ascii_case("none") => {
                none_count += 1;
                if none_count > 2 {
                    return None;
                }
            }
            CssValue::Function { name, .. }
                if name.eq_ignore_ascii_case("url")
                    || name.eq_ignore_ascii_case("image-set")
                    || name.to_ascii_lowercase().ends_with("-gradient") =>
            {
                if seen_img {
                    return None;
                }
                seen_img = true;
                img = item.clone();
            }
            CssValue::String(_) => {
                if seen_type {
                    return None;
                }
                seen_type = true;
                ty = item.clone();
            }
            CssValue::Function { name, .. } if name.eq_ignore_ascii_case("symbols") => {
                if seen_type {
                    return None;
                }
                seen_type = true;
                ty = item.clone();
            }
            _ if super::value::extract_custom_ident_excluding(item, &[]).is_some() => {
                if seen_type {
                    return None;
                }
                seen_type = true;
                ty = item.clone();
            }
            _ => return None,
        }
    }
    if usize::from(seen_type) + usize::from(seen_img) + usize::from(none_count) > 2 {
        return None;
    }
    if none_count >= 1 && !seen_type {
        ty = CssValue::Ident("none".to_owned());
    }
    Some(vec![
        (P::ListStyleType, ty),
        (P::ListStylePosition, pos),
        (P::ListStyleImage, img),
    ])
}

pub(crate) fn expand_columns(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    // CSS Multicol 2：`<'column-width'> || <'column-count'> [ / <'column-height'> ]?`，
    // 并始终将 `column-wrap` 重置为初始值 `auto`。
    let mut slashes = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| matches!(v, CssValue::Delim('/')).then_some(i));
    let (lhs_items, rhs_items) = if let Some(slash) = slashes.next() {
        if slashes.next().is_some() {
            return None;
        }
        (&items[..slash], Some(&items[slash + 1..]))
    } else {
        (items, None)
    };
    if lhs_items.is_empty() || lhs_items.len() > 2 {
        return None;
    }
    let mut width = CssValue::Ident("auto".to_owned());
    let mut count = CssValue::Ident("auto".to_owned());
    let mut seen_width = false;
    let mut seen_count = false;
    for item in lhs_items {
        match item {
            CssValue::Number(n) if *n == 0.0 => {
                if seen_width {
                    return None;
                }
                seen_width = true;
                width = CssValue::Dimension {
                    value: 0.0,
                    unit: Unit::Px,
                };
            }
            CssValue::Number(n) if n.is_finite() && *n >= 1.0 && n.fract() == 0.0 => {
                if seen_count {
                    return None;
                }
                seen_count = true;
                count = item.clone();
            }
            CssValue::Dimension { value, unit }
                if value.is_finite() && *value >= 0.0 && is_length_unit(unit) =>
            {
                if seen_width {
                    return None;
                }
                seen_width = true;
                width = item.clone();
            }
            CssValue::Calc(expr) => match calc_eval_kind(item) {
                Some(EvalQty::Number(_)) if !seen_count => {
                    seen_count = true;
                    count = item.clone();
                }
                Some(EvalQty::Px(_)) if !seen_width && !calc_contains_percentage(expr) => {
                    seen_width = true;
                    width = item.clone();
                }
                _ => return None,
            },
            CssValue::Ident(s) if s.eq_ignore_ascii_case("auto") => {}
            _ => return None,
        }
    }
    let height = if let Some(rhs) = rhs_items {
        let [rhs_item] = rhs else {
            return None;
        };
        match rhs_item {
            CssValue::Ident(s) if s.eq_ignore_ascii_case("auto") => {
                CssValue::Ident("auto".to_owned())
            }
            CssValue::Number(n) if *n == 0.0 => CssValue::Dimension {
                value: 0.0,
                unit: Unit::Px,
            },
            CssValue::Dimension { value, unit }
                if value.is_finite() && *value >= 0.0 && is_length_unit(unit) =>
            {
                rhs_item.clone()
            }
            CssValue::Calc(expr)
                if !calc_contains_percentage(expr)
                    && matches!(calc_eval_kind(rhs_item), Some(EvalQty::Px(_))) =>
            {
                rhs_item.clone()
            }
            _ => return None,
        }
    } else {
        CssValue::Ident("auto".to_owned())
    };
    Some(vec![
        (P::ColumnWidth, width),
        (P::ColumnCount, count),
        (P::ColumnHeight, height),
        (P::ColumnWrap, CssValue::Ident("auto".to_owned())),
    ])
}

pub(crate) fn expand_container(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    let mut slashes = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| matches!(v, CssValue::Delim('/')).then_some(i));
    if let Some(slash) = slashes.next() {
        if slashes.next().is_some() {
            return None;
        }
        let name = slice_to_css_value(&items[..slash])?;
        let ty = slice_to_css_value(&items[slash + 1..])?;
        Some(vec![(P::ContainerName, name), (P::ContainerType, ty)])
    } else {
        let name = slice_to_css_value(items)?;
        Some(vec![
            (P::ContainerName, name),
            (P::ContainerType, CssValue::Ident("normal".to_owned())),
        ])
    }
}

pub(super) fn slice_to_css_value(slice: &[CssValue]) -> Option<CssValue> {
    match slice {
        [] => None,
        [one] => Some(one.clone()),
        many => Some(CssValue::List {
            separator: ListSeparator::Space,
            items: many.to_vec(),
        }),
    }
}

/// 将 `CalcExpr` 递归还原为合法 CSS 数学表达式源码（用于待代换简写与调试序列化）。
pub(crate) fn format_calc_expr(expr: &CalcExpr) -> String {
    match expr {
        CalcExpr::Min(args) => {
            let inner: Vec<String> = args.iter().map(format_calc_inner).collect();
            format!("min({})", inner.join(", "))
        }
        CalcExpr::Max(args) => {
            let inner: Vec<String> = args.iter().map(format_calc_inner).collect();
            format!("max({})", inner.join(", "))
        }
        CalcExpr::Clamp(a, b, c) => format!(
            "clamp({}, {}, {})",
            format_calc_inner(a),
            format_calc_inner(b),
            format_calc_inner(c)
        ),
        CalcExpr::MathFn { name, args } => {
            let rendered: Vec<String> = args
                .iter()
                .map(|a| match a {
                    CalcMathArg::Keyword(kw) => kw.clone(),
                    CalcMathArg::Expr(e) => format_calc_inner(e),
                })
                .collect();
            format!("{name}({})", rendered.join(", "))
        }
        other => format!("calc({})", format_calc_inner(other)),
    }
}

fn format_calc_inner(expr: &CalcExpr) -> String {
    match expr {
        CalcExpr::Number(n) => format!("{n}"),
        CalcExpr::Const(c) => match c {
            CalcConst::Infinity => "infinity".to_owned(),
            CalcConst::NegInfinity => "-infinity".to_owned(),
            CalcConst::NaN => "NaN".to_owned(),
            CalcConst::Pi => "pi".to_owned(),
            CalcConst::E => "e".to_owned(),
        },
        CalcExpr::Percentage(p) => format!("{p}%"),
        CalcExpr::Dimension { value, unit } => format!("{value}{}", unit.as_str()),
        CalcExpr::SizeKeyword => "size".to_owned(),
        CalcExpr::Var {
            name,
            fallback,
            fallback_raw,
        } => match (fallback_raw, fallback) {
            (Some(raw), _) => format!("var({name}, {raw})"),
            (None, Some(fb)) => format!("var({name}, {})", serialize_css_value_raw(fb)),
            (None, None) => format!("var({name})"),
        },
        CalcExpr::Neg(inner) => format!("(-1 * ({}))", format_calc_inner(inner)),
        CalcExpr::Add(l, r) => format!("({} + {})", format_calc_inner(l), format_calc_inner(r)),
        CalcExpr::Sub(l, r) => format!("({} - {})", format_calc_inner(l), format_calc_inner(r)),
        CalcExpr::Mul(l, r) => format!("({} * {})", format_calc_inner(l), format_calc_inner(r)),
        CalcExpr::Div(l, r) => format!("({} / {})", format_calc_inner(l), format_calc_inner(r)),
        CalcExpr::Min(_)
        | CalcExpr::Max(_)
        | CalcExpr::Clamp(_, _, _)
        | CalcExpr::MathFn { .. } => format_calc_expr(expr),
    }
}

/// 将 `CssValue` 还原为合法 CSS 源码串（用于待代换简写兜底与自定义属性调试）。
pub(crate) fn serialize_css_value_raw(val: &CssValue) -> String {
    match val {
        CssValue::Empty => String::new(),
        CssValue::Wide(kw) => match kw {
            CssWideKeyword::Initial => "initial".to_owned(),
            CssWideKeyword::Inherit => "inherit".to_owned(),
            CssWideKeyword::Unset => "unset".to_owned(),
            CssWideKeyword::Revert => "revert".to_owned(),
            CssWideKeyword::RevertLayer => "revert-layer".to_owned(),
        },
        CssValue::Ident(s) => zenui_css::at_rule::escape_css_ident(s),
        CssValue::String(s) => escape_css_string_literal(s),
        CssValue::Number(n) => format!("{n}"),
        CssValue::Percentage(p) => format!("{p}%"),
        CssValue::Dimension { value, unit } => format!("{value}{}", unit.as_str()),
        CssValue::Color(c) => match c {
            zenui_css::value::CssColor::Hex([r, g, b, a]) => {
                if *a == 255 {
                    format!("rgb({r}, {g}, {b})")
                } else {
                    format!("rgba({r}, {g}, {b}, {})", f64::from(*a) / 255.0)
                }
            }
            zenui_css::value::CssColor::Named { .. }
            | zenui_css::value::CssColor::CurrentColor(_)
            | zenui_css::value::CssColor::System { .. }
            | zenui_css::value::CssColor::WebkitLink { .. } => {
                c.ident_text().unwrap_or_default().to_owned()
            }
            zenui_css::value::CssColor::Rgb { r, g, b, alpha } => {
                if let Some(a) = alpha {
                    format!(
                        "rgb({} {} {} / {})",
                        serialize_css_value_raw(r),
                        serialize_css_value_raw(g),
                        serialize_css_value_raw(b),
                        serialize_css_value_raw(a)
                    )
                } else {
                    format!(
                        "rgb({} {} {})",
                        serialize_css_value_raw(r),
                        serialize_css_value_raw(g),
                        serialize_css_value_raw(b)
                    )
                }
            }
            zenui_css::value::CssColor::Hsl {
                h,
                s,
                l,
                alpha,
                legacy_comma,
            } => {
                if *legacy_comma {
                    if let Some(a) = alpha {
                        format!(
                            "hsla({}, {}, {}, {})",
                            serialize_css_value_raw(h),
                            serialize_css_value_raw(s),
                            serialize_css_value_raw(l),
                            serialize_css_value_raw(a)
                        )
                    } else {
                        format!(
                            "hsl({}, {}, {})",
                            serialize_css_value_raw(h),
                            serialize_css_value_raw(s),
                            serialize_css_value_raw(l)
                        )
                    }
                } else if let Some(a) = alpha {
                    format!(
                        "hsl({} {} {} / {})",
                        serialize_css_value_raw(h),
                        serialize_css_value_raw(s),
                        serialize_css_value_raw(l),
                        serialize_css_value_raw(a)
                    )
                } else {
                    format!(
                        "hsl({} {} {})",
                        serialize_css_value_raw(h),
                        serialize_css_value_raw(s),
                        serialize_css_value_raw(l)
                    )
                }
            }
            zenui_css::value::CssColor::Oklch { l, c, h, alpha } => {
                if let Some(a) = alpha {
                    format!(
                        "oklch({} {} {} / {})",
                        serialize_css_value_raw(l),
                        serialize_css_value_raw(c),
                        serialize_css_value_raw(h),
                        serialize_css_value_raw(a)
                    )
                } else {
                    format!(
                        "oklch({} {} {})",
                        serialize_css_value_raw(l),
                        serialize_css_value_raw(c),
                        serialize_css_value_raw(h)
                    )
                }
            }
            zenui_css::value::CssColor::ColorMix {
                space,
                hue_method,
                left,
                right,
            } => {
                let sp = color_space_css_name(*space);
                let hm = hue_method
                    .map(|m| format!(" {} hue", format!("{m:?}").to_ascii_lowercase()))
                    .unwrap_or_default();
                let fmt_stop = |st: &zenui_css::value::ColorMixStop| match &st.percentage {
                    Some(p) => format!(
                        "{} {}",
                        serialize_css_value_raw(&st.color),
                        serialize_css_value_raw(p)
                    ),
                    None => serialize_css_value_raw(&st.color),
                };
                format!(
                    "color-mix(in {sp}{hm}, {}, {})",
                    fmt_stop(left),
                    fmt_stop(right)
                )
            }
        },
        CssValue::Var {
            name,
            fallback,
            fallback_raw,
        } => match (fallback_raw, fallback) {
            (Some(raw), _) => format!("var({name}, {raw})"),
            (None, Some(fb)) => format!("var({name}, {})", serialize_css_value_raw(fb)),
            (None, None) => format!("var({name})"),
        },
        CssValue::Calc(expr) => format_calc_expr(expr),
        CssValue::Ratio {
            numerator,
            denominator,
        } => format!("{numerator} / {denominator}"),
        CssValue::Function { name, args } => {
            let inner: Vec<String> = args.iter().map(serialize_css_value_raw).collect();
            format!("{name}({})", inner.join(", "))
        }
        CssValue::ParenBlock(inner) => format!("({})", serialize_css_value_raw(inner)),
        CssValue::BracketBlock(inner) => format!("[{}]", serialize_css_value_raw(inner)),
        CssValue::RawTokens(raw) => raw.clone(),
        CssValue::List { separator, items } => {
            let sep = match separator {
                ListSeparator::Space => " ",
                ListSeparator::Comma => ", ",
            };
            items
                .iter()
                .map(serialize_css_value_raw)
                .collect::<Vec<_>>()
                .join(sep)
        }
        CssValue::Delim(ch) => ch.to_string(),
        CssValue::Hash(h) => format!("#{h}"),
    }
}
