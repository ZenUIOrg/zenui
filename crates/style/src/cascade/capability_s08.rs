//! S08 文本引擎扩展的能力矩阵闭默认值校验。
//!
//! 覆盖 S08 放行的全部文本与排版属性：`text-wrap` / `text-wrap-style`、`text-align: justify`、
//! `text-overflow: <string>`、`white-space` / `white-space-collapse`、`tab-size`、`text-indent`、
//! `word-spacing`、`text-transform`、`hyphens`、`font` 简写、`font-variant-caps`、
//! `font-feature-settings`、`font-variation-settings` 与 `-webkit-font-smoothing`。
//! 简写（`font`、`white-space`、`text-wrap`）直接复用真源展开器并逐项复核目标长手，
//! 杜绝简写与长手之间的影子校验分叉。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::CapabilityError;
use super::capability_calc::{
    as_ident_lower, is_finite_calc_number, is_finite_number, is_integer_value,
    is_length_percentage, is_non_negative_length_value, space_items,
    top_level_numbers_are_integers,
};
use super::capability_values::{check_property_value, unsupported};
use super::resolve_apply_fx::is_opentype_tag;
use super::text_types::{MAX_INTERNED_FONT_SETTINGS_ENTRIES, MAX_INTERNED_TEXT_OVERFLOW_BYTES};

/// 校验 `text-align`（支持逻辑/物理对齐与 S08 `justify`）。
pub(super) fn check_s08_text_align(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "start" | "end" | "left" | "right" | "center" | "justify"
        )
    {
        return Ok(());
    }
    Err(unsupported!(
        "text-align",
        raw_value,
        "unsupported `text-align` value",
        "use `start`, `end`, `left`, `right`, `center`, or `justify`",
    ))
}

/// 校验 `text-wrap` 简写与 `text-wrap-mode` 长手。
pub(super) fn check_s08_text_wrap(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let is_mode_only = prop_name == "text-wrap-mode";
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "wrap" | "nowrap") {
            return Ok(());
        }
        if !is_mode_only && matches!(kw.as_str(), "auto" | "balance" | "pretty" | "stable") {
            return Ok(());
        }
    }
    if !is_mode_only
        && let Some(items) = space_items(value)
        && items.len() == 2
    {
        let k0 = as_ident_lower(&items[0]);
        let k1 = as_ident_lower(&items[1]);
        let is_mode = |k: Option<&str>| matches!(k, Some("wrap" | "nowrap"));
        let is_style =
            |k: Option<&str>| matches!(k, Some("auto" | "balance" | "pretty" | "stable"));
        let v0_var = matches!(items[0], CssValue::Var { .. });
        let v1_var = matches!(items[1], CssValue::Var { .. });
        if (is_mode(k0.as_deref()) && (is_style(k1.as_deref()) || v1_var))
            || (is_style(k0.as_deref()) && (is_mode(k1.as_deref()) || v1_var))
            || (v0_var && (is_mode(k1.as_deref()) || is_style(k1.as_deref()) || v1_var))
        {
            return Ok(());
        }
    }
    Err(unsupported!(
        prop_name,
        raw_value,
        if is_mode_only {
            "`text-wrap-mode` only accepts `wrap` or `nowrap`"
        } else {
            "unsupported `text-wrap` value"
        },
        if is_mode_only {
            "use `wrap` or `nowrap`"
        } else {
            "use `wrap`, `nowrap`, `auto`, `balance`, `pretty`, `stable`, or a `<mode> <style>` pair"
        },
    ))
}

/// 校验 `text-wrap-style`。
pub(super) fn check_s08_text_wrap_style(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(kw.as_str(), "auto" | "balance" | "pretty" | "stable")
    {
        return Ok(());
    }
    Err(unsupported!(
        "text-wrap-style",
        raw_value,
        "`text-wrap-style` only accepts `auto`, `balance`, `pretty`, or `stable`",
        "use `auto`, `balance`, `pretty`, or `stable`",
    ))
}

