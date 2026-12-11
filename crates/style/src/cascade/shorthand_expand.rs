//! 复合 CSS 简写属性（border/outline/flex/background/font/transition/animation 等）展开与记号序列化。

use zenui_css::value::{CssValue, CssWideKeyword, ListSeparator, Unit};

use super::property::StandardProperty;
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

fn is_border_width_val(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { .. } | CssValue::Calc(_) => true,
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
            name.as_str(),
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
        ),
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
        [CssValue::Number(grow)] => Some(vec![
            (P::FlexGrow, CssValue::Number(*grow)),
            (P::FlexShrink, CssValue::Number(1.0)),
            (P::FlexBasis, zero_pct),
        ]),
        [basis] => Some(vec![
            (P::FlexGrow, CssValue::Number(1.0)),
            (P::FlexShrink, CssValue::Number(1.0)),
            (P::FlexBasis, basis.clone()),
        ]),
        [CssValue::Number(grow), CssValue::Number(shrink)] => Some(vec![
            (P::FlexGrow, CssValue::Number(*grow)),
            (P::FlexShrink, CssValue::Number(*shrink)),
            (P::FlexBasis, zero_pct),
        ]),
        [CssValue::Number(grow), basis] => Some(vec![
            (P::FlexGrow, CssValue::Number(*grow)),
            (P::FlexShrink, CssValue::Number(1.0)),
            (P::FlexBasis, basis.clone()),
        ]),
        [CssValue::Number(grow), CssValue::Number(shrink), basis] => Some(vec![
            (P::FlexGrow, CssValue::Number(*grow)),
            (P::FlexShrink, CssValue::Number(*shrink)),
            (P::FlexBasis, basis.clone()),
        ]),
        _ => None,
    }
}

