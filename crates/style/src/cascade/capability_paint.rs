//! S01 能力矩阵的绘制（边框、背景、阴影、变换、过渡、动画、网格）校验。

use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{CalcExpected, check_calc_type};
use super::capability_values::{
    TimingStatus, as_ident_lower, classify_timing_function, deferred, is_angle_value,
    is_border_width_token, is_color_value, is_finite_number, is_length_percentage, is_length_unit,
    is_length_value, is_non_negative_length_percentage, is_non_negative_length_value,
    is_number_or_percentage, is_time_unit, space_items, top_level_numbers_are_integers,
    unsupported,
};
use super::property::PropertyId;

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
    if is_non_negative_length_percentage(value) {
        return Ok(());
    }
    // `0 / 0` 会被值解析器折叠为 `CssValue::Ratio { 0.0, 0.0 }`，按 CSS 背景与边框规范属于合法椭圆圆角。
    if matches!(
        value,
        CssValue::Ratio {
            numerator,
            denominator
        } if *numerator == 0.0 && *denominator == 0.0
    ) {
        return Err(deferred(
            "border-radius",
            raw_value,
            "S03",
            "per-corner and elliptical `border-radius` values land in step S03 (S01 supports one uniform corner radius)",
            Some("use a single uniform `border-radius` such as `8px` or `rounded-lg` in S01"),
        ));
    }
    if let Some(items) = space_items(value)
        && items.len() > 1
    {
        let slashes: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| matches!(it, CssValue::Delim('/')).then_some(i))
            .collect();
        let valid_side = |side: &[CssValue]| {
            (1..=4).contains(&side.len()) && side.iter().all(is_non_negative_length_percentage)
        };
        let valid_multi = match slashes.as_slice() {
            [] => valid_side(items),
            &[slash] => valid_side(&items[..slash]) && valid_side(&items[slash + 1..]),
            _ => false,
        };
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
        "`border-radius` expects a non-negative CSS length or percentage",
        "use a uniform non-negative length such as `8px`, `0.5rem`, or `calc(infinity * 1px)`",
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
            "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
        ) || (kw == "hidden" && prop_name != "outline-style")
            || (kw == "auto" && prop_name == "outline-style")
        {
            return Err(deferred(
                prop_name,
                raw_value,
                "S03",
                "non-solid border and outline strokes land in step S03",
                Some("use `solid` or `none` in S01"),
            ));
        }
    }
    if prop_name != "outline-style"
        && let Some(items) = space_items(value)
        && items.len() > 1
        && items.len() <= 4
        && items.iter().all(|it| {
            matches!(it, CssValue::Var { .. })
                || matches!(
                    as_ident_lower(it).as_deref(),
                    Some(
                        "solid"
                            | "none"
                            | "dashed"
                            | "dotted"
                            | "double"
                            | "groove"
                            | "ridge"
                            | "inset"
                            | "outset"
                            | "hidden"
                    )
                )
        })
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
    let mut saw_deferred_style = false;
    let mut saw_color = false;
    let is_outline = prop_name == "outline";
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        if let Some(kw) = as_ident_lower(item) {
            let is_supported_style = matches!(kw.as_str(), "solid" | "none");
            // 按 CSS UI Level 4 与 Chrome：`outline` 简写中的 `auto` 属于 `<outline-style>`（如 `outline: auto` / `outline: 2px auto red`），
            // 而 `hidden` 仅对 `border` 有效。
            let is_deferred_style = matches!(
                kw.as_str(),
                "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
            ) || (!is_outline && kw == "hidden")
                || (is_outline && kw == "auto");
            if is_supported_style || is_deferred_style {
                if saw_style {
                    return Err(unsupported(
                        prop_name,
                        raw_value,
                        "duplicate style token in shorthand",
                        "specify at most one border/outline style",
                    ));
                }
                saw_style = true;
                saw_deferred_style |= is_deferred_style;
                continue;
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
    if saw_deferred_style {
        return Err(deferred(
            prop_name,
            raw_value,
            "S03",
            "non-solid border and outline strokes land in step S03",
            Some("use `solid` or `none` in S01"),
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
    // 仅对合法的 CSS 背景图层/渐变/平铺/定位/尺寸/裁剪/多层简写返回 Deferred(S03)；非法标识符直接报 Unsupported。
    if is_deferred_s03_background(value) {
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

fn is_deferred_s03_background_token(v: &CssValue) -> bool {
    match v {
        CssValue::Delim('/') => true,
        CssValue::Function { name, .. } => {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "url"
                    | "linear-gradient"
                    | "radial-gradient"
                    | "conic-gradient"
                    | "repeating-linear-gradient"
                    | "repeating-radial-gradient"
                    | "repeating-conic-gradient"
                    | "image-set"
                    | "cross-fade"
            ) || is_color_value(v)
        }
        CssValue::Ident(kw) => matches!(
            kw.to_ascii_lowercase().as_str(),
            "none"
                | "repeat"
                | "repeat-x"
                | "repeat-y"
                | "no-repeat"
                | "space"
                | "round"
                | "top"
                | "bottom"
                | "left"
                | "right"
                | "center"
                | "cover"
                | "contain"
                | "auto"
                | "border-box"
                | "padding-box"
                | "content-box"
                | "text"
        ),
        other => is_color_value(other) || is_length_percentage(other),
    }
}

fn is_deferred_s03_background(v: &CssValue) -> bool {
    match v {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => !items.is_empty() && items.iter().all(is_deferred_s03_background),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => !items.is_empty() && items.iter().all(is_deferred_s03_background_token),
        other => is_deferred_s03_background_token(other),
    }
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

fn validate_single_box_shadow_layer(
    layer: &CssValue,
    raw_value: &str,
) -> Result<bool, CapabilityError> {
    let Some(items) = space_items(layer) else {
        return Err(unsupported(
            "box-shadow",
            raw_value,
            "invalid `box-shadow` syntax",
            "use `none` or `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ));
    };
    // 用 60 状态位掩码自动机精确求解单层 `box-shadow`（含任意位置 `var()`）的可满足性：
    // `(lengths: 0..=4, run: 0=NotStarted|1=Active|2=Ended, has_color: 0..=1, has_inset: 0..=1)`。
    // 第 3 个长度（`lengths == 2`）为模糊半径（blur-radius），CSS 禁止负字面量；
    // 第 4 个长度（`lengths == 3`）为扩散半径（spread-radius），按 CSS Backgrounds & Borders Level 3 允许负值。
    const fn state_bit(lengths: usize, run: usize, color: usize, inset: usize) -> u64 {
        1u64 << (((lengths * 3 + run) * 2 + color) * 2 + inset)
    }
    fn for_each_state(mask: u64, mut f: impl FnMut(usize, usize, usize, usize)) {
        let mut rem = mask;
        while rem != 0 {
            let idx = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            let inset = idx & 1;
            let color = (idx >> 1) & 1;
            let lr = idx >> 2;
            let run = lr % 3;
            let lengths = lr / 3;
            f(lengths, run, color, inset);
        }
    }
    let step_inset = |mask: u64| -> u64 {
        let mut next = 0u64;
        for_each_state(mask, |l, run, c, i| {
            if i == 0 {
                let nr = if run == 1 { 2 } else { run };
                next |= state_bit(l, nr, c, 1);
            }
        });
        next
    };
    let step_color = |mask: u64| -> u64 {
        let mut next = 0u64;
        for_each_state(mask, |l, run, c, i| {
            if c == 0 {
                let nr = if run == 1 { 2 } else { run };
                next |= state_bit(l, nr, 1, i);
            }
        });
        next
    };
    let step_length = |mask: u64, is_neg_literal: bool| -> u64 {
        let mut next = 0u64;
        for_each_state(mask, |l, run, c, i| {
            if run != 2 && l < 4 && !(l == 2 && is_neg_literal) {
                next |= state_bit(l + 1, 1, c, i);
            }
        });
        next
    };

    let mut states = state_bit(0, 0, 0, 0);
    let mut explicit_color_count = 0usize;
    let mut explicit_inset_count = 0usize;
    let mut explicit_run = 0u8; // 0=NotStarted, 1=Active, 2=Ended
    let mut var_after_ended_run = false;

    for item in items {
        if as_ident_lower(item).as_deref() == Some("inset") {
            if explicit_run == 1 {
                explicit_run = 2;
            }
            explicit_inset_count += 1;
            states = step_inset(states);
        } else if matches!(item, CssValue::Var { .. }) {
            if explicit_run == 2 {
                var_after_ended_run = true;
            }
            // `var(...)` 可展开为任意 0 或多个合法阴影分量序列（至多 6 步即达传递闭包不动点）。
            for _ in 0..6 {
                let expanded =
                    states | step_length(states, false) | step_color(states) | step_inset(states);
                if expanded == states {
                    break;
                }
                states = expanded;
            }
        } else if is_length_value(item) {
            let is_neg_literal = !is_non_negative_length_value(item);
            explicit_run = 1;
            states = step_length(states, is_neg_literal);
        } else if is_color_value(item) {
            if explicit_run == 1 {
                explicit_run = 2;
            }
            explicit_color_count += 1;
            states = step_color(states);
        } else {
            return Err(unsupported(
                "box-shadow",
                raw_value,
                "unsupported token in `box-shadow`",
                "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
            ));
        }
        if states == 0 {
            return Err(unsupported(
                "box-shadow",
                raw_value,
                "`box-shadow` requires 2 to 4 contiguous lengths (non-negative blur) and at most one color",
                "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
            ));
        }
    }
    if var_after_ended_run && explicit_color_count >= 1 {
        return Err(unsupported(
            "box-shadow",
            raw_value,
            "`box-shadow` cannot have extra tokens after a trailing color",
            "place the color before or after all 2–4 length offsets",
        ));
    }
    let mut satisfiable = false;
    for_each_state(states, |l, _, _, _| {
        if (2..=4).contains(&l) {
            satisfiable = true;
        }
    });
    if satisfiable {
        Ok(explicit_inset_count > 0)
    } else {
        Err(unsupported(
            "box-shadow",
            raw_value,
            "`box-shadow` requires 2 to 4 contiguous lengths and at most one color",
            "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ))
    }
}

pub(super) fn check_s01_box_shadow(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        if items.is_empty() {
            return Err(unsupported(
                "box-shadow",
                raw_value,
                "invalid empty `box-shadow` list",
                "use `none` or a valid shadow layer",
            ));
        }
        for layer in items {
            validate_single_box_shadow_layer(layer, raw_value)?;
        }
        return Err(deferred(
            "box-shadow",
            raw_value,
            "S03",
            "multi-layer shadow lists land in step S03 (S01 supports a single non-inset shadow)",
            Some("use a single `box-shadow` value in S01"),
        ));
    }
    let has_inset = validate_single_box_shadow_layer(value, raw_value)?;
    if has_inset {
        return Err(deferred(
            "box-shadow",
            raw_value,
            "S03",
            "`inset` box shadows land in step S03 (S01 `Shadow` paints outer shadows only)",
            Some("use an outer `box-shadow` without `inset` in S01"),
        ));
    }
    Ok(())
}

fn is_scale_arg(v: &CssValue) -> bool {
    is_number_or_percentage(v)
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
    let mut deferred_err: Option<CapabilityError> = None;
    for item in items {
        match item {
            CssValue::Var { .. } => {}
            CssValue::Function { name, args } => {
                let lower = name.to_ascii_lowercase();
                let err_3d = || {
                    Err(unsupported(
                        "transform",
                        raw_value,
                        "3D transforms are outside ZenUI's 2D paint transform model",
                        "use 2D `translate`, `scale`, and `rotate`",
                    ))
                };
                match lower.as_str() {
                    "translate" => {
                        if args.len() == 3 {
                            return err_3d();
                        }
                        if !(1..=2).contains(&args.len()) || !args.iter().all(is_length_percentage)
                        {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`translate()` expects 1 or 2 CSS lengths/percentages",
                                "use `translate(8px)` or `translate(8px, 4px)`",
                            ));
                        }
                    }
                    "translatex" | "translatey" => {
                        if args.len() != 1 || !is_length_percentage(&args[0]) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`translateX()`/`translateY()` expects a single CSS length/percentage",
                                "use `translateX(8px)` or `translateY(50%)`",
                            ));
                        }
                    }
                    "scale" => {
                        if args.len() == 3 {
                            return err_3d();
                        }
                        if !(1..=2).contains(&args.len()) || !args.iter().all(is_scale_arg) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`scale()` expects 1 or 2 numbers/percentages",
                                "use `scale(1.05)` or `scale(1, 0.5)`",
                            ));
                        }
                    }
                    "scalex" | "scaley" => {
                        if args.len() != 1 || !is_scale_arg(&args[0]) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`scaleX()`/`scaleY()` expects a single number/percentage",
                                "use `scaleX(0.5)` or `scaleY(120%)`",
                            ));
                        }
                    }
                    "rotate" | "rotatez" => {
                        if args.len() == 4 {
                            return err_3d();
                        }
                        if args.len() != 1 || !is_angle_value(&args[0]) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`rotate()`/`rotateZ()` expects a single 2D angle",
                                "use `rotate(45deg)` or `rotate(0.5turn)`",
                            ));
                        }
                    }
                    "matrix3d" | "perspective" | "rotate3d" | "rotatex" | "rotatey" | "scale3d"
                    | "scalez" | "translate3d" | "translatez" => return err_3d(),
                    "skew" => {
                        if (1..=2).contains(&args.len()) && args.iter().all(is_angle_value) {
                            deferred_err.get_or_insert_with(|| {
                                deferred(
                                    "transform",
                                    raw_value,
                                    "S03",
                                    "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                                    Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                                )
                            });
                        } else {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`skew()` expects 1 or 2 CSS angles",
                                "use 2D `translate`, `scale`, or `rotate` in S01",
                            ));
                        }
                    }
                    "skewx" | "skewy" => {
                        if args.len() == 1 && is_angle_value(&args[0]) {
                            deferred_err.get_or_insert_with(|| {
                                deferred(
                                    "transform",
                                    raw_value,
                                    "S03",
                                    "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                                    Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                                )
                            });
                        } else {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`skewX()`/`skewY()` expects a single CSS angle",
                                "use 2D `translate`, `scale`, or `rotate` in S01",
                            ));
                        }
                    }
                    "matrix" => {
                        if args.len() == 6 && args.iter().all(is_finite_number) {
                            deferred_err.get_or_insert_with(|| {
                                deferred(
                                    "transform",
                                    raw_value,
                                    "S03",
                                    "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                                    Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                                )
                            });
                        } else {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`matrix()` expects 6 finite numbers",
                                "use 2D `translate`, `scale`, or `rotate` in S01",
                            ));
                        }
                    }
                    _ => {
                        return Err(unsupported(
                            "transform",
                            raw_value,
                            "unknown or unsupported `transform` function",
                            "use 2D `translate`, `scale`, or `rotate`",
                        ));
                    }
                }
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
    if let Some(err) = deferred_err {
        return Err(err);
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
    if items.iter().all(is_number_or_percentage) {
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
    if is_angle_value(value) {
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

/// 判断单个属性名是否属于 S01 `interpolate_paint` 可处理的 paint 过渡目标（不含 `none`）。
fn is_s01_paint_transition_target(name: &str) -> bool {
    if PropertyId::is_valid_custom_name(name) {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "color"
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

fn check_single_transition_property_item(
    item: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    match item {
        CssValue::Var { .. } => Ok(()),
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none") => Err(unsupported(
            "transition-property",
            raw_value,
            "`none` cannot appear inside a comma-separated `transition-property` list",
            "use `transition-property: none` alone or list explicit property names",
        )),
        CssValue::Ident(kw) if is_s01_paint_transition_target(kw) => Ok(()),
        CssValue::Ident(_) => Err(deferred(
            "transition-property",
            raw_value,
            "S06",
            "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
            Some(
                "use `transition-colors`, `transition-opacity`, `transition-shadow`, `transition-transform`, or `transition-none` in S01",
            ),
        )),
        _ => Err(unsupported(
            "transition-property",
            raw_value,
            "invalid `transition-property` value",
            "use `none` or a comma-separated list of CSS property names",
        )),
    }
}

pub(super) fn check_s01_transition_property(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    match value {
        CssValue::Wide(_) | CssValue::Var { .. } => Ok(()),
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none") => Ok(()),
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => {
            if items.is_empty() {
                return Err(unsupported(
                    "transition-property",
                    raw_value,
                    "invalid empty `transition-property` list",
                    "use `none` or a comma-separated list of CSS property names",
                ));
            }
            let mut deferred_err = None;
            for item in items {
                match check_single_transition_property_item(item, raw_value) {
                    Ok(()) => {}
                    Err(err) if matches!(err.status, CapabilityStatus::Deferred { .. }) => {
                        deferred_err.get_or_insert(err);
                    }
                    Err(err) => return Err(err),
                }
            }
            if let Some(err) = deferred_err {
                return Err(err);
            }
            Ok(())
        }
        other => check_single_transition_property_item(other, raw_value),
    }
}

fn is_valid_transition_duration_item(item: &CssValue) -> bool {
    matches!(item, CssValue::Var { .. })
        || matches!(item, CssValue::Dimension { value: v, unit } if v.is_finite() && *v >= 0.0 && is_time_unit(unit))
        || matches!(item, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Time, true))
}

pub(super) fn check_s01_transition_duration(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        if !items.is_empty() && items.iter().all(is_valid_transition_duration_item) {
            return Err(deferred(
                "transition-duration",
                raw_value,
                "S06",
                "multi-layer transition duration lists land in step S06",
                Some("specify a single duration such as `150ms` in S01"),
            ));
        }
        return Err(unsupported(
            "transition-duration",
            raw_value,
            "`transition-duration` expects non-negative CSS times (`ms` or `s`)",
            "use a duration such as `150ms` or `0.2s`",
        ));
    }
    if is_valid_transition_duration_item(value) {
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
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        if !items.is_empty()
            && items
                .iter()
                .all(|it| !matches!(classify_timing_function(it), TimingStatus::Unsupported))
        {
            return Err(deferred(
                "transition-timing-function",
                raw_value,
                "S06",
                "multi-layer transition timing lists land in step S06",
                Some("specify a single timing function such as `ease` or `linear` in S01"),
            ));
        }
        return Err(unsupported(
            "transition-timing-function",
            raw_value,
            "invalid `transition-timing-function` value",
            "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, or a valid `cubic-bezier(x1, y1, x2, y2)` with `x1, x2` in `0..=1`",
        ));
    }
    match classify_timing_function(value) {
        TimingStatus::Supported => Ok(()),
        TimingStatus::DeferredSteps => Err(deferred(
            "transition-timing-function",
            raw_value,
            "S06",
            "stepped easing (`step-start`, `step-end`, `steps(...)`) lands in step S06 (S01 supports cubic-bezier easings)",
            Some(
                "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, or `cubic-bezier(...)` in S01",
            ),
        )),
        TimingStatus::Unsupported => Err(unsupported(
            "transition-timing-function",
            raw_value,
            "invalid `transition-timing-function` value",
            "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, or a valid `cubic-bezier(x1, y1, x2, y2)` with `x1, x2` in `0..=1`",
        )),
    }
}

pub(super) fn check_s01_transition_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        if items.is_empty() {
            return Err(unsupported(
                "transition",
                raw_value,
                "invalid empty `transition` list",
                "use `transition: opacity 150ms ease` or `transition: none`",
            ));
        }
        for layer in items {
            if let Err(err) = check_single_transition_layer(layer, raw_value)
                && matches!(err.status, CapabilityStatus::Unsupported { .. })
            {
                return Err(err);
            }
        }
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
    check_single_transition_layer(value, raw_value)
}

