//! S05 能力矩阵的滤镜（`filter`）与混合模式（`mix-blend-mode` / `background-blend-mode`）校验。
//!
//! 遵循 ADR-0086 闭默认（fail-closed）原则：
//! - `filter` 与 `backdrop-filter` 共用同一份 10 个标准 CSS 滤镜函数校验器，显式拒绝 SVG `url(...)`；
//! - `mix-blend-mode` 放行 16 种标准 `<blend-mode>` 与 `plus-lighter`，显式拒绝 `plus-darker`；
//! - `background-blend-mode` 放行逗号分隔的 16 种标准 `<blend-mode>`，拒绝 `plus-lighter` / `plus-darker`。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::CapabilityError;
use super::capability_calc::{
    CalcExpected, as_ident_lower, check_calc_type, is_angle_value, is_color_value, is_length_value,
    is_non_negative_length_value, space_items,
};
use super::capability_values::unsupported;
use super::computed_enums::BlendModeVal;

fn is_var(v: &CssValue) -> bool {
    matches!(v, CssValue::Var { .. })
}

fn is_empty_args(args: &[CssValue]) -> bool {
    args.is_empty() || matches!(args, [CssValue::Empty])
}

/// CSS Filter Effects 1 非负 `<number-percentage>`（放行 `calc(...)` 与 `var(...)`，拒绝字面负值）。
fn is_non_negative_filter_factor(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::NumberPercentage, true),
        CssValue::Var { .. } => true,
        _ => false,
    }
}

fn is_filter_angle(v: &CssValue) -> bool {
    is_angle_value(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
}

fn check_drop_shadow_arg(
    prop_name: &'static str,
    arg: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_var(arg) {
        return Ok(());
    }
    let Some(tokens) = space_items(arg) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`drop-shadow()` expects 2 or 3 lengths and an optional color",
            "use `drop-shadow(<offset-x> <offset-y> [<blur-radius>] [<color>])`",
        ));
    };
    if tokens.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`drop-shadow()` requires at least two offset lengths",
            "use `drop-shadow(<offset-x> <offset-y> [<blur-radius>] [<color>])`",
        ));
    }

    let mut lengths = 0usize;
    let mut colors = 0usize;
    let mut vars = 0usize;
    let mut lengths_ended = false;

    for tok in tokens {
        if as_ident_lower(tok).as_deref() == Some("inset") {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "`drop-shadow()` does not support the `inset` keyword",
                "use `box-shadow: inset ...` for inset shadows",
            ));
        }
        if is_var(tok) {
            vars += 1;
            continue;
        }
        if is_length_value(tok) {
            if lengths_ended {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`drop-shadow()` length components must be contiguous",
                    "use `drop-shadow(<offset-x> <offset-y> [<blur-radius>] [<color>])`",
                ));
            }
            lengths += 1;
            if lengths > 3 {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`drop-shadow()` does not support a fourth spread-radius length",
                    "provide 2 or 3 lengths (`<offset-x> <offset-y> [<blur-radius>]`)",
                ));
            }
            if lengths == 3 && !is_non_negative_length_value(tok) {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`drop-shadow()` blur radius cannot be negative",
                    "use a non-negative blur length such as `4px` or `0`",
                ));
            }
            continue;
        }
        if is_color_value(tok) {
            if colors > 0 {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`drop-shadow()` accepts at most one color",
                    "provide a single color before or after the length components",
                ));
            }
            colors += 1;
            if lengths > 0 {
                lengths_ended = true;
            }
            continue;
        }
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid token in `drop-shadow()`",
            "use `drop-shadow(<offset-x> <offset-y> [<blur-radius>] [<color>])`",
        ));
    }

    if vars == 0 && !(2..=3).contains(&lengths) {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "`drop-shadow()` requires 2 or 3 lengths",
            "use `drop-shadow(<offset-x> <offset-y> [<blur-radius>] [<color>])`",
        ));
    }
    Ok(())
}

