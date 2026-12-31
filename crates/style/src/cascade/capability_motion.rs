//! S06 能力矩阵的动效（`transition*` 与 `animation*`）值与简写分量校验。

use zenui_css_value_parse::value::{CssColor, CssValue, ListSeparator, Unit};

use super::capability::CapabilityError;
use super::capability_calc::{is_finite_calc_number, is_finite_calc_time};
use super::capability_values::{
    TimingStatus, as_custom_ident_lower, as_ident_lower, classify_timing_function,
    function_first_arg_numbers_are_integers, is_time_unit, space_items, unsupported,
};
use super::property::StandardProperty;

macro_rules! check_s06_animation_keyword_list {
    ($prop:expr, $val:expr, $raw:expr, $allowed:expr, $reason:expr, $suggestion:expr $(,)?) => {
        check_s06_animation_keyword_list_impl(
            $prop,
            $val,
            $raw,
            $allowed,
            crate::cascade::capability::cap_reason!($reason),
            crate::cascade::capability::cap_hint!($suggestion),
        )
    };
}

/// 单源派发 S06 全部 15 个动效属性（`transition*` / `animation*`）的值级与简写分量校验。
pub(super) fn check_s06_motion_property(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    use StandardProperty as P;
    let prop_name = prop.css_name();
    match prop {
        P::TransitionProperty => check_s06_transition_property(value, raw_value),
        P::TransitionDuration => check_s06_transition_duration(value, raw_value),
        P::TransitionDelay | P::AnimationDelay => {
            check_s06_transition_delay(prop_name, value, raw_value)
        }
        P::TransitionBehavior => check_s06_transition_behavior(value, raw_value),
        P::TransitionTimingFunction | P::AnimationTimingFunction => {
            check_s06_timing_function_list(prop_name, value, raw_value)
        }
        P::Transition => check_s06_transition_shorthand(value, raw_value),
        P::Animation => check_s06_animation_shorthand(value, raw_value),
        P::AnimationName => check_s06_animation_name(value, raw_value),
        P::AnimationDuration => check_s06_animation_duration(value, raw_value),
        P::AnimationIterationCount => check_s06_animation_iteration_count(value, raw_value),
        P::AnimationDirection => check_s06_animation_keyword_list!(
            prop_name,
            value,
            raw_value,
            &["normal", "reverse", "alternate", "alternate-reverse"],
            "`animation-direction` only accepts `normal`, `reverse`, `alternate`, or `alternate-reverse`",
            "use `normal`, `reverse`, `alternate`, or `alternate-reverse`",
        ),
        P::AnimationFillMode => check_s06_animation_keyword_list!(
            prop_name,
            value,
            raw_value,
            &["none", "forwards", "backwards", "both"],
            "`animation-fill-mode` only accepts `none`, `forwards`, `backwards`, or `both`",
            "use `none`, `forwards`, `backwards`, or `both`",
        ),
        P::AnimationPlayState => check_s06_animation_keyword_list!(
            prop_name,
            value,
            raw_value,
            &["running", "paused"],
            "`animation-play-state` only accepts `running` or `paused`",
            "use `running` or `paused`",
        ),
        _ => unreachable!("non-motion property routed to check_s06_motion_property"),
    }
}

fn comma_items(value: &CssValue) -> Option<&[CssValue]> {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => (!items.is_empty()).then_some(items.as_slice()),
        other => Some(std::slice::from_ref(other)),
    }
}

fn is_valid_time_item(item: &CssValue, allow_negative: bool) -> bool {
    matches!(item, CssValue::Var { .. })
        || matches!(
            item,
            CssValue::Dimension { value: v, unit }
                if v.is_finite() && (allow_negative || *v >= 0.0) && is_time_unit(unit)
        )
        || matches!(item, CssValue::Calc(e) if is_finite_calc_time(e))
}