/// 校验 `text-overflow`（支持 `clip`、`ellipsis` 与单字符串 `<string>`）。
pub(super) fn check_s08_text_overflow(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(kw.as_str(), "clip" | "ellipsis")
    {
        return Ok(());
    }
    if let CssValue::String(s) = value {
        if s.len() > MAX_INTERNED_TEXT_OVERFLOW_BYTES {
            return Err(unsupported!(
                "text-overflow",
                raw_value,
                "`text-overflow` custom string exceeds maximum byte length (1024 bytes)",
                "shorten the custom `text-overflow` truncation string",
            ));
        }
        return Ok(());
    }
    Err(unsupported!(
        "text-overflow",
        raw_value,
        "`text-overflow` only accepts `clip`, `ellipsis`, or a single quoted string",
        "use `clip`, `ellipsis`, or a quoted string such as `\"...\"`",
    ))
}

/// 校验 `white-space` 简写（含遗留单关键字与 CSS Text 4 双值组合）。
pub(super) fn check_s08_white_space(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "white-space",
            raw_value,
            "invalid `white-space` value",
            "use `normal`, `nowrap`, `pre`, `pre-line`, `pre-wrap`, `break-spaces`, or a `<collapse> <wrap>` pair",
        ));
    };
    let Some(decls) = super::shorthand_expand::expand_white_space(items) else {
        return Err(unsupported!(
            "white-space",
            raw_value,
            "unsupported `white-space` value",
            "use `normal`, `nowrap`, `pre`, `pre-line`, `pre-wrap`, `break-spaces`, or a `<collapse> <wrap>` pair",
        ));
    };
    for (target, sub_val) in decls {
        let sub_raw = super::shorthand::serialize_css_value_raw(&sub_val);
        check_property_value(target, &sub_val, &sub_raw)?;
    }
    Ok(())
}

/// 校验 `white-space-collapse`。
pub(super) fn check_s08_white_space_collapse(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "collapse" | "preserve" | "preserve-breaks" | "preserve-spaces" | "break-spaces"
        )
    {
        return Ok(());
    }
    Err(unsupported!(
        "white-space-collapse",
        raw_value,
        "unsupported `white-space-collapse` value",
        "use `collapse`, `preserve`, `preserve-breaks`, `preserve-spaces`, or `break-spaces`",
    ))
}

/// 校验 `tab-size`（非负 `<number>` 或非负 `<length>`）。
pub(super) fn check_s08_tab_size(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let valid_num = matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e));
    if valid_num || is_non_negative_length_value(value) {
        return Ok(());
    }
    Err(unsupported!(
        "tab-size",
        raw_value,
        "`tab-size` expects a non-negative number or CSS length",
        "use a non-negative integer/number (e.g. `4`) or length (e.g. `2rem`)",
    ))
}

/// 校验 `text-indent`（`<length-percentage> && hanging? && each-line?`）。
pub(super) fn check_s08_text_indent(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "text-indent",
            raw_value,
            "invalid `text-indent` value",
            "use a CSS length/percentage with optional `hanging` and `each-line` keywords",
        ));
    };
    if items.is_empty() || items.len() > 3 {
        return Err(unsupported!(
            "text-indent",
            raw_value,
            "unexpected number of components in `text-indent`",
            "use `<length-percentage>` with optional `hanging` and/or `each-line`",
        ));
    }
    let (mut seen_lp, mut seen_hanging, mut seen_each_line) = (false, false, false);
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        match as_ident_lower(item).as_deref() {
            Some("hanging") if !seen_hanging => seen_hanging = true,
            Some("each-line") if !seen_each_line => seen_each_line = true,
            _ if !seen_lp && is_length_percentage(item) => seen_lp = true,
            _ => {
                return Err(unsupported!(
                    "text-indent",
                    raw_value,
                    "invalid `text-indent` component",
                    "use `<length-percentage>` with optional `hanging` and/or `each-line`",
                ));
            }
        }
    }
    if seen_lp || items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
        Ok(())
    } else {
        Err(unsupported!(
            "text-indent",
            raw_value,
            "`text-indent` requires a `<length-percentage>` component",
            "provide a length or percentage such as `16px`, `-1px`, or `2em`",
        ))
    }
}

