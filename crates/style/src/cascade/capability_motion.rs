//! S01 能力矩阵的动效（`transition*` 与 `animation`）校验。

use zenui_css::value::{CssColor, CssValue, ListSeparator, Unit};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{is_finite_calc_number, is_finite_calc_time};
use super::capability_values::{
    TimingStatus, as_custom_ident_lower, classify_timing_function, deferred,
    function_first_arg_numbers_are_integers, is_time_unit, space_items, unsupported,
};

/// 判断单个属性名是否属于 S01 `interpolate_paint` 可处理的 paint 过渡目标（不含 `none`）。
fn is_s01_paint_transition_target(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "color"
            | "background-color"
            | "border-color"
            | "outline-color"
            | "opacity"
            | "border-radius"
            | "box-shadow"
            | "transform"
            | "translate"
            | "scale"
            | "rotate"
    )
}

/// Tailwind 4.3.5 `transition-colors` 附带的伴随属性与渐变槽位（仅在同列表包含真实 S01 绘制属性时放行）。
///
/// CSS 自定义属性名区分大小写，因此 `--tw-gradient-*` 仅精确匹配小写原名，标准属性按 ASCII 忽略大小写匹配。
fn is_tailwind_transition_color_companion(name: &str) -> bool {
    matches!(
        name,
        "--tw-gradient-from" | "--tw-gradient-via" | "--tw-gradient-to"
    ) || name.eq_ignore_ascii_case("text-decoration-color")
        || name.eq_ignore_ascii_case("fill")
        || name.eq_ignore_ascii_case("stroke")
}

fn check_single_transition_property_item(
    item: &CssValue,
    raw_value: &str,
    allow_tw_gradient_companions: bool,
) -> Result<(), CapabilityError> {
    if matches!(item, CssValue::Var { .. }) {
        return Ok(());
    }
    if let Some(lower) = as_custom_ident_lower(item) {
        if lower == "none" {
            return Err(unsupported(
                "transition-property",
                raw_value,
                "`none` cannot appear inside a comma-separated `transition-property` list",
                "use `transition-property: none` alone or list explicit property names",
            ));
        }
        if lower == "default" {
            return Err(unsupported(
                "transition-property",
                raw_value,
                "CSS `<custom-ident>` forbids `default` as a `transition-property` name",
                "specify an explicit CSS property name such as `opacity` or `color`",
            ));
        }
        if let CssValue::Ident(kw) = item
            && (is_s01_paint_transition_target(kw)
                || (allow_tw_gradient_companions && is_tailwind_transition_color_companion(kw)))
        {
            return Ok(());
        }
        return Err(deferred(
            "transition-property",
            raw_value,
            "S06",
            "layout, discrete, and extended property transitions land in step S06 (S01 interpolates paint colors, opacity, radius, shadow, and 2D transform)",
            Some(
                "use `transition-colors`, `transition-opacity`, `transition-shadow`, `transition-transform`, or `transition-none` in S01",
            ),
        ));
    }
    Err(unsupported(
        "transition-property",
        raw_value,
        "invalid `transition-property` value",
        "use `none` or a comma-separated list of CSS property names",
    ))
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
            let has_real_paint_prop = items.iter().any(
                |item| matches!(item, CssValue::Ident(kw) if is_s01_paint_transition_target(kw)),
            );
            let mut deferred_err = None;
            for item in items {
                match check_single_transition_property_item(item, raw_value, has_real_paint_prop) {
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
        other => check_single_transition_property_item(other, raw_value, false),
    }
}

fn is_valid_transition_duration_item(item: &CssValue) -> bool {
    matches!(item, CssValue::Var { .. })
        || matches!(item, CssValue::Dimension { value: v, unit } if v.is_finite() && *v >= 0.0 && is_time_unit(unit))
        || matches!(item, CssValue::Calc(e) if is_finite_calc_time(e))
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
    if !function_first_arg_numbers_are_integers(raw_value, "steps") {
        return Err(unsupported(
            "transition-timing-function",
            raw_value,
            "`steps()` count must be a CSS `<integer>` token",
            "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, or `cubic-bezier(...)`",
        ));
    }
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
    if !function_first_arg_numbers_are_integers(raw_value, "steps") {
        return Err(unsupported(
            "transition",
            raw_value,
            "`steps()` count in `transition` must be a CSS `<integer>` token",
            "use `<paint-property> <duration> [<easing>]` or `none`",
        ));
    }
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
            if let Err(err) = check_single_transition_layer(layer, raw_value, true)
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
            Some("use a single paint transition declaration in S01"),
        ));
    }
    check_single_transition_layer(value, raw_value, false)
}

