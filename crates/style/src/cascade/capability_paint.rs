//! S01 能力矩阵的绘制（边框、背景、阴影、变换、过渡、动画、网格）与规则条件校验。

use zenui_css::at_rule::{ContainerFeature, MediaFeature};
use zenui_css::parser::RuleCondition;
use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_values::{
    as_ident_lower, deferred, is_angle_unit, is_border_width_token, is_color_value,
    is_finite_number, is_integer_value, is_length_percentage, is_length_unit, is_length_value,
    is_time_unit, is_timing_function, space_items, unsupported,
};

pub(super) fn check_s01_border_color(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_color_value(value) {
        return Ok(());
    }
    if let Some(items) = space_items(value)
        && items.len() > 1
        && items.len() <= 4
        && items.iter().all(is_color_value)
    {
        return Err(deferred(
            "border-color",
            raw_value,
            "S03",
            "per-side `border-color` values land in step S03 (S01 supports one uniform border color)",
            Some("use a single uniform `border-color` in S01"),
        ));
    }
    Err(unsupported(
        "border-color",
        raw_value,
        "expected a single CSS color value for `border-color`",
        "use a single CSS color such as `#e5e7eb` or `var(--color-border)`",
    ))
}

pub(super) fn check_s01_border_radius(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_length_percentage(value) {
        return Ok(());
    }
    if let Some(items) = space_items(value)
        && items.len() > 1
    {
        let valid_multi = items
            .iter()
            .all(|it| is_length_percentage(it) || matches!(it, CssValue::Delim('/')));
        if valid_multi {
            return Err(deferred(
                "border-radius",
                raw_value,
                "S03",
                "per-corner and elliptical `border-radius` values land in step S03 (S01 supports one uniform corner radius)",
                Some("use a single uniform `border-radius` such as `8px` or `rounded-lg` in S01"),
            ));
        }
    }
    Err(unsupported(
        "border-radius",
        raw_value,
        "`border-radius` expects a CSS length or percentage",
        "use a uniform length such as `8px`, `0.5rem`, or `calc(infinity * 1px)`",
    ))
}

pub(super) fn check_s01_stroke_style_only(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "solid" | "none") {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset" | "hidden"
        ) {
            return Err(deferred(
                prop_name,
                raw_value,
                "S03",
                "non-solid border and outline strokes land in step S03",
                Some("use `solid` or `none` in S01"),
            ));
        }
    }
    if let Some(items) = space_items(value)
        && items.len() > 1
        && items.len() <= 4
    {
        return Err(deferred(
            prop_name,
            raw_value,
            "S03",
            "per-side border styles land in step S03 (S01 supports a single uniform style)",
            Some("use a single `solid` or `none` value in S01"),
        ));
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "unsupported border/outline style value",
        "use `solid` or `none`",
    ))
}

pub(super) fn check_s01_stroke_shorthand(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid border/outline shorthand",
            "use `<width> solid <color>` or `none`",
        ));
    };
    if items.is_empty() || items.len() > 3 {
        return Err(unsupported(
            prop_name,
            raw_value,
            "border/outline shorthand accepts 1 to 3 components (`<width> <style> <color>`)",
            "use `<width> solid <color>` or `none`",
        ));
    }
    let mut saw_width = false;
    let mut saw_style = false;
    let mut saw_color = false;
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        if let Some(kw) = as_ident_lower(item) {
            if matches!(kw.as_str(), "solid" | "none") {
                if saw_style {
                    return Err(unsupported(
                        prop_name,
                        raw_value,
                        "duplicate style token in shorthand",
                        "specify at most one border/outline style",
                    ));
                }
                saw_style = true;
                continue;
            }
            if matches!(
                kw.as_str(),
                "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset" | "hidden"
            ) {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S03",
                    "non-solid border and outline strokes land in step S03",
                    Some("use `solid` or `none` in S01"),
                ));
            }
        }
        if !saw_width && is_border_width_token(item) {
            saw_width = true;
            continue;
        }
        if !saw_color && is_color_value(item) {
            saw_color = true;
            continue;
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "unsupported component in border/outline shorthand",
            "use `<width> solid <color>` or `none`",
        ));
    }
    Ok(())
}