fn check_single_transition_layer(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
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
    let mut saw_timing = false;
    let mut saw_behavior = false;
    let mut saw_var = false;
    let mut deferred_err: Option<CapabilityError> = None;
    for item in items {
        let is_time_dim = matches!(
            item,
            CssValue::Dimension {
                value: v,
                unit: Unit::S | Unit::Ms,
            } if v.is_finite()
        );
        let is_time_calc =
            matches!(item, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Time, true));
        if is_time_dim || is_time_calc {
            // CSS Transitions Level 1：第 1 个 `<time>` 是非负 duration，第 2 个 `<time>` 是可负 delay。
            if time_count == 0
                && let CssValue::Dimension { value: v, .. } = item
                && *v < 0.0
            {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "`transition` duration cannot be negative",
                    "use a non-negative duration such as `150ms`",
                ));
            }
            time_count += 1;
            if time_count == 2 {
                deferred_err.get_or_insert_with(|| {
                    deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "`transition-delay` scheduling lands with extended transitions in step S06",
                        Some("omit the delay term in S01"),
                    )
                });
            } else if time_count >= 3 {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "a single `transition` layer accepts at most two CSS `<time>` values",
                    "use `<paint-property> <duration> [<easing>]`",
                ));
            }
            continue;
        }
        if matches!(item, CssValue::Var { .. }) {
            saw_var = true;
            continue;
        }
        if let CssValue::Ident(kw) = item {
            let lower = kw.to_ascii_lowercase();
            if lower == "allow-discrete" {
                if saw_behavior {
                    return Err(unsupported(
                        "transition",
                        raw_value,
                        "duplicate transition-behavior keyword in `transition` shorthand",
                        "specify at most one transition behavior keyword",
                    ));
                }
                saw_behavior = true;
                deferred_err.get_or_insert_with(|| {
                    deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "discrete transitions (`allow-discrete`) land in step S06",
                        None,
                    )
                });
                continue;
            }
            if lower == "normal" {
                if saw_behavior {
                    return Err(unsupported(
                        "transition",
                        raw_value,
                        "duplicate transition-behavior keyword in `transition` shorthand",
                        "specify at most one transition behavior keyword",
                    ));
                }
                saw_behavior = true;
                continue;
            }
            match classify_timing_function(item) {
                TimingStatus::Supported => {
                    if saw_timing {
                        return Err(unsupported(
                            "transition",
                            raw_value,
                            "multiple timing functions in a single `transition` layer",
                            "specify at most one timing function such as `ease` or `cubic-bezier(...)`",
                        ));
                    }
                    saw_timing = true;
                    continue;
                }
                TimingStatus::DeferredSteps => {
                    if saw_timing {
                        return Err(unsupported(
                            "transition",
                            raw_value,
                            "multiple timing functions in a single `transition` layer",
                            "specify at most one timing function",
                        ));
                    }
                    saw_timing = true;
                    deferred_err.get_or_insert_with(|| {
                        deferred(
                            "transition",
                            raw_value,
                            "S06",
                            "stepped easing (`step-start`, `step-end`, `steps(...)`) lands in step S06",
                            Some("use a cubic-bezier easing such as `ease` or `linear` in S01"),
                        )
                    });
                    continue;
                }
                TimingStatus::Unsupported => {}
            }
            if saw_property {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "multiple property names in a single `transition` layer",
                    "separate multiple transitions with commas or specify a single property name",
                ));
            }
            saw_property = true;
            if lower != "none" && !is_s01_paint_transition_target(kw) {
                deferred_err.get_or_insert_with(|| {
                    deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
                        Some(
                            "transition paint properties (`color`, `background-color`, `opacity`, `transform`, etc.) in S01",
                        ),
                    )
                });
            }
            continue;
        }
        match classify_timing_function(item) {
            TimingStatus::Supported => {
                if saw_timing {
                    return Err(unsupported(
                        "transition",
                        raw_value,
                        "multiple timing functions in a single `transition` layer",
                        "specify at most one timing function",
                    ));
                }
                saw_timing = true;
            }
            TimingStatus::DeferredSteps => {
                if saw_timing {
                    return Err(unsupported(
                        "transition",
                        raw_value,
                        "multiple timing functions in a single `transition` layer",
                        "specify at most one timing function",
                    ));
                }
                saw_timing = true;
                deferred_err.get_or_insert_with(|| {
                    deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "stepped easing (`step-start`, `step-end`, `steps(...)`) lands in step S06",
                        Some("use a cubic-bezier easing such as `ease` or `linear` in S01"),
                    )
                });
            }
            TimingStatus::Unsupported => {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "invalid component in `transition` shorthand",
                    "use `<paint-property> <duration> [<easing>]` or `none`",
                ));
            }
        }
    }
    if let Some(err) = deferred_err {
        return Err(err);
    }
    if !saw_property && !saw_var {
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

fn is_nonzero_grid_integer(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite() && n.fract() == 0.0 && *n != 0.0)
        || matches!(v, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
        || matches!(v, CssValue::Var { .. })
}

fn is_positive_grid_integer(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite() && n.fract() == 0.0 && *n >= 1.0)
        || matches!(v, CssValue::Calc(e) if check_calc_type(e, CalcExpected::Number, true))
        || matches!(v, CssValue::Var { .. })
}