/// 校验 `word-spacing`（`normal` 或 `<length-percentage>`）。
pub(super) fn check_s08_word_spacing(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("normal") || is_length_percentage(value) {
        return Ok(());
    }
    Err(unsupported!(
        "word-spacing",
        raw_value,
        "`word-spacing` expects `normal` or a CSS length/percentage",
        "use `normal`, a length (e.g. `4px`, `0.25em`), or a percentage",
    ))
}

/// 校验 `text-transform`。
pub(super) fn check_s08_text_transform(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "none" | "capitalize" | "uppercase" | "lowercase" | "full-width" | "full-size-kana"
        )
    {
        return Ok(());
    }
    Err(unsupported!(
        "text-transform",
        raw_value,
        "unsupported `text-transform` value",
        "use `none`, `uppercase`, `lowercase`, `capitalize`, `full-width`, or `full-size-kana`",
    ))
}

/// 校验 `hyphens`。
pub(super) fn check_s08_hyphens(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(kw.as_str(), "none" | "manual" | "auto")
    {
        return Ok(());
    }
    Err(unsupported!(
        "hyphens",
        raw_value,
        "`hyphens` only accepts `none`, `manual`, or `auto`",
        "use `none`, `manual`, or `auto`",
    ))
}

/// 校验 `font-variant-caps`。
pub(super) fn check_s08_font_variant_caps(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "normal"
                | "small-caps"
                | "all-small-caps"
                | "petite-caps"
                | "all-petite-caps"
                | "unicase"
                | "titling-caps"
        )
    {
        return Ok(());
    }
    Err(unsupported!(
        "font-variant-caps",
        raw_value,
        "unsupported `font-variant-caps` value",
        "use `normal`, `small-caps`, `all-small-caps`, `petite-caps`, `all-petite-caps`, `unicase`, or `titling-caps`",
    ))
}

/// 校验 `font-feature-settings`。
pub(super) fn check_s08_font_feature_settings(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("normal") {
        return Ok(());
    }
    let entries = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if entries.is_empty() || entries.len() > MAX_INTERNED_FONT_SETTINGS_ENTRIES {
        return Err(unsupported!(
            "font-feature-settings",
            raw_value,
            "`font-feature-settings` must contain 1 to 128 comma-separated feature entries",
            "use `normal` or comma-separated 4-character OpenType feature tags such as `\"liga\" 1, \"ss01\"`",
        ));
    }
    if !super::value::css_value_contains_var(value) && !top_level_numbers_are_integers(raw_value) {
        return Err(unsupported!(
            "font-feature-settings",
            raw_value,
            "`font-feature-settings` numeric feature values must be non-negative integers",
            "use `on`, `off`, or a non-negative integer such as `\"cv02\" 1`",
        ));
    }
    for entry in entries {
        if matches!(entry, CssValue::Var { .. }) {
            continue;
        }
        let Some(parts) = space_items(entry) else {
            return Err(unsupported!(
                "font-feature-settings",
                raw_value,
                "invalid `font-feature-settings` entry",
                "use a 4-character OpenType tag optionally followed by `on`, `off`, or a non-negative integer",
            ));
        };
        let valid = match parts {
            [CssValue::String(tag)] => is_opentype_tag(tag),
            [CssValue::String(tag), flag] => {
                is_opentype_tag(tag)
                    && (matches!(flag, CssValue::Var { .. })
                        || matches!(as_ident_lower(flag).as_deref(), Some("on" | "off"))
                        || (is_integer_value(flag)
                            && !matches!(flag, CssValue::Number(n) if *n < 0.0)))
            }
            [a, b] if matches!(a, CssValue::Var { .. }) || matches!(b, CssValue::Var { .. }) => {
                true
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported!(
                "font-feature-settings",
                raw_value,
                "invalid OpenType feature tag or value in `font-feature-settings`",
                "use a 4-character ASCII OpenType tag such as `\"smcp\"` or `\"liga\" 0`",
            ));
        }
    }
    Ok(())
}