pub(super) fn check_s01_border_width_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid border/outline width",
            "use a CSS length such as `1px` or `0`",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unexpected number of border width components",
            "provide 1 to 4 border widths",
        ));
    }
    for item in items {
        if !is_border_width_token(item) {
            return Err(unsupported(
                prop_name,
                raw_value,
                "invalid border/outline width token",
                "use a CSS length (`1px`, `0`, `thin`, `medium`, `thick`) or `var(--...)`",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s01_background(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_color_value(value) || as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    // 检查是否包含 `background-attachment`（永久不支持）。
    if contains_ident_recursive(value, &["fixed", "local", "scroll"]) {
        return Err(unsupported(
            "background",
            raw_value,
            "fixed/local/scroll `background-attachment` is not supported in ZenUI",
            "use a solid `background-color` or position a dedicated background layer explicitly",
        ));
    }
    // 其余图片层、渐变、多层逗号列表、repeat/position/size/clip/origin 均归入 S03。
    if matches!(
        value,
        CssValue::List { .. } | CssValue::Function { .. } | CssValue::Ident(_)
    ) {
        return Err(deferred(
            "background",
            raw_value,
            "S03",
            "background image layers, gradients, repeat/position/size/clip/origin, and multi-layer shorthands land in step S03",
            Some("use a single solid or `color-mix()` `background-color` in S01"),
        ));
    }
    Err(unsupported(
        "background",
        raw_value,
        "unsupported `background` shorthand value",
        "use a single solid or `color-mix()` `background-color`",
    ))
}

fn contains_ident_recursive(v: &CssValue, targets: &[&str]) -> bool {
    match v {
        CssValue::Ident(kw) => targets.contains(&kw.to_ascii_lowercase().as_str()),
        CssValue::List { items, .. } => {
            items.iter().any(|it| contains_ident_recursive(it, targets))
        }
        _ => false,
    }
}

pub(super) fn check_s01_box_shadow(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if matches!(
        value,
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
    ) {
        return Err(deferred(
            "box-shadow",
            raw_value,
            "S03",
            "multi-layer shadow lists land in step S03 (S01 supports a single non-inset shadow)",
            Some("use a single `box-shadow` value in S01"),
        ));
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "box-shadow",
            raw_value,
            "invalid `box-shadow` syntax",
            "use `none` or `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ));
    };
    let mut length_count = 0usize;
    let mut color_count = 0usize;
    for item in items {
        if as_ident_lower(item).as_deref() == Some("inset") {
            return Err(deferred(
                "box-shadow",
                raw_value,
                "S03",
                "`inset` box shadows land in step S03 (S01 `Shadow` paints outer shadows only)",
                Some("use an outer `box-shadow` without `inset` in S01"),
            ));
        }
        if matches!(item, CssValue::Var { .. }) {
            // `var(...)` 在解析期既可能代表颜色也可能代表长度，按长度优先或颜色兜底放行。
            if length_count < 4 {
                length_count += 1;
            } else {
                color_count += 1;
            }
            continue;
        }
        if is_length_value(item) {
            length_count += 1;
            continue;
        }
        if is_color_value(item) {
            color_count += 1;
            continue;
        }
        return Err(unsupported(
            "box-shadow",
            raw_value,
            "unsupported token in `box-shadow`",
            "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ));
    }
    if (2..=4).contains(&length_count) && color_count <= 1 {
        Ok(())
    } else {
        Err(unsupported(
            "box-shadow",
            raw_value,
            "`box-shadow` requires 2 to 4 lengths and at most one color",
            "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ))
    }
}

pub(super) fn check_s01_transform(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "transform",
            raw_value,
            "invalid `transform` syntax",
            "use `none` or 2D `translate`, `scale`, and `rotate` functions",
        ));
    };
    for item in items {
        match item {
            CssValue::Var { .. } => {}
            CssValue::Function { name, .. } => {
                let lower = name.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "translate"
                        | "translatex"
                        | "translatey"
                        | "scale"
                        | "scalex"
                        | "scaley"
                        | "rotate"
                        | "rotatez"
                ) {
                    continue;
                }
                if matches!(
                    lower.as_str(),
                    "matrix3d"
                        | "perspective"
                        | "rotate3d"
                        | "rotatex"
                        | "rotatey"
                        | "scale3d"
                        | "scalez"
                        | "translate3d"
                        | "translatez"
                ) {
                    return Err(unsupported(
                        "transform",
                        raw_value,
                        "3D transforms are outside ZenUI's 2D paint transform model",
                        "use 2D `translate`, `scale`, and `rotate`",
                    ));
                }
                if matches!(lower.as_str(), "skew" | "skewx" | "skewy" | "matrix") {
                    return Err(deferred(
                        "transform",
                        raw_value,
                        "S03",
                        "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                        Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                    ));
                }
                return Err(unsupported(
                    "transform",
                    raw_value,
                    "unknown or unsupported `transform` function",
                    "use 2D `translate`, `scale`, or `rotate`",
                ));
            }
            _ => {
                return Err(unsupported(
                    "transform",
                    raw_value,
                    "invalid `transform` token",
                    "use `none` or 2D `translate`, `scale`, and `rotate` functions",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn check_s01_translate(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "translate",
            raw_value,
            "invalid `translate` value",
            "use `none` or 2D `<x> [<y>]` lengths/percentages",
        ));
    };
    if items.len() >= 3 {
        return Err(unsupported(
            "translate",
            raw_value,
            "3D `translate` (Z axis) is outside ZenUI's 2D paint transform model",
            "use 2D `translate: <x> <y>`",
        ));
    }
    if items.iter().all(is_length_percentage) {
        Ok(())
    } else {
        Err(unsupported(
            "translate",
            raw_value,
            "`translate` components must be CSS lengths or percentages",
            "use lengths or percentages such as `translate: 8px 4px`",
        ))
    }
}

pub(super) fn check_s01_scale(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "scale",
            raw_value,
            "invalid `scale` value",
            "use `none` or 2D `<x> [<y>]` numbers/percentages",
        ));
    };
    if items.len() >= 3 {
        return Err(unsupported(
            "scale",
            raw_value,
            "3D `scale` (Z axis) is outside ZenUI's 2D paint transform model",
            "use 2D `scale: <x> <y>`",
        ));
    }
    if items
        .iter()
        .all(|it| is_finite_number(it) || matches!(it, CssValue::Percentage(p) if p.is_finite()))
    {
        Ok(())
    } else {
        Err(unsupported(
            "scale",
            raw_value,
            "`scale` components must be numbers or percentages",
            "use numbers or percentages such as `scale: 1.05` or `scale: 50% 100%`",
        ))
    }
}

pub(super) fn check_s01_rotate(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if let Some(items) = space_items(value)
        && items.len() >= 2
    {
        return Err(unsupported(
            "rotate",
            raw_value,
            "3D axis `rotate` is outside ZenUI's 2D paint transform model",
            "use a single 2D angle such as `rotate: 45deg`",
        ));
    }
    if matches!(value, CssValue::Dimension { value: v, unit } if v.is_finite() && is_angle_unit(unit))
        || matches!(value, CssValue::Number(n) if *n == 0.0)
        || matches!(value, CssValue::Calc(_))
    {
        Ok(())
    } else {
        Err(unsupported(
            "rotate",
            raw_value,
            "`rotate` expects `none` or a 2D angle (`deg`, `rad`, `turn`, `grad`)",
            "use a single 2D angle such as `rotate: 45deg`",
        ))
    }
}

/// 判断单个属性名是否属于 S01 `interpolate_paint` 可处理的 paint 过渡目标。
fn is_s01_paint_transition_target(name: &str) -> bool {
    if name.starts_with("--") {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "none"
            | "color"
            | "background-color"
            | "border-color"
            | "outline-color"
            | "text-decoration-color"
            | "fill"
            | "stroke"
            | "opacity"
            | "border-radius"
            | "box-shadow"
            | "transform"
            | "translate"
            | "scale"
            | "rotate"
    )
}

pub(super) fn check_s01_transition_property(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    match value {
        CssValue::Wide(_) | CssValue::Var { .. } => Ok(()),
        CssValue::Ident(kw) if is_s01_paint_transition_target(kw) => Ok(()),
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => {
            for item in items {
                check_s01_transition_property(item, raw_value)?;
            }
            Ok(())
        }
        _ => Err(deferred(
            "transition-property",
            raw_value,
            "S06",
            "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
            Some(
                "use `transition-colors`, `transition-opacity`, `transition-shadow`, `transition-transform`, or `transition-none` in S01",
            ),
        )),
    }
}

pub(super) fn check_s01_transition_duration(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(
        value,
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
    ) {
        return Err(deferred(
            "transition-duration",
            raw_value,
            "S06",
            "multi-layer transition duration lists land in step S06",
            Some("specify a single duration such as `150ms` in S01"),
        ));
    }
    if matches!(value, CssValue::Dimension { value: v, unit } if v.is_finite() && *v >= 0.0 && is_time_unit(unit))
        || matches!(value, CssValue::Number(n) if *n == 0.0)
        || matches!(value, CssValue::Calc(_))
    {
        Ok(())
    } else {
        Err(unsupported(
            "transition-duration",
            raw_value,
            "`transition-duration` expects a non-negative CSS time (`ms` or `s`)",
            "use a duration such as `150ms` or `0.2s`",
        ))
    }
}

pub(super) fn check_s01_transition_timing(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(
        value,
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
    ) {
        return Err(deferred(
            "transition-timing-function",
            raw_value,
            "S06",
            "multi-layer transition timing lists land in step S06",
            Some("specify a single timing function such as `ease` or `linear` in S01"),
        ));
    }
    if is_timing_function(value) {
        Ok(())
    } else {
        Err(unsupported(
            "transition-timing-function",
            raw_value,
            "unsupported `transition-timing-function` value",
            "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier(...)`, or `steps(...)`",
        ))
    }
}

pub(super) fn check_s01_transition_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(
        value,
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
    ) {
        return Err(deferred(
            "transition",
            raw_value,
            "S06",
            "multi-layer comma-separated `transition` lists land in step S06 (S01 supports one `PaintTransition`)",
            Some(
                "use a single paint transition declaration or Tailwind `transition-*` utility in S01",
            ),
        ));
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "transition",
            raw_value,
            "invalid `transition` shorthand",
            "use `transition: opacity 150ms ease` or `transition: none`",
        ));
    };
    let mut time_count = 0usize;
    let mut saw_property = false;
    for item in items {
        match item {
            CssValue::Dimension {
                value: v,
                unit: Unit::S | Unit::Ms,
            } if v.is_finite() && *v >= 0.0 => {
                time_count += 1;
                if time_count >= 2 {
                    return Err(deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "`transition-delay` scheduling lands with extended transitions in step S06",
                        Some("omit the delay term in S01"),
                    ));
                }
            }
            CssValue::Var { .. } => {
                saw_property = true;
            }
            CssValue::Ident(kw) => {
                let lower = kw.to_ascii_lowercase();
                if lower == "allow-discrete" {
                    return Err(deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "discrete transitions (`allow-discrete`) land in step S06",
                        None,
                    ));
                }
                if matches!(
                    lower.as_str(),
                    "ease"
                        | "linear"
                        | "ease-in"
                        | "ease-out"
                        | "ease-in-out"
                        | "step-start"
                        | "step-end"
                        | "normal"
                ) {
                    continue;
                }
                if is_s01_paint_transition_target(kw) {
                    saw_property = true;
                    continue;
                }
                return Err(deferred(
                    "transition",
                    raw_value,
                    "S06",
                    "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
                    Some(
                        "transition paint properties (`color`, `background-color`, `opacity`, `transform`, etc.) in S01",
                    ),
                ));
            }
            v if is_timing_function(v) => {}
            _ => {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "invalid component in `transition` shorthand",
                    "use `<paint-property> <duration> [<easing>]` or `none`",
                ));
            }
        }
    }
    if !saw_property {
        return Err(deferred(
            "transition",
            raw_value,
            "S06",
            "omitting the property name in `transition` implies `transition-property: all`, which lands in step S06",
            Some(
                "name an explicit S01 paint property (e.g. `transition: opacity 150ms ease`) in S01",
            ),
        ));
    }
    Ok(())
}