pub(super) fn check_s01_grid_placement(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    allow_slash: bool,
) -> Result<(), CapabilityError> {
    if !top_level_numbers_are_integers(raw_value) {
        return Err(unsupported(
            prop_name,
            raw_value,
            "grid line numbers and spans must be CSS `<integer>` tokens",
            "use non-zero integer line numbers such as `1`, `-1`, or `span 2`",
        ));
    }
    // 简写 `grid-column: 1 / -1`、`grid-row: 1 / 3` 在属性无关值解析器中被折叠为 `CssValue::Ratio`。
    if allow_slash
        && let CssValue::Ratio {
            numerator,
            denominator,
        } = value
        && numerator.is_finite()
        && numerator.fract() == 0.0
        && *numerator != 0.0
        && denominator.is_finite()
        && denominator.fract() == 0.0
        && *denominator != 0.0
    {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid placement value",
            "use `auto`, a non-zero integer, `span <n>`, or `<start> / <end>`",
        ));
    };
    let is_valid_side = |side: &[CssValue]| -> bool {
        match side {
            [CssValue::Var { .. }] => true,
            [v] if as_ident_lower(v).as_deref() == Some("auto") => true,
            [v] if is_nonzero_grid_integer(v) => true,
            [a, b]
                if as_ident_lower(a).as_deref() == Some("span") && is_positive_grid_integer(b) =>
            {
                true
            }
            _ => false,
        }
    };
    if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
        if allow_slash {
            let lhs = &items[..slash];
            let rhs = &items[slash + 1..];
            if !lhs.is_empty()
                && !rhs.is_empty()
                && !rhs.iter().any(|v| matches!(v, CssValue::Delim('/')))
                && is_valid_side(lhs)
                && is_valid_side(rhs)
            {
                return Ok(());
            }
        }
    } else if is_valid_side(items) {
        return Ok(());
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "invalid grid placement value",
        if allow_slash {
            "use `auto`, a non-zero integer, `span <n>`, or `<start> / <end>`"
        } else {
            "use `auto`, a non-zero integer, or `span <n>` (without `/` on `*-start`/`*-end`)"
        },
    ))
}

