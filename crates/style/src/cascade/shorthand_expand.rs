//! 复合 CSS 简写属性（border/outline/flex/background/font/transition/animation 等）展开与记号序列化。

use zenui_css::value::{
    CalcConst, CalcExpr, CalcMathArg, CssValue, CssWideKeyword, ListSeparator, Unit,
};

use super::color_eval::color_space_css_name;
use super::property::StandardProperty;
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::{shorthand_targets, space_items};
use super::types::CascadeDirection;

fn is_line_style_ident(v: &CssValue) -> bool {
    matches!(
        v,
        CssValue::Ident(s)
            if matches!(
                s.to_ascii_lowercase().as_str(),
                "none" | "hidden" | "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
            )
    )
}

fn is_length_unit(unit: &Unit) -> bool {
    !matches!(
        unit,
        Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad | Unit::Ms | Unit::S | Unit::Fr
    )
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

fn is_color_val(v: &CssValue) -> bool {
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

fn is_valid_flex_basis(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => true,
        CssValue::Ident(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "auto" | "content" | "min-content" | "max-content" | "fit-content"
        ),
        _ => false,
    }
}

fn is_non_neg_number(v: &CssValue) -> Option<f64> {
    match v {
        CssValue::Number(n) if n.is_finite() && *n >= 0.0 => Some(*n),
        _ => None,
    }
}

fn is_length_or_pct_val(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_length_unit(unit),
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => true,
        _ => false,
    }
}

fn is_non_neg_length_or_pct_val(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => true,
        _ => false,
    }
}

fn is_bg_position_item(v: &CssValue) -> bool {
    if is_length_or_pct_val(v) {
        return true;
    }
    matches!(
        v,
        CssValue::Ident(s)
            if matches!(
                s.to_ascii_lowercase().as_str(),
                "left" | "right" | "top" | "bottom" | "center"
            )
    )
}

fn is_bg_size_item(v: &CssValue) -> bool {
    if is_non_neg_length_or_pct_val(v) {
        return true;
    }
    matches!(
        v,
        CssValue::Ident(s)
            if matches!(s.to_ascii_lowercase().as_str(), "auto" | "cover" | "contain")
    )
}

