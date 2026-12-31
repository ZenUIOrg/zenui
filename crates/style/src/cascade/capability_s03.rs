//! S03 能力矩阵的新增绘制原语、渐变背景、2D 变换原点/参考盒、伪元素内容与排版绘制属性校验。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::CapabilityError;
use super::capability_calc::{
    CalcExpected, as_ident_lower, check_calc_type, is_angle_value, is_color_value,
    is_integer_value, is_length_percentage, is_length_value, is_non_negative_length_percentage,
    is_non_negative_length_value, space_items, top_level_numbers_are_integers,
};
use super::capability_images::is_supported_gradient_image_value;
use super::capability_paint::is_valid_position_with_vars;
use super::capability_values::unsupported;

fn comma_layers(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

pub(super) fn check_s03_border_corner_radius(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid corner border-radius value",
            "use 1 or 2 non-negative CSS lengths or percentages such as `8px` or `8px 4px`",
        ));
    };
    if (1..=2).contains(&items.len()) && items.iter().all(is_non_negative_length_percentage) {
        Ok(())
    } else {
        Err(unsupported!(
            prop_name,
            raw_value,
            "corner `border-*-radius` expects 1 or 2 non-negative lengths or percentages",
            "use 1 or 2 non-negative CSS lengths/percentages such as `8px` or `12px 6px`",
        ))
    }
}

pub(super) fn check_s03_border_color_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            if max_items == 1 {
                "expected a single valid CSS color value"
            } else {
                "expected valid CSS color value(s)"
            },
            if max_items == 1 {
                "use a CSS color such as `#e5e7eb` or `currentColor`"
            } else {
                "use 1 to 4 CSS colors such as `#e5e7eb` or `red blue`"
            },
        ));
    };
    if !items.is_empty() && items.len() <= max_items && items.iter().all(is_color_value) {
        Ok(())
    } else {
        Err(unsupported!(
            prop_name,
            raw_value,
            if max_items == 1 {
                "expected a single valid CSS color value"
            } else {
                "invalid color component or count"
            },
            if max_items == 1 {
                "use a CSS color such as `#e5e7eb` or `currentColor`"
            } else {
                "provide valid CSS color value(s) matching the property arity"
            },
        ))
    }
}

pub(super) fn check_s03_content(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "none" | "normal") {
            return Ok(());
        }
        return Err(unsupported!(
            "content",
            raw_value,
            "quote keywords and non-string `content` values are outside ZenUI's generated pseudo-element model",
            "use `none`, `normal`, or string content such as `\"\"` or `\"★\"`",
        ));
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "content",
            raw_value,
            "invalid `content` value",
            "use `none`, `normal`, or string literal(s) such as `\"\"` or `\"label\"`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported!(
            "content",
            raw_value,
            "empty `content` value",
            "use `none`, `normal`, or string literal(s)",
        ));
    }
    let slashes: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| matches!(it, CssValue::Delim('/')).then_some(i))
        .collect();
    let (main_part, alt_part) = match slashes.as_slice() {
        [] => (items, None),
        &[pos] if pos > 0 && pos + 1 < items.len() => (&items[..pos], Some(&items[pos + 1..])),
        _ => {
            return Err(unsupported!(
                "content",
                raw_value,
                "invalid `/` alt-text separator in `content`",
                "use `<string>+` or `<string>+ / <string>+`",
            ));
        }
    };
    let is_str_or_var = |v: &CssValue| matches!(v, CssValue::String(_) | CssValue::Var { .. });
    if main_part.iter().all(is_str_or_var)
        && alt_part.is_none_or(|alt| alt.iter().all(is_str_or_var))
    {
        Ok(())
    } else {
        Err(unsupported!(
            "content",
            raw_value,
            "`url()`, `image-set()`, `counter()`, and quote keywords in `content` are outside ZenUI's desktop model",
            "use `none`, `normal`, or string literal(s) such as `\"\"` or `\"•\"`",
        ))
    }
}