fn check_single_transition_property_item(
    item: &CssValue,
    raw_value: &str,
    in_comma_list: bool,
) -> Result<(), CapabilityError> {
    if matches!(item, CssValue::Var { .. }) {
        return Ok(());
    }
    if let Some(lower) = as_custom_ident_lower(item) {
        if lower == "none" && in_comma_list {
            return Err(unsupported!(
                "transition-property",
                raw_value,
                "`none` cannot appear inside a comma-separated `transition-property` list",
                "use `transition-property: none` alone or list explicit property names",
            ));
        }
        if lower == "default" {
            return Err(unsupported!(
                "transition-property",
                raw_value,
                "CSS `<custom-ident>` forbids `default` as a `transition-property` name",
                "specify `all`, `none`, or an explicit CSS property name",
            ));
        }
        return Ok(());
    }
    Err(unsupported!(
        "transition-property",
        raw_value,
        "invalid `transition-property` value",
        "use `none`, `all`, or a comma-separated list of CSS property names",
    ))
}

pub(super) fn check_s06_transition_property(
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
                return Err(unsupported!(
                    "transition-property",
                    raw_value,
                    "invalid empty `transition-property` list",
                    "use `none`, `all`, or a comma-separated list of CSS property names",
                ));
            }
            for item in items {
                check_single_transition_property_item(item, raw_value, true)?;
            }
            Ok(())
        }
        other => check_single_transition_property_item(other, raw_value, false),
    }
}

pub(super) fn check_s06_transition_duration(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            "transition-duration",
            raw_value,
            "`transition-duration` expects non-negative CSS times (`ms` or `s`)",
            "use a duration such as `150ms` or `0.2s`",
        ));
    };
    if items.iter().all(|it| is_valid_time_item(it, false)) {
        Ok(())
    } else {
        Err(unsupported!(
            "transition-duration",
            raw_value,
            "`transition-duration` expects non-negative CSS times (`ms` or `s`)",
            "use a duration such as `150ms` or `0.2s`",
        ))
    }
}

pub(super) fn check_s06_transition_delay(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "delay expects CSS `<time>` values (`ms` or `s`)",
            "use a time such as `100ms`, `0.2s`, or `-50ms`",
        ));
    };
    if items.iter().all(|it| is_valid_time_item(it, true)) {
        Ok(())
    } else {
        Err(unsupported!(
            prop_name,
            raw_value,
            "delay expects CSS `<time>` values (`ms` or `s`)",
            "use a time such as `100ms`, `0.2s`, or `-50ms`",
        ))
    }
}

pub(super) fn check_s06_transition_behavior(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            "transition-behavior",
            raw_value,
            "`transition-behavior` only accepts `normal` or `allow-discrete`",
            "use `normal` or `allow-discrete`",
        ));
    };
    let ok = items.iter().all(|it| {
        matches!(it, CssValue::Var { .. })
            || matches!(
                as_ident_lower(it).as_deref(),
                Some("normal" | "allow-discrete")
            )
    });
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "transition-behavior",
            raw_value,
            "`transition-behavior` only accepts `normal` or `allow-discrete`",
            "use `normal` or `allow-discrete`",
        ))
    }
}

pub(super) fn check_s06_timing_function_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if !function_first_arg_numbers_are_integers(raw_value, "steps") {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`steps()` count must be a CSS `<integer>` token",
            "use an integer step count such as `steps(4, end)`",
        ));
    }
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid timing function list",
            "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier(...)`, `steps(...)`, or `linear(...)`",
        ));
    };
    if items
        .iter()
        .all(|it| classify_timing_function(it) == TimingStatus::Supported)
    {
        Ok(())
    } else {
        Err(unsupported!(
            prop_name,
            raw_value,
            "invalid timing function value",
            "use `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier(x1, y1, x2, y2)` with `x1, x2` in `0..=1`, `steps(...)`, or `linear(...)`",
        ))
    }
}