pub(super) fn check_s01_animation(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    match value {
        CssValue::Wide(_) => Ok(()),
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none") => Ok(()),
        CssValue::Var { name, .. } if name == "--animate-spin" || name == "--animate-pulse" => {
            Ok(())
        }
        _ => Err(deferred(
            "animation",
            raw_value,
            "S06",
            "arbitrary CSS `@keyframes` animations land in step S06 (S01 supports `none`, `animate-spin`, and `animate-pulse`)",
            Some("use `animation: none`, `animate-spin`, or `animate-pulse` in S01"),
        )),
    }
}

pub(super) fn check_s01_grid_placement(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid placement value",
            "use `auto`, an integer, `span <n>`, or `<start> / <end>`",
        ));
    };
    let is_valid_side = |side: &[CssValue]| -> bool {
        match side {
            [CssValue::Var { .. }] => true,
            [v] if as_ident_lower(v).as_deref() == Some("auto") => true,
            [v] if is_integer_value(v) => true,
            [a, b]
                if as_ident_lower(a).as_deref() == Some("span")
                    && (is_integer_value(b) || matches!(b, CssValue::Var { .. })) =>
            {
                true
            }
            _ => false,
        }
    };
    if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
        let lhs = &items[..slash];
        let rhs = &items[slash + 1..];
        if !lhs.is_empty() && !rhs.is_empty() && is_valid_side(lhs) && is_valid_side(rhs) {
            return Ok(());
        }
    } else if is_valid_side(items) {
        return Ok(());
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "invalid grid placement value",
        "use `auto`, an integer, `span <n>`, or `<start> / <end>`",
    ))
}