pub(super) fn check_gradient_image_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "empty image layer list",
            "use `none` or CSS gradient function(s)",
        ));
    }
    for layer in layers {
        if matches!(layer, CssValue::Var { .. })
            || as_ident_lower(layer).as_deref() == Some("none")
            || is_supported_gradient_image_value(layer)
        {
            continue;
        }
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`url()`, `image-set()`, and `cross-fade()` images are outside ZenUI's desktop asset model",
            "use CSS `linear-gradient()` / `radial-gradient()` / `conic-gradient()`, or `<image>` for bitmap/SVG assets",
        ));
    }
    Ok(())
}

pub(super) fn check_s03_background_image(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_gradient_image_list("background-image", value, raw_value)
}

pub(super) fn check_layer_size_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "empty layer size list",
            "use `auto`, `cover`, `contain`, or 1–2 non-negative lengths/percentages",
        ));
    }
    let is_dim = |v: &CssValue| {
        matches!(v, CssValue::Var { .. })
            || as_ident_lower(v).as_deref() == Some("auto")
            || is_non_negative_length_percentage(v)
    };
    for layer in layers {
        let Some(items) = space_items(layer) else {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "invalid layer size entry",
                "use `auto`, `cover`, `contain`, or 1–2 non-negative lengths/percentages",
            ));
        };
        let ok = match items {
            [single] => {
                matches!(
                    as_ident_lower(single).as_deref(),
                    Some("cover" | "contain" | "auto")
                ) || is_dim(single)
            }
            [a, b] => is_dim(a) && is_dim(b),
            _ => false,
        };
        if !ok {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "invalid layer size value",
                "use `auto`, `cover`, `contain`, or 1–2 non-negative lengths/percentages",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s03_background_size(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_layer_size_list("background-size", value, raw_value)
}

pub(super) fn check_s03_background_position(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            "background-position",
            raw_value,
            "empty `background-position` list",
            "use valid CSS position keywords or lengths/percentages",
        ));
    }
    for layer in layers {
        let Some(items) = space_items(layer) else {
            return Err(unsupported!(
                "background-position",
                raw_value,
                "invalid `background-position` layer",
                "use valid CSS position keywords or lengths/percentages",
            ));
        };
        if items.is_empty() || items.len() > 4 {
            return Err(unsupported!(
                "background-position",
                raw_value,
                "`background-position` expects 1 to 4 position tokens per layer",
                "use `center`, `top right`, `50% 50%`, or edge-offset pairs",
            ));
        }
        let refs: Vec<&CssValue> = items.iter().collect();
        if !is_valid_position_with_vars(&refs, true, 4) {
            return Err(unsupported!(
                "background-position",
                raw_value,
                "invalid `background-position` syntax",
                "use `center`, `left top`, `50% 50%`, or valid edge-offset pairs",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s03_background_position_axis(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    is_x: bool,
) -> Result<(), CapabilityError> {
    let (start_kw, end_kw) = if is_x {
        ("left", "right")
    } else {
        ("top", "bottom")
    };
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "empty background-position axis list",
            "use an alignment keyword, length, or percentage",
        ));
    }
    for layer in layers {
        let Some(items) = space_items(layer) else {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "invalid background-position axis value",
                "use an alignment keyword, length, or percentage",
            ));
        };
        let ok = match items {
            [single] => {
                matches!(single, CssValue::Var { .. })
                    || as_ident_lower(single)
                        .as_deref()
                        .is_some_and(|kw| kw == start_kw || kw == end_kw || kw == "center")
                    || is_length_percentage(single)
            }
            [edge, off] => {
                (matches!(edge, CssValue::Var { .. })
                    || as_ident_lower(edge)
                        .as_deref()
                        .is_some_and(|kw| kw == start_kw || kw == end_kw))
                    && is_length_percentage(off)
            }
            _ => false,
        };
        if !ok {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "invalid background-position axis component",
                "use an alignment keyword, length, percentage, or `<edge> <offset>`",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_layer_repeat_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "empty layer repeat list",
            "use `repeat`, `no-repeat`, `repeat-x`, `repeat-y`, `round`, or `space`",
        ));
    }
    let is_axis_kw = |v: &CssValue| {
        matches!(v, CssValue::Var { .. })
            || matches!(
                as_ident_lower(v).as_deref(),
                Some("repeat" | "no-repeat" | "round" | "space")
            )
    };
    for layer in layers {
        let Some(items) = space_items(layer) else {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "invalid layer repeat entry",
                "use `repeat`, `no-repeat`, `repeat-x`, `repeat-y`, `round`, or `space`",
            ));
        };
        let ok = match items {
            [single] => {
                is_axis_kw(single)
                    || matches!(
                        as_ident_lower(single).as_deref(),
                        Some("repeat-x" | "repeat-y")
                    )
            }
            [a, b] => is_axis_kw(a) && is_axis_kw(b),
            _ => false,
        };
        if !ok {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "invalid layer repeat value",
                "use `repeat`, `no-repeat`, `repeat-x`, `repeat-y`, `round`, or `space`",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s03_background_repeat(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_layer_repeat_list("background-repeat", value, raw_value)
}

pub(super) fn check_s03_background_box(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    allow_text: bool,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "empty background box list",
            "use `border-box`, `padding-box`, or `content-box`",
        ));
    }
    for layer in layers {
        if matches!(layer, CssValue::Var { .. }) {
            continue;
        }
        let ok = match as_ident_lower(layer).as_deref() {
            Some("border-box" | "padding-box" | "content-box") => true,
            Some("text") if allow_text => true,
            _ => false,
        };
        if !ok {
            return Err(unsupported!(
                prop_name,
                raw_value,
                if allow_text {
                    "unsupported `background-clip` value"
                } else {
                    "unsupported `background-origin` value"
                },
                if allow_text {
                    "use `border-box`, `padding-box`, `content-box`, or `text`"
                } else {
                    "use `border-box`, `padding-box`, or `content-box`"
                },
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s03_transform_origin(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "transform-origin",
            raw_value,
            "invalid `transform-origin` syntax",
            "use 1 or 2 2D position values such as `center`, `top left`, or `50% 50%`",
        ));
    };
    if items.len() == 3 {
        return Err(unsupported!(
            "transform-origin",
            raw_value,
            "3D `transform-origin` Z offset is outside ZenUI's 2D paint transform model",
            "provide 1 or 2 2D coordinates such as `center` or `0 0`",
        ));
    }
    if !(1..=2).contains(&items.len()) {
        return Err(unsupported!(
            "transform-origin",
            raw_value,
            "`transform-origin` expects 1 or 2 2D position values",
            "use `center`, `top left`, or `<x> <y>`",
        ));
    }
    let refs: Vec<&CssValue> = items.iter().collect();
    if is_valid_position_with_vars(&refs, false, 2) {
        Ok(())
    } else {
        Err(unsupported!(
            "transform-origin",
            raw_value,
            "invalid 2D `transform-origin` coordinate pair",
            "use `center`, `top left`, `right bottom`, or `<x> <y>` lengths/percentages",
        ))
    }
}

pub(super) fn check_s03_optional_color(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    keyword: &'static str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some(keyword) || is_color_value(value) {
        Ok(())
    } else {
        Err(unsupported!(
            prop_name,
            raw_value,
            "expected a CSS color or keyword value",
            if keyword == "none" {
                "use `none` or a CSS color such as `currentColor` or `#111827`"
            } else {
                "use `auto` or a CSS color such as `currentColor` or `#2563eb`"
            },
        ))
    }
}