/// 校验标准滤镜列表值（供 `filter` 与 `backdrop-filter` 共用，支持 `none`、10 个标准滤镜函数与 `var(...)`，拒绝 `url(...)`）。
pub(super) fn check_filter_list_value(
    prop_name: &'static str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid filter value",
            "use `none` or one or more CSS filter functions (`blur()`, `brightness()`, `contrast()`, `grayscale()`, `hue-rotate()`, `invert()`, `opacity()`, `saturate()`, `sepia()`, `drop-shadow()`)",
        ));
    };
    if items.is_empty() {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid empty filter value",
            "use `none` or one or more CSS filter functions",
        ));
    }
    for item in items {
        if is_var(item) {
            continue;
        }
        let CssValue::Function { name, args } = item else {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "filter property only accepts `none`, `var(...)`, or CSS filter functions",
                "use `blur()`, `brightness()`, `contrast()`, `grayscale()`, `hue-rotate()`, `invert()`, `opacity()`, `saturate()`, `sepia()`, or `drop-shadow()`",
            ));
        };
        match name.to_ascii_lowercase().as_str() {
            "url" => {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "SVG `url()` filter references are outside ZenUI's 2D desktop rendering model",
                    "use standard CSS filter functions (`blur()`, `brightness()`, `contrast()`, `grayscale()`, `hue-rotate()`, `invert()`, `opacity()`, `saturate()`, `sepia()`, `drop-shadow()`)",
                ));
            }
            "blur" => {
                if !is_empty_args(args)
                    && !(args.len() == 1 && is_non_negative_length_value(&args[0]))
                {
                    return Err(unsupported!(
                        prop_name,
                        raw_value,
                        "`blur()` expects a single non-negative CSS length (percentages are not allowed)",
                        "use e.g. `blur(4px)` or `blur(0.5rem)`",
                    ));
                }
            }
            "brightness" | "contrast" | "grayscale" | "invert" | "opacity" | "saturate"
            | "sepia" => {
                if !is_empty_args(args)
                    && !(args.len() == 1 && is_non_negative_filter_factor(&args[0]))
                {
                    return Err(unsupported!(
                        prop_name,
                        raw_value,
                        "color filter function expects a single non-negative number or percentage",
                        "use e.g. `brightness(1.2)` or `grayscale(100%)`",
                    ));
                }
            }
            "hue-rotate" => {
                if !is_empty_args(args) && !(args.len() == 1 && is_filter_angle(&args[0])) {
                    return Err(unsupported!(
                        prop_name,
                        raw_value,
                        "`hue-rotate()` expects a single CSS angle or `0`",
                        "use e.g. `hue-rotate(90deg)` or `hue-rotate(0.25turn)`",
                    ));
                }
            }
            "drop-shadow" => {
                if args.len() != 1 {
                    return Err(unsupported!(
                        prop_name,
                        raw_value,
                        "`drop-shadow()` expects a single shadow specification",
                        "use `drop-shadow(<offset-x> <offset-y> [<blur-radius>] [<color>])`",
                    ));
                }
                check_drop_shadow_arg(prop_name, &args[0], raw_value)?;
            }
            _ => {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "unsupported filter function",
                    "use `blur()`, `brightness()`, `contrast()`, `grayscale()`, `hue-rotate()`, `invert()`, `opacity()`, `saturate()`, `sepia()`, or `drop-shadow()`",
                ));
            }
        }
    }
    Ok(())
}

/// 校验 S05 `filter` 属性值（支持 `none`、10 个标准滤镜函数与 `var(...)` 组合，拒绝 `url(...)`）。
pub(super) fn check_s05_filter(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    check_filter_list_value("filter", value, raw_value)
}

/// 校验 S05 `mix-blend-mode`（16 种标准 `<blend-mode>` + `plus-lighter`，显式拒绝 `plus-darker`）。
pub(super) fn check_s05_mix_blend_mode(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if BlendModeVal::from_css(&kw, true).is_some() {
            return Ok(());
        }
        if kw == "plus-darker" {
            return Err(unsupported!(
                "mix-blend-mode",
                raw_value,
                "`mix-blend-mode: plus-darker` is not supported in ZenUI",
                "use one of the 16 standard CSS blend modes (e.g. `multiply`, `darken`) or `plus-lighter`",
            ));
        }
    }
    Err(unsupported!(
        "mix-blend-mode",
        raw_value,
        "unsupported `mix-blend-mode` keyword",
        "use `normal`, `multiply`, `screen`, `overlay`, `darken`, `lighten`, `color-dodge`, `color-burn`, `hard-light`, `soft-light`, `difference`, `exclusion`, `hue`, `saturation`, `color`, `luminosity`, or `plus-lighter`",
    ))
}

/// 校验 S05 `background-blend-mode`（逗号分隔的 16 种标准 `<blend-mode>`，拒绝 `plus-lighter`/`plus-darker`）。
pub(super) fn check_s05_background_blend_mode(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::List { .. } | CssValue::Empty => {
            return Err(unsupported!(
                "background-blend-mode",
                raw_value,
                "`background-blend-mode` expects a comma-separated list of standard CSS blend modes",
                "use e.g. `multiply` or `multiply, screen`",
            ));
        }
        other => std::slice::from_ref(other),
    };
    if items.is_empty() {
        return Err(unsupported!(
            "background-blend-mode",
            raw_value,
            "`background-blend-mode` cannot be empty",
            "use one or more standard CSS blend modes such as `normal` or `multiply`",
        ));
    }
    for item in items {
        if is_var(item) {
            continue;
        }
        if let Some(kw) = as_ident_lower(item) {
            if BlendModeVal::from_css(&kw, false).is_some() {
                continue;
            }
            if matches!(kw.as_str(), "plus-lighter" | "plus-darker") {
                return Err(unsupported!(
                    "background-blend-mode",
                    raw_value,
                    "`plus-lighter` and `plus-darker` are not valid `background-blend-mode` keywords",
                    "use one of the 16 standard CSS blend modes (e.g. `normal`, `multiply`, `screen`, `overlay`)",
                ));
            }
        }
        return Err(unsupported!(
            "background-blend-mode",
            raw_value,
            "unsupported `background-blend-mode` keyword",
            "use comma-separated standard CSS blend modes (`normal`, `multiply`, `screen`, `overlay`, `darken`, `lighten`, `color-dodge`, `color-burn`, `hard-light`, `soft-light`, `difference`, `exclusion`, `hue`, `saturation`, `color`, `luminosity`)",
        ));
    }
    Ok(())
}