fn is_grid_track_item(v: &CssValue) -> bool {
    match v {
        CssValue::Var { .. } | CssValue::Calc(_) => true,
        CssValue::Ident(kw) => matches!(
            kw.to_ascii_lowercase().as_str(),
            "none" | "auto" | "min-content" | "max-content"
        ),
        CssValue::Dimension { value, unit } => {
            value.is_finite() && (is_length_unit(unit) || matches!(unit, Unit::Fr))
        }
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Number(n) => *n == 0.0,
        CssValue::Function { name, .. } => matches!(
            name.to_ascii_lowercase().as_str(),
            "minmax" | "repeat" | "fit-content"
        ),
        _ => false,
    }
}

pub(super) fn check_s01_grid_tracks(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid track sizing list",
            "use `none`, `auto`, lengths, `fr` tracks, `minmax(...)`, or `repeat(...)`",
        ));
    };
    if !items.is_empty() && items.iter().all(is_grid_track_item) {
        Ok(())
    } else {
        Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid track sizing token",
            "use `none`, `auto`, lengths, `fr` tracks, `minmax(...)`, or `repeat(...)`",
        ))
    }
}

pub(super) fn check_rule_condition(cond: &RuleCondition) -> Result<(), CapabilityError> {
    match cond {
        RuleCondition::StartingStyle => Err(CapabilityError::new(
            "@starting-style",
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "`@starting-style` entry transitions land in step S06",
                suggestion: None,
            },
        )),
        RuleCondition::Media(list) => {
            for query in &list.queries {
                for feat in &query.features {
                    match feat {
                        MediaFeature::Width { value, .. } | MediaFeature::Height { value, .. } => {
                            if !is_length_value(value) {
                                return Err(CapabilityError::new(
                                    "@media",
                                    CapabilityStatus::Unsupported {
                                        reason: "`@media` width/height conditions require a CSS length",
                                        suggestion: "use a length such as `48rem`, `640px`, or `calc(...)`",
                                    },
                                ));
                            }
                        }
                        MediaFeature::Orientation(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "portrait" | "landscape"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (orientation: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`orientation` only accepts `portrait` or `landscape`",
                                    suggestion: "use `(orientation: portrait)` or `(orientation: landscape)`",
                                },
                            ));
                        }
                        MediaFeature::PrefersColorScheme(v)
                            if !matches!(v.to_ascii_lowercase().as_str(), "light" | "dark") =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (prefers-color-scheme: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`prefers-color-scheme` only accepts `light` or `dark`",
                                    suggestion: "use `(prefers-color-scheme: light)` or `(prefers-color-scheme: dark)`",
                                },
                            ));
                        }
                        MediaFeature::PrefersReducedMotion(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "no-preference" | "reduce"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (prefers-reduced-motion: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`prefers-reduced-motion` only accepts `no-preference` or `reduce`",
                                    suggestion: "use `(prefers-reduced-motion: reduce)` or `(prefers-reduced-motion: no-preference)`",
                                },
                            ));
                        }
                        MediaFeature::PrefersContrast(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "no-preference" | "more" | "less" | "custom"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (prefers-contrast: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`prefers-contrast` only accepts `no-preference`, `more`, `less`, or `custom`",
                                    suggestion: "use `(prefers-contrast: more)` or `(prefers-contrast: less)`",
                                },
                            ));
                        }
                        MediaFeature::ForcedColors(v)
                            if !matches!(v.to_ascii_lowercase().as_str(), "none" | "active") =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (forced-colors: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`forced-colors` only accepts `none` or `active`",
                                    suggestion: "use `(forced-colors: active)` or `(forced-colors: none)`",
                                },
                            ));
                        }
                        MediaFeature::Pointer(v) | MediaFeature::AnyPointer(v)
                            if !matches!(
                                v.to_ascii_lowercase().as_str(),
                                "none" | "coarse" | "fine"
                            ) =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (pointer: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`pointer`/`any-pointer` only accept `none`, `coarse`, or `fine`",
                                    suggestion: "use `none`, `coarse`, or `fine`",
                                },
                            ));
                        }
                        MediaFeature::Hover(v) | MediaFeature::AnyHover(v)
                            if !matches!(v.to_ascii_lowercase().as_str(), "none" | "hover") =>
                        {
                            return Err(CapabilityError::new(
                                format!("@media (hover: {v})"),
                                CapabilityStatus::Unsupported {
                                    reason: "`hover`/`any-hover` only accept `none` or `hover`",
                                    suggestion: "use `(hover: hover)` or `(hover: none)`",
                                },
                            ));
                        }
                        MediaFeature::Other { name, .. } => {
                            return Err(CapabilityError::new(
                                format!("@media ({name})"),
                                CapabilityStatus::Unsupported {
                                    reason: "unsupported `@media` feature in ZenUI",
                                    suggestion: "use supported width/height, color-scheme, reduced-motion, contrast, forced-colors, orientation, or pointer queries",
                                },
                            ));
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Container(cq) => {
            for feat in &cq.features {
                match feat {
                    ContainerFeature::InlineSize { value, .. }
                    | ContainerFeature::BlockSize { value, .. } => {
                        if !is_length_value(value) {
                            return Err(CapabilityError::new(
                                "@container",
                                CapabilityStatus::Unsupported {
                                    reason: "`@container` size conditions require a CSS length",
                                    suggestion: "use a length such as `30rem`, `480px`, or `calc(...)`",
                                },
                            ));
                        }
                    }
                    ContainerFeature::Other(name) => {
                        return Err(CapabilityError::new(
                            format!("@container {name}(…)"),
                            CapabilityStatus::Unsupported {
                                reason: "unsupported `@container` query function in ZenUI",
                                suggestion: "use inline-size or block-size range conditions",
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        RuleCondition::Supports(_) => Ok(()),
    }
}