fn validate_single_text_shadow_layer(
    layer: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(layer) else {
        return Err(unsupported!(
            "text-shadow",
            raw_value,
            "invalid `text-shadow` syntax",
            "use `none` or `<offset-x> <offset-y> [<blur>] [<color>]`",
        ));
    };
    // 24 状态自动机：`(lengths: 0..=3, run: 0..=2, has_color: 0..=1)`；第 3 个长度禁止负字面量模糊半径。
    const fn bit(lengths: usize, run: usize, color: usize) -> u32 {
        1u32 << ((lengths * 3 + run) * 2 + color)
    }
    fn for_each(mut m: u32, mut f: impl FnMut(usize, usize, usize)) {
        while m != 0 {
            let idx = m.trailing_zeros() as usize;
            m &= m - 1;
            let color = idx & 1;
            let lr = idx >> 1;
            f(lr / 3, lr % 3, color);
        }
    }
    let step_color = |m: u32| -> u32 {
        let mut next = 0u32;
        for_each(m, |l, run, c| {
            if c == 0 {
                let nr = if run == 1 { 2 } else { run };
                next |= bit(l, nr, 1);
            }
        });
        next
    };
    let step_len = |m: u32, is_neg_lit: bool| -> u32 {
        let mut next = 0u32;
        for_each(m, |l, run, c| {
            if run != 2 && l < 3 && !(l == 2 && is_neg_lit) {
                next |= bit(l + 1, 1, c);
            }
        });
        next
    };
    let mut states = bit(0, 0, 0);
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            for _ in 0..4 {
                let next = states | step_len(states, false) | step_color(states);
                if next == states {
                    break;
                }
                states = next;
            }
        } else if is_length_value(item) {
            let is_neg = !is_non_negative_length_value(item);
            states = step_len(states, is_neg);
        } else if is_color_value(item) {
            states = step_color(states);
        } else {
            return Err(unsupported!(
                "text-shadow",
                raw_value,
                "unsupported token in `text-shadow`",
                "use `none` or `<offset-x> <offset-y> [<blur>] [<color>]`",
            ));
        }
        if states == 0 {
            return Err(unsupported!(
                "text-shadow",
                raw_value,
                "`text-shadow` requires 2 or 3 contiguous lengths (non-negative blur) and at most one color",
                "use `<offset-x> <offset-y> [<blur>] [<color>]`",
            ));
        }
    }
    let mut ok = false;
    for_each(states, |l, _, _| {
        if (2..=3).contains(&l) {
            ok = true;
        }
    });
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "text-shadow",
            raw_value,
            "`text-shadow` requires 2 or 3 contiguous lengths and at most one color",
            "use `<offset-x> <offset-y> [<blur>] [<color>]`",
        ))
    }
}