fn check_single_transition_layer(
    value: &CssValue,
    raw_value: &str,
    in_multi_layer: bool,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "transition",
            raw_value,
            "invalid `transition` shorthand",
            "use `transition: opacity 150ms ease` or `transition: none`",
        ));
    };
    let mut has_duration = false;
    let mut has_delay = false;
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
        let is_time_calc = matches!(item, CssValue::Calc(e) if is_finite_calc_time(e));
        if is_time_dim || is_time_calc {
            // 与 Chrome 简写槽位解析一致：`<time [0s,∞]> || <time>` 将负时间匹配到 delay 槽，
            // 非负时间优先填 duration 再填 delay；仅当两个负时间或第三个 `<time>` 出现时非法。
            let is_negative_literal =
                matches!(item, CssValue::Dimension { value: v, .. } if *v < 0.0);
            if is_negative_literal {
                if has_delay {
                    return Err(unsupported(
                        "transition",
                        raw_value,
                        "a single `transition` layer cannot contain two negative `<time>` values",
                        "use `<paint-property> <duration> [<easing>]`",
                    ));
                }
                has_delay = true;
            } else if !has_duration {
                has_duration = true;
            } else if !has_delay {
                has_delay = true;
            } else {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "a single `transition` layer accepts at most two CSS `<time>` values",
                    "use `<paint-property> <duration> [<easing>]`",
                ));
            }
            if has_delay {
                deferred_err.get_or_insert_with(|| {
                    deferred(
                        "transition",
                        raw_value,
                        "S06",
                        "`transition-delay` scheduling lands with extended transitions in step S06",
                        Some("omit the delay term in S01"),
                    )
                });
            }
            continue;
        }
        if matches!(item, CssValue::Var { .. }) {
            saw_var = true;
            continue;
        }
        if let Some(lower) = as_custom_ident_lower(item) {
            // CSS Values 4 `<custom-ident>` 禁止 `default`；多图层 `transition` 也禁止出现 `none`。
            if lower == "default" {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "CSS `<custom-ident>` forbids `default` in `transition` shorthand",
                    "use `<paint-property> <duration> [<easing>]` or `none`",
                ));
            }
            if lower == "allow-discrete" && !saw_behavior {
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
            if lower == "normal" && !saw_behavior {
                saw_behavior = true;
                continue;
            }
            if !saw_timing {
                match classify_timing_function(item) {
                    TimingStatus::Supported => {
                        saw_timing = true;
                        continue;
                    }
                    TimingStatus::DeferredSteps => {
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
            }
            if lower == "none" && in_multi_layer {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "`none` cannot appear inside a multi-layer `transition` list",
                    "use `transition: none` alone or specify explicit property names per layer",
                ));
            }
            if saw_property {
                return Err(unsupported(
                    "transition",
                    raw_value,
                    "multiple property names or conflicting keywords in a single `transition` layer",
                    "separate multiple transitions with commas or specify a single property name",
                ));
            }
            saw_property = true;
            let is_s01_target = lower == "none"
                || matches!(item, CssValue::Ident(kw) if is_s01_paint_transition_target(kw));
            if !is_s01_target {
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

fn is_valid_deferred_animation_layer(layer: &CssValue) -> bool {
    let Some(items) = space_items(layer) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut has_duration = false;
    let mut has_delay = false;
    let mut saw_timing = false;
    let mut saw_iter = false;
    let mut saw_dir = false;
    let mut saw_fill = false;
    let mut saw_play = false;
    let mut saw_name = false;

    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        let is_time_dim = matches!(
            item,
            CssValue::Dimension {
                value: v,
                unit: Unit::S | Unit::Ms,
            } if v.is_finite()
        );
        let is_time_calc = matches!(item, CssValue::Calc(e) if is_finite_calc_time(e));
        if is_time_dim || is_time_calc {
            let is_negative_literal =
                matches!(item, CssValue::Dimension { value: v, .. } if *v < 0.0);
            if is_negative_literal {
                if has_delay {
                    return false;
                }
                has_delay = true;
            } else if !has_duration {
                has_duration = true;
            } else if !has_delay {
                has_delay = true;
            } else {
                return false;
            }
            continue;
        }
        if let CssValue::Number(n) = item {
            if !n.is_finite() || *n < 0.0 || saw_iter {
                return false;
            }
            saw_iter = true;
            continue;
        }
        if let CssValue::Calc(e) = item
            && is_finite_calc_number(e)
        {
            if saw_iter {
                return false;
            }
            saw_iter = true;
            continue;
        }
        if !matches!(item, CssValue::Ident(_))
            && classify_timing_function(item) != TimingStatus::Unsupported
        {
            if saw_timing {
                return false;
            }
            saw_timing = true;
            continue;
        }
        if let CssValue::Ident(kw) = item {
            let lower = kw.to_ascii_lowercase();
            if lower == "auto" && !has_duration {
                has_duration = true;
                continue;
            }
            if matches!(
                lower.as_str(),
                "linear"
                    | "ease"
                    | "ease-in"
                    | "ease-out"
                    | "ease-in-out"
                    | "step-start"
                    | "step-end"
            ) && !saw_timing
            {
                saw_timing = true;
                continue;
            }
            if lower == "infinite" && !saw_iter {
                saw_iter = true;
                continue;
            }
            if matches!(
                lower.as_str(),
                "normal" | "reverse" | "alternate" | "alternate-reverse"
            ) && !saw_dir
            {
                saw_dir = true;
                continue;
            }
            if matches!(lower.as_str(), "none" | "forwards" | "backwards" | "both") && !saw_fill {
                saw_fill = true;
                continue;
            }
            if matches!(lower.as_str(), "running" | "paused") && !saw_play {
                saw_play = true;
                continue;
            }
            // CSS Values 4 `<custom-ident>` 禁止未加引号的 `default` 作为 `@keyframes` 名称。
            if lower == "default" {
                return false;
            }
            if !saw_name {
                saw_name = true;
                continue;
            }
            return false;
        }
        if matches!(
            item,
            CssValue::Color(
                CssColor::Named { .. }
                    | CssColor::System { .. }
                    | CssColor::WebkitLink { .. }
                    | CssColor::CurrentColor(_),
            )
        ) || matches!(item, CssValue::String(s) if !s.is_empty())
        {
            if saw_name {
                return false;
            }
            saw_name = true;
            continue;
        }
        return false;
    }
    true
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
        other => {
            if !function_first_arg_numbers_are_integers(raw_value, "steps") {
                return Err(unsupported(
                    "animation",
                    raw_value,
                    "`steps()` count in `animation` must be a CSS `<integer>` token",
                    "use `animation: none`, `animate-spin`, or `animate-pulse` in S01",
                ));
            }
            let valid_deferred = match other {
                CssValue::List {
                    separator: ListSeparator::Comma,
                    items,
                } => !items.is_empty() && items.iter().all(is_valid_deferred_animation_layer),
                layer => is_valid_deferred_animation_layer(layer),
            };
            if valid_deferred {
                Err(deferred(
                    "animation",
                    raw_value,
                    "S06",
                    "arbitrary CSS `@keyframes` animations land in step S06 (S01 supports `none`, `animate-spin`, and `animate-pulse`)",
                    Some("use `animation: none`, `animate-spin`, or `animate-pulse` in S01"),
                ))
            } else {
                Err(unsupported(
                    "animation",
                    raw_value,
                    "invalid `animation` shorthand value",
                    "use `animation: none`, `animate-spin`, or `animate-pulse` in S01",
                ))
            }
        }
    }
}