fn is_grid_track_breadth(v: &CssValue, allow_flex: bool) -> bool {
    match v {
        CssValue::Var { .. } => true,
        CssValue::Calc(e) => check_calc_type(e, CalcExpected::LengthPercentage, true),
        CssValue::Ident(kw) => {
            matches!(
                kw.to_ascii_lowercase().as_str(),
                "auto" | "min-content" | "max-content"
            )
        }
        CssValue::Dimension { value, unit } => {
            value.is_finite()
                && *value >= 0.0
                && (is_length_unit(unit) || (allow_flex && matches!(unit, Unit::Fr)))
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        _ => false,
    }
}

fn is_grid_track_item(v: &CssValue, allow_repeat: bool) -> bool {
    if is_grid_track_breadth(v, true) {
        return true;
    }
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "minmax" => {
            args.len() == 2
                && is_grid_track_breadth(&args[0], false)
                && is_grid_track_breadth(&args[1], true)
        }
        "fit-content" => args.len() == 1 && is_non_negative_length_percentage(&args[0]),
        "repeat" if allow_repeat => {
            if args.len() != 2 {
                return false;
            }
            let valid_count = is_positive_grid_integer(&args[0])
                || matches!(
                    as_ident_lower(&args[0]).as_deref(),
                    Some("auto-fill" | "auto-fit")
                );
            if !valid_count {
                return false;
            }
            let Some(track_list) = space_items(&args[1]) else {
                return false;
            };
            !track_list.is_empty() && track_list.iter().all(|it| is_grid_track_item(it, false))
        }
        _ => false,
    }
}

pub(super) fn check_s01_grid_tracks(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    is_template: bool,
) -> Result<(), CapabilityError> {
    if is_template && as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid track sizing list",
            "use `none`, `auto`, lengths, `fr` tracks, `minmax(...)`, or `repeat(...)`",
        ));
    };
    if !items.is_empty() && items.iter().all(|it| is_grid_track_item(it, is_template)) {
        Ok(())
    } else {
        Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid track sizing token",
            "use `none`, `auto`, non-negative lengths/`fr` tracks, `minmax(...)`, or `repeat(...)`",
        ))
    }
}