pub(super) fn check_s03_text_shadow(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            "text-shadow",
            raw_value,
            "invalid empty `text-shadow` list",
            "use `none` or a valid text shadow layer",
        ));
    }
    for layer in layers {
        validate_single_text_shadow_layer(layer, raw_value)?;
    }
    Ok(())
}

pub(super) fn check_s03_font_style(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(kw.as_str(), "normal" | "italic" | "oblique")
    {
        return Ok(());
    }
    if let Some([kw, ang]) = space_items(value)
        && as_ident_lower(kw).as_deref() == Some("oblique")
        && is_angle_value(ang)
    {
        if let CssValue::Dimension { value: v, unit } = ang {
            let deg = match unit {
                zenui_css_value_parse::value::Unit::Deg => *v,
                zenui_css_value_parse::value::Unit::Rad => *v * (180.0 / std::f64::consts::PI),
                zenui_css_value_parse::value::Unit::Turn => *v * 360.0,
                zenui_css_value_parse::value::Unit::Grad => *v * 0.9,
                _ => f64::NAN,
            };
            if !(-90.0..=90.0).contains(&deg) {
                return Err(unsupported!(
                    "font-style",
                    raw_value,
                    "`font-style: oblique <angle>` angle must be within `-90deg..=90deg`",
                    "use `normal`, `italic`, `oblique`, or `oblique -90deg..90deg`",
                ));
            }
        }
        return Ok(());
    }
    Err(unsupported!(
        "font-style",
        raw_value,
        "invalid `font-style` value",
        "use `normal`, `italic`, `oblique`, or `oblique <angle>`",
    ))
}