pub(super) fn check_s06_transition_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if !function_first_arg_numbers_are_integers(raw_value, "steps") {
        return Err(unsupported!(
            "transition",
            raw_value,
            "`steps()` count in `transition` must be a CSS `<integer>` token",
            "use `<property> <duration> [<easing>] [<delay>] [<behavior>]` or `none`",
        ));
    }
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        if items.is_empty() {
            return Err(unsupported!(
                "transition",
                raw_value,
                "invalid empty `transition` list",
                "use `transition: opacity 150ms ease` or `transition: none`",
            ));
        }
        for layer in items {
            check_single_transition_layer(layer, raw_value, true)?;
        }
        return Ok(());
    }
    check_single_transition_layer(value, raw_value, false)
}

fn check_single_transition_layer(
    value: &CssValue,
    raw_value: &str,
    in_multi_layer: bool,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "transition",
            raw_value,
            "invalid `transition` shorthand",
            "use `transition: opacity 150ms ease` or `transition: none`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported!(
            "transition",
            raw_value,
            "invalid empty `transition` layer",
            "use `transition: opacity 150ms ease` or `transition: none`",
        ));
    }
    let mut has_duration = false;
    let mut has_delay = false;
    let mut saw_property = false;
    let mut saw_timing = false;
    let mut saw_behavior = false;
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
            // 与 CSS Transitions 1 简写文法 `<time [0s,∞]> || <time>` 一致：
            // 负时间直接落入 delay 槽，非负时间先填 duration 再填 delay。
            let is_negative_literal =
                matches!(item, CssValue::Dimension { value: v, .. } if *v < 0.0);
            if is_negative_literal {
                if has_delay {
                    return Err(unsupported!(
                        "transition",
                        raw_value,
                        "a single `transition` layer cannot contain two negative `<time>` values",
                        "use `<property> <duration> [<easing>] [<delay>]`",
                    ));
                }
                has_delay = true;
            } else if !has_duration {
                has_duration = true;
            } else if !has_delay {
                has_delay = true;
            } else {
                return Err(unsupported!(
                    "transition",
                    raw_value,
                    "a single `transition` layer accepts at most two CSS `<time>` values",
                    "use `<property> <duration> [<easing>] [<delay>]`",
                ));
            }
            continue;
        }
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        if let Some(lower) = as_custom_ident_lower(item) {
            if lower == "default" {
                return Err(unsupported!(
                    "transition",
                    raw_value,
                    "CSS `<custom-ident>` forbids `default` in `transition` shorthand",
                    "use `<property> <duration> [<easing>]` or `none`",
                ));
            }
            if matches!(lower.as_str(), "normal" | "allow-discrete") && !saw_behavior {
                saw_behavior = true;
                continue;
            }
            if !saw_timing && classify_timing_function(item) == TimingStatus::Supported {
                saw_timing = true;
                continue;
            }
            if lower == "none" && in_multi_layer {
                return Err(unsupported!(
                    "transition",
                    raw_value,
                    "`none` cannot appear inside a multi-layer `transition` list",
                    "use `transition: none` alone or specify explicit property names per layer",
                ));
            }
            if saw_property {
                return Err(unsupported!(
                    "transition",
                    raw_value,
                    "multiple property names or conflicting keywords in a single `transition` layer",
                    "separate multiple transitions with commas or specify a single property name",
                ));
            }
            saw_property = true;
            continue;
        }
        if classify_timing_function(item) == TimingStatus::Supported {
            if saw_timing {
                return Err(unsupported!(
                    "transition",
                    raw_value,
                    "multiple timing functions in a single `transition` layer",
                    "specify at most one timing function",
                ));
            }
            saw_timing = true;
            continue;
        }
        return Err(unsupported!(
            "transition",
            raw_value,
            "invalid component in `transition` shorthand",
            "use `<property> <duration> [<easing>] [<delay>] [<behavior>]` or `none`",
        ));
    }
    Ok(())
}

