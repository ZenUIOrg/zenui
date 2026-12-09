//! 阴影、滤镜、混合模式、过渡、动画与 2D/3D 变换类 Tailwind 工具展开。

use crate::candidate::{CandidateModifier, CandidateValue, parse_candidate_value, split_top_level};
use crate::order::AstNode;

use super::static_utils::{BACKDROP_FILTER_VALUE, BOX_SHADOW_VALUE, FILTER_VALUE, TRANSFORM_VALUE};
use super::visual::{is_mix_blend_mode, shadow_opacity_modifier};
use super::{
    ThemeLookup, fraction_to_percent, is_positive_integer, is_valid_spacing_multiplier, negate_css,
    resolve_spacing_arg,
};

fn split_top_level_whitespace(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut start: Option<usize> = None;
    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\\' => {
                start.get_or_insert(idx);
                escaped = true;
            }
            '\'' | '"' => {
                quote = Some(ch);
                start.get_or_insert(idx);
            }
            '(' => {
                start.get_or_insert(idx);
                paren += 1;
            }
            ')' => {
                start.get_or_insert(idx);
                paren = paren.saturating_sub(1);
            }
            '[' => {
                start.get_or_insert(idx);
                bracket += 1;
            }
            ']' => {
                start.get_or_insert(idx);
                bracket = bracket.saturating_sub(1);
            }
            c if c.is_ascii_whitespace() && paren == 0 && bracket == 0 => {
                if let Some(s) = start.take() {
                    parts.push(&input[s..idx]);
                }
            }
            _ => {
                start.get_or_insert(idx);
            }
        }
    }
    if let Some(s) = start {
        parts.push(&input[s..]);
    }
    parts
}

fn is_shadow_length_or_keyword(token: &str) -> bool {
    if token.eq_ignore_ascii_case("inset") {
        return true;
    }
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("calc(")
        || lower.starts_with("min(")
        || lower.starts_with("max(")
        || lower.starts_with("clamp(")
    {
        return true;
    }
    let first = token.as_bytes().first().copied();
    matches!(first, Some(b'0'..=b'9' | b'-' | b'+' | b'.')) && !token.starts_with("--")
}

fn is_shadow_var(token: &str) -> bool {
    token
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("var("))
}

/// 判断阴影值原文是否为单个顶层 `var(...)` 调用（如 `var(--my-shadow)`），
/// 避免对 `(shadow:--my-shadow)` 或 `[shadow:var(--my-shadow)]` 误追加回退颜色。
pub(super) fn is_bare_var_call(value: &str) -> bool {
    let trimmed = value.trim_ascii();
    if !is_shadow_var(trimmed) || !trimmed.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in trimmed.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return idx + ch.len_utf8() == trimmed.len();
                }
            }
            _ => {}
        }
    }
    false
}