pub(super) fn check_s03_font_stretch(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "ultra-condensed"
                | "extra-condensed"
                | "condensed"
                | "semi-condensed"
                | "normal"
                | "semi-expanded"
                | "expanded"
                | "extra-expanded"
                | "ultra-expanded"
        )
    {
        return Ok(());
    }
    let ok = match value {
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::Percentage, true),
        CssValue::Var { .. } => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "font-stretch",
            raw_value,
            "invalid `font-stretch` value",
            "use a standard stretch keyword (e.g. `condensed`, `normal`, `expanded`) or non-negative percentage",
        ))
    }
}

pub(super) fn check_s03_font_variant_numeric(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "font-variant-numeric",
            raw_value,
            "invalid `font-variant-numeric` value",
            "use `normal` or numeric feature keywords such as `tabular-nums`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported!(
            "font-variant-numeric",
            raw_value,
            "empty `font-variant-numeric` value",
            "use `normal` or numeric feature keywords such as `tabular-nums`",
        ));
    }
    if items.len() == 1 && as_ident_lower(&items[0]).as_deref() == Some("normal") {
        return Ok(());
    }
    let (mut fig, mut space, mut frac, mut ord, mut slash) = (false, false, false, false, false);
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        let ok = match as_ident_lower(item).as_deref() {
            Some("ordinal") if !ord => {
                ord = true;
                true
            }
            Some("slashed-zero") if !slash => {
                slash = true;
                true
            }
            Some("lining-nums" | "oldstyle-nums") if !fig => {
                fig = true;
                true
            }
            Some("proportional-nums" | "tabular-nums") if !space => {
                space = true;
                true
            }
            Some("diagonal-fractions" | "stacked-fractions") if !frac => {
                frac = true;
                true
            }
            _ => false,
        };
        if !ok {
            return Err(unsupported!(
                "font-variant-numeric",
                raw_value,
                "invalid or conflicting `font-variant-numeric` keyword",
                "use `normal` or unique keywords from `ordinal`, `slashed-zero`, `lining-nums`/`oldstyle-nums`, `proportional-nums`/`tabular-nums`, `diagonal-fractions`/`stacked-fractions`",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s03_text_decoration_thickness(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(as_ident_lower(value).as_deref(), Some("auto" | "from-font"))
        || is_non_negative_length_percentage(value)
    {
        Ok(())
    } else {
        Err(unsupported!(
            "text-decoration-thickness",
            raw_value,
            "`text-decoration-thickness` expects `auto`, `from-font`, or a non-negative length/percentage",
            "use `auto`, `from-font`, `2px`, or `10%`",
        ))
    }
}

pub(super) fn check_s03_text_underline_offset(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("auto") || is_length_percentage(value) {
        Ok(())
    } else {
        Err(unsupported!(
            "text-underline-offset",
            raw_value,
            "`text-underline-offset` expects `auto` or a CSS length/percentage",
            "use `auto`, `2px`, or `0.2em`",
        ))
    }
}

pub(super) fn check_s03_line_clamp(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let positive_lit = match value {
        CssValue::Number(n) => n.is_finite() && n.fract() == 0.0 && *n >= 1.0,
        CssValue::Calc(_) | CssValue::Var { .. } => is_integer_value(value),
        _ => false,
    };
    if positive_lit && top_level_numbers_are_integers(raw_value) {
        Ok(())
    } else {
        Err(unsupported!(
            "-webkit-line-clamp",
            raw_value,
            "`-webkit-line-clamp` expects `none` or a positive integer",
            "use `none` or a positive integer such as `2` or `3`",
        ))
    }
}