pub(super) fn check_s06_animation_name(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            "animation-name",
            raw_value,
            "invalid `animation-name` list",
            "use `none`, a `@keyframes` identifier, or a string",
        ));
    };
    let ok = items.iter().all(|it| match it {
        CssValue::Var { .. } => true,
        CssValue::String(s) => !s.is_empty(),
        CssValue::Color(
            CssColor::Named { .. }
            | CssColor::System { .. }
            | CssColor::WebkitLink { .. }
            | CssColor::CurrentColor(_),
        ) => true,
        _ => as_custom_ident_lower(it).is_some_and(|lower| lower != "default"),
    });
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "animation-name",
            raw_value,
            "invalid `animation-name` value",
            "use `none`, a valid `@keyframes` identifier (excluding `default`), or a string",
        ))
    }
}

pub(super) fn check_s06_animation_duration(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            "animation-duration",
            raw_value,
            "`animation-duration` expects `auto` or non-negative CSS times (`ms` or `s`)",
            "use `auto`, `1s`, or `300ms`",
        ));
    };
    let ok = items
        .iter()
        .all(|it| is_valid_time_item(it, false) || as_ident_lower(it).as_deref() == Some("auto"));
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "animation-duration",
            raw_value,
            "`animation-duration` expects `auto` or non-negative CSS times (`ms` or `s`)",
            "use `auto`, `1s`, or `300ms`",
        ))
    }
}

pub(super) fn check_s06_animation_iteration_count(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            "animation-iteration-count",
            raw_value,
            "`animation-iteration-count` expects `infinite` or a non-negative number",
            "use `infinite` or a non-negative number such as `1` or `2.5`",
        ));
    };
    let ok = items.iter().all(|it| match it {
        CssValue::Var { .. } => true,
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Calc(e) => is_finite_calc_number(e),
        _ => as_ident_lower(it).as_deref() == Some("infinite"),
    });
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "animation-iteration-count",
            raw_value,
            "`animation-iteration-count` expects `infinite` or a non-negative number",
            "use `infinite` or a non-negative number such as `1` or `2.5`",
        ))
    }
}

fn check_s06_animation_keyword_list_impl(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    allowed: &[&str],
    reason: &'static str,
    suggestion: &'static str,
) -> Result<(), CapabilityError> {
    let Some(items) = comma_items(value) else {
        return Err(super::capability_values::unsupported_impl(
            prop_name, raw_value, reason, suggestion,
        ));
    };
    let ok = items.iter().all(|it| {
        matches!(it, CssValue::Var { .. })
            || as_ident_lower(it).is_some_and(|kw| allowed.contains(&kw.as_str()))
    });
    if ok {
        Ok(())
    } else {
        Err(super::capability_values::unsupported_impl(
            prop_name, raw_value, reason, suggestion,
        ))
    }
}

fn is_valid_animation_layer(layer: &CssValue) -> bool {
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
            && classify_timing_function(item) == TimingStatus::Supported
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

pub(super) fn check_s06_animation_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(value, CssValue::Wide(_) | CssValue::Var { .. }) {
        return Ok(());
    }
    if !function_first_arg_numbers_are_integers(raw_value, "steps") {
        return Err(unsupported!(
            "animation",
            raw_value,
            "`steps()` count in `animation` must be a CSS `<integer>` token",
            "use an integer step count such as `steps(4, end)`",
        ));
    }
    let Some(items) = comma_items(value) else {
        return Err(unsupported!(
            "animation",
            raw_value,
            "invalid `animation` shorthand value",
            "use `<duration> [<easing>] [<delay>] [<iteration-count>] [<direction>] [<fill-mode>] [<play-state>] <name>` or `none`",
        ));
    };
    if items.iter().all(is_valid_animation_layer) {
        Ok(())
    } else {
        Err(unsupported!(
            "animation",
            raw_value,
            "invalid `animation` shorthand value",
            "use `<duration> [<easing>] [<delay>] [<iteration-count>] [<direction>] [<fill-mode>] [<play-state>] <name>` or `none`",
        ))
    }
}