fn is_valid_substituted_s01_animation_layer(layer: &CssValue) -> bool {
    if matches!(
        layer,
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
    ) {
        return false;
    }
    let Some(items) = space_items(layer) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut saw_duration = false;
    let mut saw_timing = false;
    let mut saw_iter = false;
    let mut saw_dir = false;
    let mut saw_fill = false;
    let mut saw_play = false;
    let mut saw_name = false;

    for item in items {
        let is_non_neg_time = match item {
            CssValue::Dimension {
                value: v,
                unit: Unit::S | Unit::Ms,
            } => v.is_finite() && *v >= 0.0,
            CssValue::Calc(e) => is_finite_calc_time(e),
            _ => false,
        };
        if is_non_neg_time {
            if saw_duration {
                return false;
            }
            saw_duration = true;
            continue;
        }
        if !matches!(item, CssValue::Ident(_)) {
            if !saw_timing && classify_timing_function(item) == TimingStatus::Supported {
                saw_timing = true;
                continue;
            }
            return false;
        }
        let CssValue::Ident(kw) = item else {
            return false;
        };
        let lower = kw.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out"
        ) && !saw_timing
        {
            saw_timing = true;
            continue;
        }
        if lower == "infinite" && !saw_iter {
            saw_iter = true;
            continue;
        }
        if lower == "normal" && !saw_dir {
            saw_dir = true;
            continue;
        }
        if lower == "none" && !saw_fill {
            saw_fill = true;
            continue;
        }
        if lower == "running" && !saw_play {
            saw_play = true;
            continue;
        }
        if (kw == "spin" || kw == "pulse") && !saw_name {
            saw_name = true;
            continue;
        }
        return false;
    }
    saw_name && saw_iter
}

/// 校验完成 `var()` 代换后的 `animation` 简写值是否属于 S01 能力子集：
/// 放行 CSS-wide 关键字、`none`，以及单层无限循环的 `spin`/`pulse`（仅允许受支持贝塞尔缓动与单个非负时长，
/// 禁止延迟、有限次数、反向/填充/暂停标志、多图层与其他关键帧名）。
pub(super) fn check_substituted_s01_animation(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    match value {
        CssValue::Wide(_) => Ok(()),
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none") => Ok(()),
        other => {
            if is_valid_substituted_s01_animation_layer(other) {
                return Ok(());
            }
            check_s01_animation(other, raw_value)
        }
    }
}