pub(crate) fn expand_grid_line_shorthand(
    items: &[CssValue],
    start_prop: StandardProperty,
    end_prop: StandardProperty,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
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
    use StandardProperty as P;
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

    for item in items {
        if is_color_val(item) {
            color = item.clone();
        } else if matches!(
            item,
            CssValue::Function { name, .. }
                if name.ends_with("-gradient") || name == "url"
        ) || matches!(item, CssValue::Ident(s) if s.eq_ignore_ascii_case("none"))
        {
            image = item.clone();
        } else if let CssValue::Ident(s) = item {
            match s.to_ascii_lowercase().as_str() {
                "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "round" | "space" => {
                    repeat = item.clone();
                }
                "scroll" | "fixed" | "local" => attachment = item.clone(),
                "border-box" | "padding-box" | "content-box" => {
                    origin = item.clone();
                    clip = item.clone();
                }
                "cover" | "contain" => size = item.clone(),
                "center" => {
                    pos_x = CssValue::Percentage(50.0);
                    pos_y = CssValue::Percentage(50.0);
                }
                "left" => pos_x = CssValue::Percentage(0.0),
                "right" => pos_x = CssValue::Percentage(100.0),
                "top" => pos_y = CssValue::Percentage(0.0),
                "bottom" => pos_y = CssValue::Percentage(100.0),
                _ => {}
            }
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
    let mut lines = Vec::new();
    let mut style = CssValue::Ident("solid".to_owned());
    let mut color = CssValue::Color(zenui_css::value::CssColor::CurrentColor);
    let mut thickness = CssValue::Ident("auto".to_owned());
    for item in items {
        if let CssValue::Ident(s) = item {
            match s.to_ascii_lowercase().as_str() {
                "none" | "underline" | "overline" | "line-through" => lines.push(item.clone()),
                "solid" | "double" | "dotted" | "dashed" | "wavy" => style = item.clone(),
                "auto" | "from-font" => thickness = item.clone(),
                _ if is_color_val(item) => color = item.clone(),
                _ => return None,
            }
        } else if is_color_val(item) {
            color = item.clone();
        } else if matches!(item, CssValue::Dimension { .. } | CssValue::Percentage(_)) {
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

pub(crate) fn expand_transition_shorthand(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let items = space_items(value);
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
    for item in items {
        match &item {
            CssValue::Dimension {
                unit: Unit::S | Unit::Ms,
                ..
            } => {
                if !seen_dur {
                    dur = item;
                    seen_dur = true;
                } else {
                    delay = item;
                }
            }
            CssValue::Function { name, .. } if name == "cubic-bezier" || name == "steps" => {
                timing = item;
            }
            CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "ease" | "linear" | "ease-in" | "ease-out" | "ease-in-out" => timing = item,
                "normal" | "allow-discrete" => behavior = item,
                _ => prop = item,
            },
            _ => {}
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
    use StandardProperty as P;
    let items = space_items(value);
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
    let mut seen_dur = false;

    for item in items {
        match &item {
            CssValue::Dimension {
                unit: Unit::S | Unit::Ms,
                ..
            } => {
                if !seen_dur {
                    dur = item;
                    seen_dur = true;
                } else {
                    delay = item;
                }
            }
            CssValue::Number(_) => iter_count = item,
            CssValue::Function { name: fname, .. }
                if fname == "cubic-bezier" || fname == "steps" =>
            {
                timing = item;
            }
            CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "ease" | "linear" | "ease-in" | "ease-out" | "ease-in-out" | "step-start"
                | "step-end" => timing = item,
                "infinite" => iter_count = item,
                "normal" | "reverse" | "alternate" | "alternate-reverse" => direction = item,
                "forwards" | "backwards" | "both" => fill_mode = item,
                "running" | "paused" => play_state = item,
                _ => name = item,
            },
            _ => {}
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
    let mut ty = CssValue::Ident("disc".to_owned());
    let mut pos = CssValue::Ident("outside".to_owned());
    let mut img = CssValue::Ident("none".to_owned());
    for item in items {
        match item {
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("inside") || s.eq_ignore_ascii_case("outside") =>
            {
                pos = item.clone();
            }
            CssValue::Function { name, .. } if name == "url" => img = item.clone(),
            _ => ty = item.clone(),
        }
    }
    Some(vec![
        (P::ListStyleType, ty),
        (P::ListStylePosition, pos),
        (P::ListStyleImage, img),
    ])
}

pub(crate) fn expand_columns(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let mut width = CssValue::Ident("auto".to_owned());
    let mut count = CssValue::Ident("auto".to_owned());
    for item in items {
        match item {
            CssValue::Number(_) => count = item.clone(),
            CssValue::Dimension { .. } | CssValue::Calc(_) => width = item.clone(),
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
    if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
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

pub(crate) fn expand_font_shorthand(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if let [CssValue::Wide(kw)] = items {
        return Some(
            shorthand_targets(P::Font, CascadeDirection::Ltr)
                .into_iter()
                .map(|p| (p, CssValue::Wide(*kw)))
                .collect(),
        );
    }
    // 简化解析 `[style] [weight] size[/line-height] family...`
    let size_idx = items
        .iter()
        .position(|v| matches!(v, CssValue::Dimension { .. } | CssValue::Percentage(_)))?;
    let mut style = CssValue::Ident("normal".to_owned());
    let mut weight = CssValue::Number(400.0);
    for item in &items[..size_idx] {
        match item {
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("italic") || s.eq_ignore_ascii_case("oblique") =>
            {
                style = item.clone();
            }
            CssValue::Ident(s) if s.eq_ignore_ascii_case("bold") => {
                weight = CssValue::Number(700.0);
            }
            CssValue::Number(_) => weight = item.clone(),
            _ => {}
        }
    }
    let size = items[size_idx].clone();
    let (lh, family_start) = if matches!(items.get(size_idx + 1), Some(CssValue::Delim('/'))) {
        (items.get(size_idx + 2)?.clone(), size_idx + 3)
    } else {
        (CssValue::Ident("normal".to_owned()), size_idx + 1)
    };
    let family = slice_to_css_value(&items[family_start..])?;
    Some(vec![
        (P::FontStyle, style),
        (P::FontVariantNumeric, CssValue::Ident("normal".to_owned())),
        (P::FontWeight, weight),
        (P::FontStretch, CssValue::Percentage(100.0)),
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
        CssValue::String(s) => format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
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
                let sp = format!("{space:?}").to_ascii_lowercase();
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
        CssValue::Calc(_) => "calc(...)".to_owned(),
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