/// 将逗号分隔的一层或多层阴影各自包裹为独立的 CSS `drop-shadow(...)`，以空格串联。
fn wrap_drop_shadow_layers(shadow_list: &str) -> String {
    split_top_level(shadow_list, ',')
        .into_iter()
        .map(|layer| format!("drop-shadow({})", layer.trim_ascii()))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn looks_like_shadow(v: &str) -> bool {
    let layers = split_top_level(v, ',');
    if layers.is_empty() {
        return false;
    }
    let first_tokens = split_top_level_whitespace(layers[0].trim_ascii());
    if first_tokens.len() < 2 {
        return false;
    }
    if is_shadow_length_or_keyword(first_tokens[0]) {
        return true;
    }
    let len_count = first_tokens
        .iter()
        .filter(|t| is_shadow_length_or_keyword(t) && !t.eq_ignore_ascii_case("inset"))
        .count();
    len_count >= 2 && first_tokens.len() <= 6
}

/// 将阴影列表中每层的原始颜色包裹为 `var(<color_var>, <color>)`（与 Tailwind 4.3.5 `replaceShadowColors` 一致）。
pub(super) fn replace_shadow_colors(
    shadow_list: &str,
    color_var: &str,
    alpha_pct: Option<&str>,
) -> String {
    let layers = split_top_level(shadow_list, ',');
    let mut out_layers = Vec::with_capacity(layers.len());
    for layer in layers {
        let mut tokens: Vec<String> = split_top_level_whitespace(layer.trim_ascii())
            .into_iter()
            .map(str::to_owned)
            .collect();
        // 优先识别明确的非 `var(...)` 颜色词，避免把 `calc(...)` 或 `var(--offset)` 误包成颜色。
        let explicit_color_idx = tokens
            .iter()
            .position(|tok| !is_shadow_length_or_keyword(tok) && !is_shadow_var(tok));
        let color_idx = explicit_color_idx.or_else(|| {
            let explicit_len_count = tokens
                .iter()
                .filter(|t| is_shadow_length_or_keyword(t) && !t.eq_ignore_ascii_case("inset"))
                .count();
            if explicit_len_count >= 2 {
                // 颜色只能出现在长度段之外（首尾非 inset 位置），夹在长度之间的 `var(...)` 是长度。
                let first_non_inset = tokens.iter().position(|t| !t.eq_ignore_ascii_case("inset"));
                let last_idx = tokens.len().checked_sub(1);
                if let Some(i) = last_idx
                    && is_shadow_var(&tokens[i])
                {
                    return Some(i);
                }
                if let Some(i) = first_non_inset
                    && is_shadow_var(&tokens[i])
                {
                    return Some(i);
                }
            }
            None
        });
        if let Some(idx) = color_idx {
            let tok = &tokens[idx];
            let fallback = if let Some(pct) = alpha_pct {
                format!("oklab(from {tok} l a b / {pct})")
            } else {
                tok.clone()
            };
            tokens[idx] = format!("var({color_var}, {fallback})");
        } else if !tokens.is_empty() {
            tokens.push(format!("var({color_var}, currentcolor)"));
        }
        out_layers.push(tokens.join(" "));
    }
    out_layers.join(", ")
}

fn prepend_inset_if_missing(shadow_list: &str) -> String {
    split_top_level(shadow_list, ',')
        .into_iter()
        .map(|layer| {
            let trimmed = layer.trim_ascii();
            let has_inset = split_top_level_whitespace(trimmed)
                .iter()
                .any(|t| t.eq_ignore_ascii_case("inset"));
            if has_inset || trimmed.is_empty() {
                trimmed.to_owned()
            } else {
                format!("inset {trimmed}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn compile_effects_and_misc(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
    // Opacity
    if !negative
        && modifier.is_none()
        && let Some(arg) = stem.strip_prefix("opacity-")
    {
        let val = if is_valid_spacing_multiplier(arg) {
            format!("{arg}%")
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            value
        } else {
            return None;
        };
        return Some(vec![AstNode::decl("opacity", val)]);
    }

    // Shadow & Inset shadow
    if !negative {
        if stem == "inset-shadow" {
            let raw_shadow = theme.get_var("--inset-shadow")?;
            let alpha = shadow_opacity_modifier(theme, modifier)?;
            let mut nodes = vec![AstNode::at_root(vec![])];
            if let Some(ref pct) = alpha {
                nodes.push(AstNode::decl("--tw-inset-shadow-alpha", pct.clone()));
            }
            let with_inset = prepend_inset_if_missing(raw_shadow);
            nodes.push(AstNode::decl(
                "--tw-inset-shadow",
                replace_shadow_colors(&with_inset, "--tw-inset-shadow-color", alpha.as_deref()),
            ));
            nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
            return Some(nodes);
        }
        if let Some(arg) = stem.strip_prefix("inset-shadow-") {
            if arg == "none" && modifier.is_none() {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-inset-shadow", "0 0 #0000"),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]);
            }
            if let Some(raw_shadow) = theme.get_prefix("--inset-shadow", arg) {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = vec![AstNode::at_root(vec![])];
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-inset-shadow-alpha", pct.clone()));
                }
                nodes.push(AstNode::decl(
                    "--tw-inset-shadow",
                    replace_shadow_colors(raw_shadow, "--tw-inset-shadow-color", alpha.as_deref()),
                ));
                nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                return Some(nodes);
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (data_type.as_deref() == Some("shadow")
                    || (arg.starts_with('(') && data_type.is_none())
                    || (data_type.is_none()
                        && (is_bare_var_call(&value) || looks_like_shadow(&value))))
            {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = vec![AstNode::at_root(vec![])];
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-inset-shadow-alpha", pct.clone()));
                }
                let expr = if is_bare_var_call(&value) {
                    format!("inset {}", value.trim_ascii())
                } else {
                    let with_inset = prepend_inset_if_missing(&value);
                    replace_shadow_colors(&with_inset, "--tw-inset-shadow-color", alpha.as_deref())
                };
                nodes.push(AstNode::decl("--tw-inset-shadow", expr));
                nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                return Some(nodes);
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--box-shadow-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl(
                    "--tw-inset-shadow-color",
                    format!(
                        "color-mix(in oklab, {color} var(--tw-inset-shadow-alpha), transparent)"
                    ),
                )]);
            }
        }
        if stem == "shadow" {
            let raw_shadow = theme.get_var("--shadow")?;
            let alpha = shadow_opacity_modifier(theme, modifier)?;
            let mut nodes = vec![AstNode::at_root(vec![])];
            if let Some(ref pct) = alpha {
                nodes.push(AstNode::decl("--tw-shadow-alpha", pct.clone()));
            }
            nodes.push(AstNode::decl(
                "--tw-shadow",
                replace_shadow_colors(raw_shadow, "--tw-shadow-color", alpha.as_deref()),
            ));
            nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
            return Some(nodes);
        }
        if let Some(arg) = stem.strip_prefix("shadow-") {
            if arg == "none" && modifier.is_none() {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-shadow", "0 0 #0000"),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]);
            }
            if let Some(raw_shadow) = theme.get_prefix("--shadow", arg) {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = vec![AstNode::at_root(vec![])];
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-shadow-alpha", pct.clone()));
                }
                nodes.push(AstNode::decl(
                    "--tw-shadow",
                    replace_shadow_colors(raw_shadow, "--tw-shadow-color", alpha.as_deref()),
                ));
                nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                return Some(nodes);
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (data_type.as_deref() == Some("shadow")
                    || (arg.starts_with('(') && data_type.is_none())
                    || (data_type.is_none()
                        && (is_bare_var_call(&value) || looks_like_shadow(&value))))
            {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = vec![AstNode::at_root(vec![])];
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-shadow-alpha", pct.clone()));
                }
                let expr = if is_bare_var_call(&value) {
                    value.trim_ascii().to_owned()
                } else {
                    replace_shadow_colors(&value, "--tw-shadow-color", alpha.as_deref())
                };
                nodes.push(AstNode::decl("--tw-shadow", expr));
                nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                return Some(nodes);
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--box-shadow-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl(
                    "--tw-shadow-color",
                    format!("color-mix(in oklab, {color} var(--tw-shadow-alpha), transparent)"),
                )]);
            }
        }
        if stem == "drop-shadow" {
            let raw_shadow = theme.get_var("--drop-shadow")?;
            let alpha = shadow_opacity_modifier(theme, modifier)?;
            let mut nodes = vec![AstNode::at_root(vec![])];
            if let Some(ref pct) = alpha {
                nodes.push(AstNode::decl("--tw-drop-shadow-alpha", pct.clone()));
            }
            let substituted =
                replace_shadow_colors(raw_shadow, "--tw-drop-shadow-color", alpha.as_deref());
            nodes.push(AstNode::decl(
                "--tw-drop-shadow-size",
                wrap_drop_shadow_layers(&substituted),
            ));
            let is_multi_layer = split_top_level(raw_shadow, ',').len() > 1;
            let tw_drop_shadow = if alpha.is_some() {
                "var(--tw-drop-shadow-size)".to_owned()
            } else if theme.is_inline("--drop-shadow") {
                wrap_drop_shadow_layers(raw_shadow)
            } else if is_multi_layer {
                "var(--tw-drop-shadow-size)".to_owned()
            } else {
                "drop-shadow(var(--drop-shadow))".to_owned()
            };
            nodes.push(AstNode::decl("--tw-drop-shadow", tw_drop_shadow));
            nodes.push(AstNode::decl("filter", FILTER_VALUE));
            return Some(nodes);
        }
        if let Some(arg) = stem.strip_prefix("drop-shadow-") {
            if let Some(raw_shadow) = theme.get_prefix("--drop-shadow", arg) {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = vec![AstNode::at_root(vec![])];
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-drop-shadow-alpha", pct.clone()));
                }
                let substituted =
                    replace_shadow_colors(raw_shadow, "--tw-drop-shadow-color", alpha.as_deref());
                nodes.push(AstNode::decl(
                    "--tw-drop-shadow-size",
                    wrap_drop_shadow_layers(&substituted),
                ));
                let is_multi_layer = split_top_level(raw_shadow, ',').len() > 1;
                let var_name = format!("--drop-shadow-{arg}");
                let tw_drop_shadow = if alpha.is_some() || is_multi_layer {
                    "var(--tw-drop-shadow-size)".to_owned()
                } else if theme.is_inline(&var_name) {
                    wrap_drop_shadow_layers(raw_shadow)
                } else {
                    format!("drop-shadow(var({var_name}))")
                };
                nodes.push(AstNode::decl("--tw-drop-shadow", tw_drop_shadow));
                nodes.push(AstNode::decl("filter", FILTER_VALUE));
                return Some(nodes);
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                let is_bare_var = is_bare_var_call(&value);
                let is_var_shorthand = arg.starts_with('(') && data_type.is_none();
                let is_shadow = data_type.as_deref() == Some("shadow")
                    || is_var_shorthand
                    || (data_type.is_none() && (is_bare_var || looks_like_shadow(&value)));
                if is_shadow {
                    let alpha = shadow_opacity_modifier(theme, modifier)?;
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-drop-shadow-alpha", pct.clone()));
                    }
                    let size_expr = if is_bare_var {
                        format!("drop-shadow({})", value.trim_ascii())
                    } else {
                        let substituted = replace_shadow_colors(
                            &value,
                            "--tw-drop-shadow-color",
                            alpha.as_deref(),
                        );
                        wrap_drop_shadow_layers(&substituted)
                    };
                    nodes.push(AstNode::decl("--tw-drop-shadow-size", size_expr));
                    nodes.push(AstNode::decl(
                        "--tw-drop-shadow",
                        "var(--tw-drop-shadow-size)",
                    ));
                    nodes.push(AstNode::decl("filter", FILTER_VALUE));
                    return Some(nodes);
                }
            }
            if arg == "inherit" && modifier.is_none() {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-drop-shadow-color", "inherit"),
                    AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                ]);
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--drop-shadow-color", "--color"], arg, modifier)
            {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(
                        "--tw-drop-shadow-color",
                        format!(
                            "color-mix(in oklab, {color} var(--tw-drop-shadow-alpha), transparent)"
                        ),
                    ),
                    AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                ]);
            }
        }

        // Filters & Backdrop filters (支持默认/主题/数值与任意值)
        if modifier.is_none() {
            if stem == "blur" {
                let val = theme.resolve_var("--blur")?;
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-blur", format!("blur({val})")),
                    AstNode::decl("filter", FILTER_VALUE),
                ]);
            }
            if stem == "backdrop-blur" {
                let val = theme.resolve_var("--blur")?;
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-backdrop-blur", format!("blur({val})")),
                    AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
                ]);
            }
            if let Some(arg) = stem.strip_prefix("filter-")
                && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                return Some(vec![AstNode::decl("filter", value)]);
            }
            if let Some(arg) = stem.strip_prefix("backdrop-filter-")
                && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                return Some(vec![AstNode::decl("backdrop-filter", value)]);
            }
            if let Some(arg) = stem.strip_prefix("blur-") {
                let val = if theme.has_prefix("--blur", arg) {
                    format!("var(--blur-{arg})")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-blur", format!("blur({val})")),
                    AstNode::decl("filter", FILTER_VALUE),
                ]);
            }
            if let Some(arg) = stem.strip_prefix("backdrop-blur-") {
                let val = if theme.has_prefix("--blur", arg) {
                    format!("var(--blur-{arg})")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-backdrop-blur", format!("blur({val})")),
                    AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
                ]);
            }
            for (prefix, prop, func) in [
                ("brightness-", "--tw-brightness", "brightness"),
                ("contrast-", "--tw-contrast", "contrast"),
                ("grayscale-", "--tw-grayscale", "grayscale"),
                ("invert-", "--tw-invert", "invert"),
                ("saturate-", "--tw-saturate", "saturate"),
                ("sepia-", "--tw-sepia", "sepia"),
            ] {
                if let Some(arg) = stem.strip_prefix(prefix) {
                    let val = if is_positive_integer(arg) {
                        format!("{arg}%")
                    } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                        parse_candidate_value(arg)
                    {
                        value
                    } else {
                        return None;
                    };
                    return Some(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl(prop, format!("{func}({val})")),
                        AstNode::decl("filter", FILTER_VALUE),
                    ]);
                }
            }
            for (prefix, prop, func) in [
                (
                    "backdrop-brightness-",
                    "--tw-backdrop-brightness",
                    "brightness",
                ),
                ("backdrop-contrast-", "--tw-backdrop-contrast", "contrast"),
                (
                    "backdrop-grayscale-",
                    "--tw-backdrop-grayscale",
                    "grayscale",
                ),
                ("backdrop-invert-", "--tw-backdrop-invert", "invert"),
                ("backdrop-saturate-", "--tw-backdrop-saturate", "saturate"),
                ("backdrop-sepia-", "--tw-backdrop-sepia", "sepia"),
            ] {
                if let Some(arg) = stem.strip_prefix(prefix) {
                    let val = if is_positive_integer(arg) {
                        format!("{arg}%")
                    } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                        parse_candidate_value(arg)
                    {
                        value
                    } else {
                        return None;
                    };
                    return Some(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl(prop, format!("{func}({val})")),
                        AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
                    ]);
                }
            }
            if let Some(arg) = stem.strip_prefix("backdrop-opacity-") {
                let val = if is_valid_spacing_multiplier(arg) {
                    format!("{arg}%")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-backdrop-opacity", format!("opacity({val})")),
                    AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
                ]);
            }
            // Mix blend
            if let Some(arg) = stem.strip_prefix("mix-blend-")
                && is_mix_blend_mode(arg)
            {
                return Some(vec![AstNode::decl("mix-blend-mode", arg)]);
            }

            // Transitions / Duration / Delay / Ease / Animate / Content
            if let Some(arg) = stem.strip_prefix("transition-")
                && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                return Some(vec![
                    AstNode::decl("transition-property", value),
                    AstNode::decl(
                        "transition-timing-function",
                        "var(--tw-ease, var(--default-transition-timing-function))",
                    ),
                    AstNode::decl(
                        "transition-duration",
                        "var(--tw-duration, var(--default-transition-duration))",
                    ),
                ]);
            }
            if let Some(arg) = stem.strip_prefix("duration-") {
                let val = if is_positive_integer(arg) {
                    format!("{arg}ms")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![
                    AstNode::decl("--tw-duration", val.clone()),
                    AstNode::decl("transition-duration", val),
                ]);
            }
            if let Some(arg) = stem.strip_prefix("delay-") {
                let val = if is_positive_integer(arg) {
                    format!("{arg}ms")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![AstNode::decl("transition-delay", val)]);
            }
            if let Some(arg) = stem.strip_prefix("ease-") {
                let val = if arg == "linear" {
                    "linear".to_owned()
                } else if theme.has_prefix("--ease", arg) {
                    format!("var(--ease-{arg})")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![
                    AstNode::decl("--tw-ease", val.clone()),
                    AstNode::decl("transition-timing-function", val),
                ]);
            }
            if let Some(arg) = stem.strip_prefix("animate-") {
                let val = if arg == "none" {
                    "none".to_owned()
                } else if theme.has_prefix("--animate", arg) {
                    format!("var(--animate-{arg})")
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    value
                } else {
                    return None;
                };
                return Some(vec![AstNode::decl("animation", val)]);
            }
            if let Some(arg) = stem.strip_prefix("content-")
                && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                return Some(vec![
                    AstNode::decl("--tw-content", value),
                    AstNode::decl("content", "var(--tw-content)"),
                ]);
            }
        }
    }

    // `hue-rotate-*` 与 `backdrop-hue-rotate-*` 允许负值与任意值
    if modifier.is_none()
        && let Some(arg) = stem.strip_prefix("hue-rotate-")
    {
        let val = if is_positive_integer(arg) {
            if negative {
                format!("calc({arg}deg * -1)")
            } else {
                format!("{arg}deg")
            }
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            negate_css(&value, negative)
        } else {
            return None;
        };
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-hue-rotate", format!("hue-rotate({val})")),
            AstNode::decl("filter", FILTER_VALUE),
        ]);
    }
    if modifier.is_none()
        && let Some(arg) = stem.strip_prefix("backdrop-hue-rotate-")
    {
        let val = if is_positive_integer(arg) {
            if negative {
                format!("calc({arg}deg * -1)")
            } else {
                format!("{arg}deg")
            }
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            negate_css(&value, negative)
        } else {
            return None;
        };
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-hue-rotate", format!("hue-rotate({val})")),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ]);
    }

    // Transforms (`translate-x-`, `translate-y-`, `scale-x-`, `scale-y-`, `scale-`, `rotate-`, `skew-x-`, `skew-y-`, `skew-`)
    if let Some(arg) = full.strip_prefix("translate-x-") {
        let val = if arg == "full" {
            negate_css("100%", negative)
        } else if let Some(pct) = fraction_to_percent(arg, negative) {
            pct
        } else {
            resolve_spacing_arg(theme, arg, negative, false)?
        };
        return Some(vec![
            AstNode::decl("--tw-translate-x", val),
            AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
        ]);
    }
    if let Some(arg) = full.strip_prefix("translate-y-") {
        let val = if arg == "full" {
            negate_css("100%", negative)
        } else if let Some(pct) = fraction_to_percent(arg, negative) {
            pct
        } else {
            resolve_spacing_arg(theme, arg, negative, false)?
        };
        return Some(vec![
            AstNode::decl("--tw-translate-y", val),
            AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
        ]);
    }
    if let Some(arg) = full.strip_prefix("translate-") {
        let val = if arg == "full" {
            negate_css("100%", negative)
        } else if let Some(pct) = fraction_to_percent(arg, negative) {
            pct
        } else {
            resolve_spacing_arg(theme, arg, negative, false)?
        };
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-translate-x", val.clone()),
            AstNode::decl("--tw-translate-y", val),
            AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
        ]);
    }
    if modifier.is_none() {
        if let Some(arg) = stem.strip_prefix("scale-x-") {
            let val = if is_positive_integer(arg) {
                if negative {
                    format!("-{arg}%")
                } else {
                    format!("{arg}%")
                }
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                negate_css(&value, negative)
            } else {
                return None;
            };
            return Some(vec![
                AstNode::decl("--tw-scale-x", val),
                AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("scale-y-") {
            let val = if is_positive_integer(arg) {
                if negative {
                    format!("-{arg}%")
                } else {
                    format!("{arg}%")
                }
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                negate_css(&value, negative)
            } else {
                return None;
            };
            return Some(vec![
                AstNode::decl("--tw-scale-y", val),
                AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("scale-") {
            if is_positive_integer(arg) {
                let val = if negative {
                    format!("-{arg}%")
                } else {
                    format!("{arg}%")
                };
                return Some(vec![
                    AstNode::decl("--tw-scale-x", val.clone()),
                    AstNode::decl("--tw-scale-y", val.clone()),
                    AstNode::decl("--tw-scale-z", val),
                    AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
                ]);
            }
            if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
                return Some(vec![AstNode::decl("scale", negate_css(&value, negative))]);
            }
        }
        if let Some(arg) = stem.strip_prefix("rotate-") {
            if is_positive_integer(arg) {
                let val = if negative {
                    format!("calc({arg}deg * -1)")
                } else {
                    format!("{arg}deg")
                };
                return Some(vec![AstNode::decl("rotate", val)]);
            }
            if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
                return Some(vec![AstNode::decl("rotate", negate_css(&value, negative))]);
            }
        }
        if let Some(arg) = stem.strip_prefix("skew-x-") {
            let angle = if is_positive_integer(arg) {
                if negative {
                    format!("-{arg}deg")
                } else {
                    format!("{arg}deg")
                }
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                negate_css(&value, negative)
            } else {
                return None;
            };
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-skew-x", format!("skewX({angle})")),
                AstNode::decl("transform", TRANSFORM_VALUE),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("skew-y-") {
            let angle = if is_positive_integer(arg) {
                if negative {
                    format!("-{arg}deg")
                } else {
                    format!("{arg}deg")
                }
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                negate_css(&value, negative)
            } else {
                return None;
            };
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-skew-y", format!("skewY({angle})")),
                AstNode::decl("transform", TRANSFORM_VALUE),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("skew-") {
            let angle = if is_positive_integer(arg) {
                if negative {
                    format!("-{arg}deg")
                } else {
                    format!("{arg}deg")
                }
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                negate_css(&value, negative)
            } else {
                return None;
            };
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-skew-x", format!("skewX({angle})")),
                AstNode::decl("--tw-skew-y", format!("skewY({angle})")),
                AstNode::decl("transform", TRANSFORM_VALUE),
            ]);
        }
    }

    None
}