/// 校验 `font-variation-settings`。
pub(super) fn check_s08_font_variation_settings(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("normal") {
        return Ok(());
    }
    let entries = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if entries.is_empty() || entries.len() > MAX_INTERNED_FONT_SETTINGS_ENTRIES {
        return Err(unsupported!(
            "font-variation-settings",
            raw_value,
            "`font-variation-settings` must contain 1 to 128 comma-separated axis entries",
            "use `normal` or comma-separated 4-character axis tags with numbers such as `\"wght\" 550`",
        ));
    }
    for entry in entries {
        if matches!(entry, CssValue::Var { .. }) {
            continue;
        }
        let Some(parts) = space_items(entry) else {
            return Err(unsupported!(
                "font-variation-settings",
                raw_value,
                "invalid `font-variation-settings` entry",
                "provide a 4-character OpenType variation axis tag followed by a number",
            ));
        };
        let valid = match parts {
            [CssValue::String(tag), num] => {
                is_opentype_tag(tag)
                    && (matches!(num, CssValue::Var { .. })
                        || is_finite_number(num)
                        || matches!(num, CssValue::Calc(e) if is_finite_calc_number(e)))
            }
            [a, b] if matches!(a, CssValue::Var { .. }) || matches!(b, CssValue::Var { .. }) => {
                true
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported!(
                "font-variation-settings",
                raw_value,
                "invalid OpenType variation axis tag or number in `font-variation-settings`",
                "use a 4-character ASCII axis tag and finite number such as `\"opsz\" 24`",
            ));
        }
    }
    Ok(())
}

/// 校验 `-webkit-font-smoothing`。
pub(super) fn check_s08_font_smoothing(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "auto" | "antialiased" | "subpixel-antialiased" | "none"
        )
    {
        return Ok(());
    }
    Err(unsupported!(
        "-webkit-font-smoothing",
        raw_value,
        "`-webkit-font-smoothing` only accepts `auto`, `antialiased`, `subpixel-antialiased`, or `none`",
        "use `auto`, `antialiased`, `subpixel-antialiased`, or `none`",
    ))
}

/// 校验 `font-size`（长度、百分比、`calc()` 或 CSS Fonts 4 绝对/相对字号关键字）。
pub(super) fn check_s08_font_size(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && matches!(
            kw.as_str(),
            "xx-small"
                | "x-small"
                | "small"
                | "medium"
                | "large"
                | "x-large"
                | "xx-large"
                | "xxx-large"
                | "smaller"
                | "larger"
        )
    {
        return Ok(());
    }
    if super::capability_calc::is_non_negative_length_percentage(value) {
        return Ok(());
    }
    Err(unsupported!(
        "font-size",
        raw_value,
        "invalid `font-size` value",
        "use a non-negative CSS length, percentage, `calc(...)`, or a CSS font-size keyword such as `medium` or `large`",
    ))
}

/// 校验 `font` 简写：直接复用 `expand_font_shorthand` 并将每条展开长手送入 `check_property_value` 单源复核。
pub(super) fn check_s08_font_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    let Some(decls) = super::shorthand_bg_font::expand_font_shorthand(value) else {
        return Err(unsupported!(
            "font",
            raw_value,
            "invalid `font` shorthand syntax",
            "use `[style] [small-caps] [weight] [stretch] <size>[/<line-height>] <font-family>` or a CSS system-font keyword",
        ));
    };
    for (target, sub_val) in decls {
        let sub_raw = super::shorthand::serialize_css_value_raw(&sub_val);
        check_property_value(target, &sub_val, &sub_raw)?;
    }
    Ok(())
}