fn is_bg_image_item(v: &CssValue) -> bool {
    match v {
        CssValue::Ident(s) => s.eq_ignore_ascii_case("none"),
        CssValue::Function { name, .. } => {
            let l = name.to_ascii_lowercase();
            l == "url"
                || l == "image-set"
                || l == "linear-gradient"
                || l == "radial-gradient"
                || l == "conic-gradient"
                || l == "repeating-linear-gradient"
                || l == "repeating-radial-gradient"
                || l == "repeating-conic-gradient"
        }
        _ => false,
    }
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
        if style.is_none() && is_line_style_ident(item) {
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
    let c = color.unwrap_or(CssValue::Color(zenui_css::value::CssColor::CurrentColor));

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
        if style.is_none()
            && (is_line_style_ident(item)
                || matches!(item, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")))
        {
            style = Some(item.clone());
        } else if width.is_none() && is_border_width_val(item) {
            width = Some(item.clone());
        } else if color.is_none()
            && (is_color_val(item)
                || matches!(item, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")))
        {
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
            color.unwrap_or(CssValue::Color(zenui_css::value::CssColor::CurrentColor)),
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
            if let Some(grow) = is_non_neg_number(a) {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(grow)),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, zero_pct),
                ])
            } else if is_valid_flex_basis(a) {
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
            if let (Some(grow), Some(shrink)) = (is_non_neg_number(a), is_non_neg_number(b)) {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(grow)),
                    (P::FlexShrink, CssValue::Number(shrink)),
                    (P::FlexBasis, zero_pct),
                ])
            } else if let Some(grow) = is_non_neg_number(a)
                && is_valid_flex_basis(b)
            {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(grow)),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, b.clone()),
                ])
            } else if is_valid_flex_basis(a)
                && let Some(grow) = is_non_neg_number(b)
            {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(grow)),
                    (P::FlexShrink, CssValue::Number(1.0)),
                    (P::FlexBasis, a.clone()),
                ])
            } else {
                None
            }
        }
        [a, b, c] => {
            if let (Some(grow), Some(shrink)) = (is_non_neg_number(a), is_non_neg_number(b))
                && is_valid_flex_basis(c)
            {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(grow)),
                    (P::FlexShrink, CssValue::Number(shrink)),
                    (P::FlexBasis, c.clone()),
                ])
            } else if is_valid_flex_basis(a)
                && let (Some(grow), Some(shrink)) = (is_non_neg_number(b), is_non_neg_number(c))
            {
                Some(vec![
                    (P::FlexGrow, CssValue::Number(grow)),
                    (P::FlexShrink, CssValue::Number(shrink)),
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
        Some(vec![
            (start_prop, single),
            (end_prop, CssValue::Ident("auto".to_owned())),
        ])
    }
}

pub(crate) fn expand_background_shorthand(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if items.is_empty() {
        return None;
    }
    // 支持逗号分隔多层背景（颜色仅允许出现在末层）。
    if let [
        CssValue::List {
            separator: ListSeparator::Comma,
            items: layers,
        },
    ] = items
    {
        if layers.is_empty() {
            return None;
        }
        let mut last_expanded = None;
        for (idx, layer) in layers.iter().enumerate() {
            let layer_items = space_items(layer);
            let allow_color = idx + 1 == layers.len();
            let parsed = parse_single_background_layer(&layer_items, allow_color)?;
            last_expanded = Some(parsed);
        }
        return last_expanded;
    }
    parse_single_background_layer(items, true)
}

fn parse_single_background_layer(
    items: &[CssValue],
    allow_color: bool,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    let mut color = CssValue::Color(zenui_css::value::CssColor::Named {
        name: "transparent",
        rgba: [0, 0, 0, 0],
    });
    let mut image = CssValue::Ident("none".to_owned());
    let mut repeat = CssValue::Ident("repeat".to_owned());
    let mut attachment = CssValue::Ident("scroll".to_owned());
    let mut pos_x = CssValue::Percentage(0.0);
    let mut pos_y = CssValue::Percentage(0.0);
    let mut size = CssValue::Ident("auto".to_owned());
    let mut origin = CssValue::Ident("padding-box".to_owned());
    let mut clip = CssValue::Ident("border-box".to_owned());

    let mut seen_color = false;
    let mut seen_image = false;
    let mut seen_repeat = false;
    let mut seen_attachment = false;
    let mut seen_pos = false;
    let mut box_count = 0u8;

    let mut i = 0;
    while i < items.len() {
        let item = &items[i];
        if is_color_val(item) {
            if !allow_color || seen_color {
                return None;
            }
            seen_color = true;
            color = item.clone();
            i += 1;
        } else if is_bg_image_item(item) {
            if seen_image {
                return None;
            }
            seen_image = true;
            image = item.clone();
            i += 1;
        } else if let CssValue::Ident(s) = item
            && matches!(
                s.to_ascii_lowercase().as_str(),
                "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "round" | "space"
            )
        {
            if seen_repeat {
                return None;
            }
            seen_repeat = true;
            repeat = item.clone();
            i += 1;
        } else if let CssValue::Ident(s) = item
            && matches!(
                s.to_ascii_lowercase().as_str(),
                "scroll" | "fixed" | "local"
            )
        {
            if seen_attachment {
                return None;
            }
            seen_attachment = true;
            attachment = item.clone();
            i += 1;
        } else if let CssValue::Ident(s) = item
            && matches!(
                s.to_ascii_lowercase().as_str(),
                "border-box" | "padding-box" | "content-box"
            )
        {
            if box_count == 0 {
                origin = item.clone();
                clip = item.clone();
            } else if box_count == 1 {
                clip = item.clone();
            } else {
                return None;
            }
            box_count += 1;
            i += 1;
        } else if is_bg_position_item(item) {
            if seen_pos {
                return None;
            }
            seen_pos = true;
            let pos_start = i;
            i += 1;
            if i < items.len() && is_bg_position_item(&items[i]) {
                i += 1;
            }
            let pos_pairs = expand_background_position(&items[pos_start..i])?;
            for (p, v) in pos_pairs {
                if p == P::BackgroundPositionX {
                    pos_x = v;
                } else {
                    pos_y = v;
                }
            }
            // 可选 `/ <bg-size>`
            if matches!(items.get(i), Some(CssValue::Delim('/'))) {
                i += 1;
                let size_start = i;
                if i >= items.len() || !is_bg_size_item(&items[i]) {
                    return None;
                }
                let is_cover_contain = matches!(
                    &items[i],
                    CssValue::Ident(s)
                        if s.eq_ignore_ascii_case("cover") || s.eq_ignore_ascii_case("contain")
                );
                i += 1;
                if !is_cover_contain
                    && i < items.len()
                    && is_bg_size_item(&items[i])
                    && !matches!(
                        &items[i],
                        CssValue::Ident(s)
                            if s.eq_ignore_ascii_case("cover") || s.eq_ignore_ascii_case("contain")
                    )
                {
                    i += 1;
                }
                size = slice_to_css_value(&items[size_start..i])?;
            }
        } else {
            return None;
        }
    }
    Some(vec![
        (P::BackgroundColor, color),
        (P::BackgroundImage, image),
        (P::BackgroundPositionX, pos_x),
        (P::BackgroundPositionY, pos_y),
        (P::BackgroundSize, size),
        (P::BackgroundRepeat, repeat),
        (P::BackgroundOrigin, origin),
        (P::BackgroundClip, clip),
        (P::BackgroundAttachment, attachment),
    ])
}

pub(crate) fn expand_background_position(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() || items.len() > 2 || !items.iter().all(is_bg_position_item) {
        return None;
    }
    let kw_to_pct = |v: &CssValue| -> CssValue {
        match v {
            CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "left" | "top" => CssValue::Percentage(0.0),
                "center" => CssValue::Percentage(50.0),
                "right" | "bottom" => CssValue::Percentage(100.0),
                _ => v.clone(),
            },
            other => other.clone(),
        }
    };
    match items {
        [a] => {
            if let CssValue::Ident(s) = a {
                match s.to_ascii_lowercase().as_str() {
                    "top" => Some(vec![
                        (P::BackgroundPositionX, CssValue::Percentage(50.0)),
                        (P::BackgroundPositionY, CssValue::Percentage(0.0)),
                    ]),
                    "bottom" => Some(vec![
                        (P::BackgroundPositionX, CssValue::Percentage(50.0)),
                        (P::BackgroundPositionY, CssValue::Percentage(100.0)),
                    ]),
                    _ => Some(vec![
                        (P::BackgroundPositionX, kw_to_pct(a)),
                        (P::BackgroundPositionY, CssValue::Percentage(50.0)),
                    ]),
                }
            } else {
                Some(vec![
                    (P::BackgroundPositionX, a.clone()),
                    (P::BackgroundPositionY, CssValue::Percentage(50.0)),
                ])
            }
        }
        [a, b] => Some(vec![
            (P::BackgroundPositionX, kw_to_pct(a)),
            (P::BackgroundPositionY, kw_to_pct(b)),
        ]),
        _ => None,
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
    let mut seen_style = false;
    let mut seen_color = false;
    let mut seen_thickness = false;
    let mut style = CssValue::Ident("solid".to_owned());
    let mut color = CssValue::Color(zenui_css::value::CssColor::CurrentColor);
    let mut thickness = CssValue::Ident("auto".to_owned());

    for item in items {
        if let CssValue::Ident(s) = item {
            let lower = s.to_ascii_lowercase();
            match lower.as_str() {
                "none" => {
                    if seen_line_none || !lines.is_empty() {
                        return None;
                    }
                    seen_line_none = true;
                    lines.push(item.clone());
                }
                "underline" | "overline" | "line-through" => {
                    if seen_line_none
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
                    seen_style = true;
                    style = item.clone();
                }
                "auto" | "from-font" => {
                    if seen_thickness {
                        return None;
                    }
                    seen_thickness = true;
                    thickness = item.clone();
                }
                _ if is_color_val(item) => {
                    if seen_color {
                        return None;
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
            seen_color = true;
            color = item.clone();
        } else if is_length_or_pct_val(item) {
            if seen_thickness {
                return None;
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
    let [CssValue::Ident(s)] = items else {
        return None;
    };
    match s.to_ascii_lowercase().as_str() {
        "wrap" => Some(vec![
            (P::TextWrapMode, CssValue::Ident("wrap".to_owned())),
            (P::TextWrapStyle, CssValue::Ident("auto".to_owned())),
        ]),
        "nowrap" => Some(vec![
            (P::TextWrapMode, CssValue::Ident("nowrap".to_owned())),
            (P::TextWrapStyle, CssValue::Ident("auto".to_owned())),
        ]),
        "balance" => Some(vec![
            (P::TextWrapMode, CssValue::Ident("wrap".to_owned())),
            (P::TextWrapStyle, CssValue::Ident("balance".to_owned())),
        ]),
        "pretty" => Some(vec![
            (P::TextWrapMode, CssValue::Ident("wrap".to_owned())),
            (P::TextWrapStyle, CssValue::Ident("pretty".to_owned())),
        ]),
        "stable" => Some(vec![
            (P::TextWrapMode, CssValue::Ident("wrap".to_owned())),
            (P::TextWrapStyle, CssValue::Ident("stable".to_owned())),
        ]),
        _ => None,
    }
}

pub(crate) fn expand_white_space(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let [CssValue::Ident(s)] = items else {
        return None;
    };
    let (collapse, mode) = match s.to_ascii_lowercase().as_str() {
        "normal" => ("collapse", "wrap"),
        "nowrap" => ("collapse", "nowrap"),
        "pre" => ("preserve", "nowrap"),
        "pre-wrap" => ("preserve", "wrap"),
        "pre-line" => ("preserve-breaks", "wrap"),
        "break-spaces" => ("break-spaces", "wrap"),
        _ => return None,
    };
    Some(vec![
        (P::WhiteSpaceCollapse, CssValue::Ident(collapse.to_owned())),
        (P::TextWrapMode, CssValue::Ident(mode.to_owned())),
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

fn is_css_wide_ident(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    )
}

pub(crate) fn expand_transition_shorthand(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items: layers,
    } = value
    {
        if layers.is_empty() {
            return None;
        }
        let mut first = None;
        for layer in layers {
            let parsed = parse_single_transition(&space_items(layer))?;
            if first.is_none() {
                first = Some(parsed);
            }
        }
        return first;
    }
    parse_single_transition(&space_items(value))
}

fn parse_single_transition(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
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
    let mut time_count = 0u8;
    let mut seen_timing = false;
    let mut seen_behavior = false;
    let mut seen_prop = false;

    for item in items {
        match item {
            CssValue::Dimension {
                value,
                unit: Unit::S | Unit::Ms,
            } if value.is_finite() => {
                if time_count == 0 {
                    if *value < 0.0 {
                        return None;
                    }
                    dur = item.clone();
                } else if time_count == 1 {
                    delay = item.clone();
                } else {
                    return None;
                }
                time_count += 1;
            }
            _ if is_timing_fn_value(item) => {
                if seen_timing {
                    return None;
                }
                seen_timing = true;
                timing = item.clone();
            }
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("normal") || s.eq_ignore_ascii_case("allow-discrete") =>
            {
                if seen_behavior {
                    return None;
                }
                seen_behavior = true;
                behavior = item.clone();
            }
            CssValue::Ident(s) if !is_css_wide_ident(s) => {
                if seen_prop {
                    return None;
                }
                seen_prop = true;
                prop = item.clone();
            }
            _ => return None,
        }
    }
    Some(vec![
        (P::TransitionProperty, prop),
        (P::TransitionDuration, dur),
        (P::TransitionTimingFunction, timing),
        (P::TransitionDelay, delay),
        (P::TransitionBehavior, behavior),
    ])
}

pub(crate) fn expand_animation_shorthand(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items: layers,
    } = value
    {
        if layers.is_empty() {
            return None;
        }
        let mut first = None;
        for layer in layers {
            let parsed = parse_single_animation(&space_items(layer))?;
            if first.is_none() {
                first = Some(parsed);
            }
        }
        return first;
    }
    parse_single_animation(&space_items(value))
}

fn parse_single_animation(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    let mut name = CssValue::Ident("none".to_owned());
    let mut dur = CssValue::Dimension {
        value: 0.0,
        unit: Unit::S,
    };
    let mut delay = CssValue::Dimension {
        value: 0.0,
        unit: Unit::S,
    };
    let mut timing = CssValue::Ident("ease".to_owned());
    let mut iter_count = CssValue::Number(1.0);
    let mut direction = CssValue::Ident("normal".to_owned());
    let mut fill_mode = CssValue::Ident("none".to_owned());
    let mut play_state = CssValue::Ident("running".to_owned());

    let mut time_count = 0u8;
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
                if time_count == 0 {
                    if *value < 0.0 {
                        return None;
                    }
                    dur = item.clone();
                } else if time_count == 1 {
                    delay = item.clone();
                } else {
                    return None;
                }
                time_count += 1;
            }
            CssValue::Number(n) if n.is_finite() && *n >= 0.0 => {
                if seen_iter {
                    return None;
                }
                seen_iter = true;
                iter_count = item.clone();
            }
            _ if is_timing_fn_value(item) => {
                if seen_timing {
                    return None;
                }
                seen_timing = true;
                timing = item.clone();
            }
            CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "infinite" if !seen_iter => {
                    seen_iter = true;
                    iter_count = item.clone();
                }
                "normal" | "reverse" | "alternate" | "alternate-reverse" if !seen_dir => {
                    seen_dir = true;
                    direction = item.clone();
                }
                "forwards" | "backwards" | "both" if !seen_fill => {
                    seen_fill = true;
                    fill_mode = item.clone();
                }
                "running" | "paused" if !seen_play => {
                    seen_play = true;
                    play_state = item.clone();
                }
                "none" if !seen_fill && seen_name => {
                    seen_fill = true;
                    fill_mode = item.clone();
                }
                _ if !is_css_wide_ident(s) && !seen_name => {
                    seen_name = true;
                    name = item.clone();
                }
                _ => return None,
            },
            _ => return None,
        }
    }
    Some(vec![
        (P::AnimationName, name),
        (P::AnimationDuration, dur),
        (P::AnimationTimingFunction, timing),
        (P::AnimationDelay, delay),
        (P::AnimationIterationCount, iter_count),
        (P::AnimationDirection, direction),
        (P::AnimationFillMode, fill_mode),
        (P::AnimationPlayState, play_state),
        (P::AnimationTimeline, CssValue::Ident("auto".to_owned())),
        (P::AnimationRangeStart, CssValue::Ident("normal".to_owned())),
        (P::AnimationRangeEnd, CssValue::Ident("normal".to_owned())),
    ])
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
                if s.eq_ignore_ascii_case("inside") || s.eq_ignore_ascii_case("outside") =>
            {
                if seen_pos {
                    return None;
                }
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
            CssValue::Ident(s) if !is_css_wide_ident(s) => {
                if seen_type {
                    return None;
                }
                seen_type = true;
                ty = item.clone();
            }
            _ => return None,
        }
    }
    if none_count == 2 && (seen_type || seen_img) {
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
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut width = CssValue::Ident("auto".to_owned());
    let mut count = CssValue::Ident("auto".to_owned());
    let mut seen_width = false;
    let mut seen_count = false;
    for item in items {
        match item {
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
            CssValue::Calc(_) => {
                if !seen_width {
                    seen_width = true;
                    width = item.clone();
                } else if !seen_count {
                    seen_count = true;
                    count = item.clone();
                } else {
                    return None;
                }
            }
            CssValue::Ident(s) if s.eq_ignore_ascii_case("auto") => {}
            _ => return None,
        }
    }
    Some(vec![
        (P::ColumnWidth, width),
        (P::ColumnCount, count),
        (P::ColumnHeight, CssValue::Ident("auto".to_owned())),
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

fn is_font_size_token(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Calc(_) => true,
        CssValue::Ident(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "xx-small"
                | "x-small"
                | "small"
                | "medium"
                | "large"
                | "x-large"
                | "xx-large"
                | "smaller"
                | "larger"
        ),
        _ => false,
    }
}

fn is_valid_font_family_slice(slice: &[CssValue]) -> bool {
    if slice.is_empty() {
        return false;
    }
    slice.iter().all(|v| match v {
        CssValue::Ident(_) | CssValue::String(_) => true,
        CssValue::List {
            separator: ListSeparator::Comma | ListSeparator::Space,
            items,
        } => is_valid_font_family_slice(items),
        _ => false,
    })
}

pub(crate) fn expand_font_shorthand(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    if let [CssValue::Wide(kw)] = items {
        return Some(
            shorthand_targets(P::Font, CascadeDirection::Ltr)
                .into_iter()
                .map(|p| (p, CssValue::Wide(*kw)))
                .collect(),
        );
    }
    let size_idx = items.iter().position(is_font_size_token)?;
    let mut style = CssValue::Ident("normal".to_owned());
    let mut weight = CssValue::Number(400.0);
    let mut stretch = CssValue::Percentage(100.0);
    let mut seen_style = false;
    let mut seen_weight = false;
    let mut seen_stretch = false;
    let mut seen_variant = false;

    for item in &items[..size_idx] {
        match item {
            CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "normal" => {}
                "italic" | "oblique" => {
                    if seen_style {
                        return None;
                    }
                    seen_style = true;
                    style = item.clone();
                }
                "bold" | "bolder" | "lighter" => {
                    if seen_weight {
                        return None;
                    }
                    seen_weight = true;
                    weight = item.clone();
                }
                "small-caps" => {
                    if seen_variant {
                        return None;
                    }
                    seen_variant = true;
                }
                "ultra-condensed" | "extra-condensed" | "condensed" | "semi-condensed"
                | "semi-expanded" | "expanded" | "extra-expanded" | "ultra-expanded" => {
                    if seen_stretch {
                        return None;
                    }
                    seen_stretch = true;
                    stretch = item.clone();
                }
                _ => return None,
            },
            CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n) => {
                if seen_weight {
                    return None;
                }
                seen_weight = true;
                weight = item.clone();
            }
            _ => return None,
        }
    }
    let size = items[size_idx].clone();
    let (lh, family_start) = if matches!(items.get(size_idx + 1), Some(CssValue::Delim('/'))) {
        (items.get(size_idx + 2)?.clone(), size_idx + 3)
    } else {
        (CssValue::Ident("normal".to_owned()), size_idx + 1)
    };
    let family_slice = &items[family_start..];
    if !is_valid_font_family_slice(family_slice) {
        return None;
    }
    let family = slice_to_css_value(family_slice)?;
    Some(vec![
        (P::FontStyle, style),
        (P::FontVariantNumeric, CssValue::Ident("normal".to_owned())),
        (P::FontWeight, weight),
        (P::FontStretch, stretch),
        (P::FontSize, size),
        (P::LineHeight, lh),
        (P::FontFamily, family),
    ])
}

fn slice_to_css_value(slice: &[CssValue]) -> Option<CssValue> {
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
        CssValue::Ident(s) => s.clone(),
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
            zenui_css::value::CssColor::Named { name, .. } => (*name).to_owned(),
            zenui_css::value::CssColor::CurrentColor => "currentcolor".to_owned(),
            zenui_css::value::CssColor::System(s) => format!("{s:?}"),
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
            zenui_css::value::CssColor::Hsl { h, s, l, alpha } => {
                if let Some(a) = alpha {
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
