//! 阴影、滤镜、混合模式、过渡、动画与 2D/3D 变换类 Tailwind 工具展开。

use crate::candidate::{CandidateModifier, CandidateValue, parse_candidate_value, split_top_level};
use crate::order::AstNode;

use super::infer::{infer_data_type, is_named_color_keyword};
use super::static_utils::{
    BOX_SHADOW_VALUE, FILTER_VALUE, TRANSFORM_VALUE, backdrop_filter_pair,
    backdrop_filter_with_slot,
};
use super::visual::{is_mix_blend_mode, shadow_opacity_modifier};
use super::{
    CompiledUtility, ThemeLookup, is_positive_integer, is_valid_spacing_multiplier, negate_css,
    resolve_spacing_values_in, strip_utility_prefix,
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

/// 对应 Tailwind 4.3.5 `replaceShadowColors` 的关键字集合（不含 `revert-layer`）。
fn is_shadow_keyword(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "inset" | "inherit" | "initial" | "revert" | "unset"
    )
}

/// 对应 Tailwind 4.3.5 `replaceShadowColors` 的显式颜色函数集合（含 `contrast-color`、`device-cmyk`、`--alpha`）。
fn is_shadow_color_fn(fn_name: &str) -> bool {
    matches!(
        fn_name.to_ascii_lowercase().as_str(),
        "color"
            | "color-mix"
            | "contrast-color"
            | "device-cmyk"
            | "hsl"
            | "hsla"
            | "hwb"
            | "lab"
            | "lch"
            | "light-dark"
            | "oklab"
            | "oklch"
            | "rgb"
            | "rgba"
            | "--alpha"
    )
}

/// 对应 Tailwind 4.3.5 `replaceShadowColors` 的长度函数集合（仅 `calc`/`clamp`/`max`/`min`/`--spacing`）。
fn is_shadow_length_fn(fn_name: &str) -> bool {
    matches!(
        fn_name.to_ascii_lowercase().as_str(),
        "calc" | "clamp" | "max" | "min" | "--spacing"
    )
}

/// 对应 Tailwind 4.3.5 `replaceShadowColors` 的长度字面量正则 `/^-?(\d+|\.\d+)(.*?)$/`。
fn is_shadow_length_word(token: &str) -> bool {
    let rest = token.strip_prefix('-').unwrap_or(token);
    let bytes = rest.as_bytes();
    matches!(bytes.first(), Some(b'0'..=b'9'))
        || (bytes.first() == Some(&b'.') && matches!(bytes.get(1), Some(b'0'..=b'9')))
}

/// 判断任意阴影参数是否应路由至 `--tw-*-shadow-color`（与 Tailwind 4.3.5 一致：
/// 仅显式 `[color:...]`/`(color:--...)` 或 `inferDataType(val, ["color"]) == "color"` 走颜色分支，
/// 其余所有任意值均默认走阴影分支）。
pub(super) fn is_arbitrary_shadow_color(arg: &str, value: &str, data_type: Option<&str>) -> bool {
    data_type == Some("color")
        || (data_type.is_none()
            && !arg.starts_with('(')
            && infer_data_type(value, &["color"]) == Some("color"))
}

/// 将逗号分隔的一层或多层阴影各自包裹为独立的 CSS `drop-shadow(...)`，以空格串联。
fn wrap_drop_shadow_layers(shadow_list: &str) -> String {
    split_top_level(shadow_list, ',')
        .into_iter()
        .map(|layer| format!("drop-shadow({})", layer.trim_ascii()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 对应 Tailwind 4.3.5 `replaceShadowColors`：逐层替换显式颜色或唯一未知颜色槽，
/// 并在含 `var(...)` 颜色或 `var(...)` 透明度时返回基础声明与 `@supports (color: lab(from red l a b))` 覆写对。
fn replace_shadow_colors_pair(
    shadow_list: &str,
    color_var: &str,
    alpha_pct: Option<&str>,
) -> (String, Option<String>) {
    let mut needs_supports = false;
    let layers = split_top_level(shadow_list, ',');
    let mut base_layers = Vec::with_capacity(layers.len());
    let mut alpha_layers = Vec::with_capacity(layers.len());

    let apply_color = |tok: &str, alpha: Option<&str>, needs_sup: &mut bool| -> String {
        let Some(pct) = alpha else {
            return format!("var({color_var}, {tok})");
        };
        if tok.starts_with("current") {
            return format!("var({color_var}, color-mix(in oklab, {tok} {pct}, transparent))");
        }
        if tok.starts_with("var(") || pct.starts_with("var(") {
            *needs_sup = true;
        }
        format!("var({color_var}, oklab(from {tok} l a b / {pct}))")
    };

    for layer in layers {
        let trimmed = layer.trim_ascii();
        let tokens = split_top_level_whitespace(trimmed);
        let mut explicit_color_idx = None;
        let mut unknown_idx = None;
        let mut unknown_count = 0usize;
        let mut length_count = 0usize;

        for (idx, &tok) in tokens.iter().enumerate() {
            if let Some((fn_name, _)) = tok.split_once('(') {
                if is_shadow_color_fn(fn_name) {
                    explicit_color_idx = Some(idx);
                    break;
                }
                if is_shadow_length_fn(fn_name) {
                    length_count += 1;
                    continue;
                }
                unknown_idx = Some(idx);
                unknown_count += 1;
                continue;
            }
            if is_shadow_keyword(tok) {
                continue;
            }
            if is_shadow_length_word(tok) {
                length_count += 1;
                continue;
            }
            if tok.starts_with('#') || is_named_color_keyword(tok) {
                explicit_color_idx = Some(idx);
                break;
            }
            unknown_idx = Some(idx);
            unknown_count += 1;
        }

        if let Some(idx) = explicit_color_idx {
            let mut base_toks: Vec<String> = tokens.iter().map(|&t| t.to_owned()).collect();
            let mut alpha_toks = base_toks.clone();
            let mut dummy = false;
            base_toks[idx] = apply_color(tokens[idx], None, &mut dummy);
            alpha_toks[idx] = apply_color(tokens[idx], alpha_pct, &mut needs_supports);
            base_layers.push(base_toks.join(" "));
            alpha_layers.push(alpha_toks.join(" "));
        } else if length_count < 2 {
            base_layers.push(trimmed.to_owned());
            alpha_layers.push(trimmed.to_owned());
        } else if unknown_count == 0 {
            let mut dummy = false;
            let base_c = apply_color("currentcolor", None, &mut dummy);
            let alpha_c = apply_color("currentcolor", alpha_pct, &mut needs_supports);
            base_layers.push(format!("{trimmed} {base_c}"));
            alpha_layers.push(format!("{trimmed} {alpha_c}"));
        } else if unknown_count == 1
            && let Some(idx) = unknown_idx
        {
            let mut base_toks: Vec<String> = tokens.iter().map(|&t| t.to_owned()).collect();
            let mut alpha_toks = base_toks.clone();
            let mut dummy = false;
            base_toks[idx] = apply_color(tokens[idx], None, &mut dummy);
            alpha_toks[idx] = apply_color(tokens[idx], alpha_pct, &mut needs_supports);
            base_layers.push(base_toks.join(" "));
            alpha_layers.push(alpha_toks.join(" "));
        } else {
            base_layers.push(trimmed.to_owned());
            alpha_layers.push(trimmed.to_owned());
        }
    }

    if needs_supports {
        (base_layers.join(", "), Some(alpha_layers.join(", ")))
    } else {
        (alpha_layers.join(", "), None)
    }
}

/// 产出 `shadow`/`inset-shadow`/`text-shadow` 的核心声明（含必要的 `@supports (color: lab(from red l a b))` 覆写）。
pub(super) fn push_shadow_decls(
    nodes: &mut Vec<AstNode>,
    prop: &str,
    shadow_list: &str,
    color_var: &str,
    alpha_pct: Option<&str>,
    prepend_inset: bool,
) {
    let (base_raw, supports_raw) = replace_shadow_colors_pair(shadow_list, color_var, alpha_pct);
    let format_val = |s: String| {
        if prepend_inset {
            prepend_inset_if_missing(&s)
        } else {
            s
        }
    };
    nodes.push(AstNode::decl(prop, format_val(base_raw)));
    if let Some(ov) = supports_raw {
        nodes.push(AstNode::at_rule(
            "@supports",
            "(color: lab(from red l a b))",
            vec![AstNode::decl(prop, format_val(ov))],
        ));
    }
}

fn push_drop_shadow_size_decls(
    nodes: &mut Vec<AstNode>,
    shadow_list: &str,
    alpha_pct: Option<&str>,
) {
    let (base_raw, supports_raw) =
        replace_shadow_colors_pair(shadow_list, "--tw-drop-shadow-color", alpha_pct);
    nodes.push(AstNode::decl(
        "--tw-drop-shadow-size",
        wrap_drop_shadow_layers(&base_raw),
    ));
    if let Some(ov) = supports_raw {
        nodes.push(AstNode::at_rule(
            "@supports",
            "(color: lab(from red l a b))",
            vec![AstNode::decl(
                "--tw-drop-shadow-size",
                wrap_drop_shadow_layers(&ov),
            )],
        ));
    }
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
    out: &mut Vec<CompiledUtility>,
) {
    compile_translate_utility(theme, negative, full, out);

    // Opacity
    if !negative
        && modifier.is_none()
        && let Some(arg) = strip_utility_prefix(stem, "opacity-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(value),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--opacity", &n) {
                    Some(v)
                } else if is_valid_spacing_multiplier(&n) {
                    Some(format!("{n}%"))
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(vec![AstNode::decl("opacity", val)]));
    }

    // Shadow & Inset shadow & Drop shadow
    if !negative {
        if stem == "inset-shadow"
            && let Some(raw_shadow) = theme.get_var("--inset-shadow")
            && let Some(alpha) = shadow_opacity_modifier(modifier)
        {
            let mut nodes = vec![AstNode::at_root(vec![])];
            if let Some(ref pct) = alpha {
                nodes.push(AstNode::decl("--tw-inset-shadow-alpha", pct.clone()));
            }
            push_shadow_decls(
                &mut nodes,
                "--tw-inset-shadow",
                raw_shadow,
                "--tw-inset-shadow-color",
                alpha.as_deref(),
                true,
            );
            nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
            out.push(CompiledUtility::single(nodes));
        }
        if let Some(arg) = strip_utility_prefix(stem, "inset-shadow-") {
            if arg == "none" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-inset-shadow", "inset 0 0 #0000"),
                        AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                    ]));
                }
            } else if arg == "inherit" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-inset-shadow-color", arg),
                    ]));
                }
            } else if let Some(raw_shadow) = theme.get_prefix("--inset-shadow", arg) {
                if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-inset-shadow-alpha", pct.clone()));
                    }
                    push_shadow_decls(
                        &mut nodes,
                        "--tw-inset-shadow",
                        raw_shadow,
                        "--tw-inset-shadow-color",
                        alpha.as_deref(),
                        true,
                    );
                    nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(CandidateValue::Arbitrary { value, data_type }) =
                parse_candidate_value(arg)
            {
                if is_arbitrary_shadow_color(arg, &value, data_type.as_deref()) {
                    if let Some(color) = theme.resolve_color_value_in(
                        &["--box-shadow-color", "--color"],
                        arg,
                        modifier,
                    ) {
                        out.push(CompiledUtility::single(vec![
                            AstNode::at_root(vec![]),
                            AstNode::decl(
                                "--tw-inset-shadow-color",
                                format!(
                                    "color-mix(in oklab, {color} var(--tw-inset-shadow-alpha), transparent)"
                                ),
                            ),
                        ]));
                    }
                } else if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-inset-shadow-alpha", pct.clone()));
                    }
                    push_shadow_decls(
                        &mut nodes,
                        "--tw-inset-shadow",
                        &value,
                        "--tw-inset-shadow-color",
                        alpha.as_deref(),
                        true,
                    );
                    nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(color) =
                theme.resolve_color_value_in(&["--box-shadow-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(
                        "--tw-inset-shadow-color",
                        format!(
                            "color-mix(in oklab, {color} var(--tw-inset-shadow-alpha), transparent)"
                        ),
                    ),
                ]));
            }
        }
        if stem == "shadow"
            && let Some(raw_shadow) = theme.get_var("--shadow")
            && let Some(alpha) = shadow_opacity_modifier(modifier)
        {
            let mut nodes = vec![AstNode::at_root(vec![])];
            if let Some(ref pct) = alpha {
                nodes.push(AstNode::decl("--tw-shadow-alpha", pct.clone()));
            }
            push_shadow_decls(
                &mut nodes,
                "--tw-shadow",
                raw_shadow,
                "--tw-shadow-color",
                alpha.as_deref(),
                false,
            );
            nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
            out.push(CompiledUtility::single(nodes));
        }
        if let Some(arg) = strip_utility_prefix(stem, "shadow-") {
            if arg == "none" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-shadow", "0 0 #0000"),
                        AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                    ]));
                }
            } else if arg == "inherit" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-shadow-color", arg),
                    ]));
                }
            } else if let Some(raw_shadow) = theme.get_prefix("--shadow", arg) {
                if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-shadow-alpha", pct.clone()));
                    }
                    push_shadow_decls(
                        &mut nodes,
                        "--tw-shadow",
                        raw_shadow,
                        "--tw-shadow-color",
                        alpha.as_deref(),
                        false,
                    );
                    nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(CandidateValue::Arbitrary { value, data_type }) =
                parse_candidate_value(arg)
            {
                if is_arbitrary_shadow_color(arg, &value, data_type.as_deref()) {
                    if let Some(color) = theme.resolve_color_value_in(
                        &["--box-shadow-color", "--color"],
                        arg,
                        modifier,
                    ) {
                        out.push(CompiledUtility::single(vec![
                            AstNode::at_root(vec![]),
                            AstNode::decl(
                                "--tw-shadow-color",
                                format!(
                                    "color-mix(in oklab, {color} var(--tw-shadow-alpha), transparent)"
                                ),
                            ),
                        ]));
                    }
                } else if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-shadow-alpha", pct.clone()));
                    }
                    push_shadow_decls(
                        &mut nodes,
                        "--tw-shadow",
                        &value,
                        "--tw-shadow-color",
                        alpha.as_deref(),
                        false,
                    );
                    nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(color) =
                theme.resolve_color_value_in(&["--box-shadow-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(
                        "--tw-shadow-color",
                        format!("color-mix(in oklab, {color} var(--tw-shadow-alpha), transparent)"),
                    ),
                ]));
            }
        }
        if stem == "drop-shadow"
            && let Some(raw_shadow) = theme.get_var("--drop-shadow")
            && let Some(resolved) = theme.resolve_var("--drop-shadow")
            && let Some(alpha) = shadow_opacity_modifier(modifier)
        {
            // 对齐 Tailwind 4.3.5 裸 `drop-shadow`：无论是否带 `/alpha` 修饰符，
            // `--tw-drop-shadow` 均展开解析后的 `--drop-shadow` 各层，而非指向 `var(--tw-drop-shadow-size)`。
            let mut nodes = vec![AstNode::at_root(vec![])];
            if let Some(ref pct) = alpha {
                nodes.push(AstNode::decl("--tw-drop-shadow-alpha", pct.clone()));
            }
            push_drop_shadow_size_decls(&mut nodes, raw_shadow, alpha.as_deref());
            nodes.push(AstNode::decl(
                "--tw-drop-shadow",
                wrap_drop_shadow_layers(&resolved),
            ));
            nodes.push(AstNode::decl("filter", FILTER_VALUE));
            out.push(CompiledUtility::single(nodes));
        }
        if let Some(arg) = strip_utility_prefix(stem, "drop-shadow-") {
            if let Some(raw_shadow) = theme.get_prefix("--drop-shadow", arg) {
                let var_name = format!("--drop-shadow-{arg}");
                if let Some(resolved) = theme.resolve_var(&var_name)
                    && let Some(alpha) = shadow_opacity_modifier(modifier)
                {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-drop-shadow-alpha", pct.clone()));
                    }
                    push_drop_shadow_size_decls(&mut nodes, raw_shadow, alpha.as_deref());
                    let tw_drop_shadow = if alpha.is_some() {
                        "var(--tw-drop-shadow-size)".to_owned()
                    } else {
                        wrap_drop_shadow_layers(&resolved)
                    };
                    nodes.push(AstNode::decl("--tw-drop-shadow", tw_drop_shadow));
                    nodes.push(AstNode::decl("filter", FILTER_VALUE));
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(CandidateValue::Arbitrary { value, data_type }) =
                parse_candidate_value(arg)
                && !is_arbitrary_shadow_color(arg, &value, data_type.as_deref())
            {
                if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-drop-shadow-alpha", pct.clone()));
                    }
                    push_drop_shadow_size_decls(&mut nodes, &value, alpha.as_deref());
                    nodes.push(AstNode::decl(
                        "--tw-drop-shadow",
                        "var(--tw-drop-shadow-size)",
                    ));
                    nodes.push(AstNode::decl("filter", FILTER_VALUE));
                    out.push(CompiledUtility::single(nodes));
                }
            } else if arg == "inherit" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-drop-shadow-color", "inherit"),
                        AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                    ]));
                }
            } else if let Some(color) =
                theme.resolve_color_value_in(&["--drop-shadow-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(
                        "--tw-drop-shadow-color",
                        format!(
                            "color-mix(in oklab, {color} var(--tw-drop-shadow-alpha), transparent)"
                        ),
                    ),
                    AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                ]));
            }
        }

        // Filters & Backdrop filters (支持默认/主题/数值与任意值)
        if modifier.is_none() {
            if stem == "blur"
                && let Some(val) = theme.resolve_var("--blur")
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-blur", format!("blur({val})")),
                    AstNode::decl("filter", FILTER_VALUE),
                ]));
            }
            if stem == "backdrop-blur"
                && let Some(val) = theme
                    .resolve_var("--backdrop-blur")
                    .or_else(|| theme.resolve_var("--blur"))
            {
                out.push(CompiledUtility::single(backdrop_filter_with_slot(
                    "--tw-backdrop-blur",
                    format!("blur({val})"),
                )));
            }
            if let Some(arg) = strip_utility_prefix(stem, "filter-")
                && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "filter", value,
                )]));
            }
            if let Some(arg) = strip_utility_prefix(stem, "backdrop-filter-")
                && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                out.push(CompiledUtility::single(backdrop_filter_pair(value)));
            }
            if let Some(arg) = strip_utility_prefix(stem, "blur-")
                && let Some(slot_val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(format!("blur({value})")),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix("--blur", &n) {
                            Some(format!("blur({v})"))
                        } else if n == "none" {
                            Some(" ".to_owned())
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-blur", slot_val),
                    AstNode::decl("filter", FILTER_VALUE),
                ]));
            }
            if let Some(arg) = strip_utility_prefix(stem, "backdrop-blur-")
                && let Some(slot_val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(format!("blur({value})")),
                    CandidateValue::Named(n) => {
                        if let Some(v) =
                            theme.resolve_namespaces(&["--backdrop-blur", "--blur"], &n)
                        {
                            Some(format!("blur({v})"))
                        } else if n == "none" {
                            Some(" ".to_owned())
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(backdrop_filter_with_slot(
                    "--tw-backdrop-blur",
                    slot_val,
                )));
            }
            for (prefix, prop, func, theme_key) in [
                (
                    "brightness-",
                    "--tw-brightness",
                    "brightness",
                    "--brightness",
                ),
                ("contrast-", "--tw-contrast", "contrast", "--contrast"),
                ("grayscale-", "--tw-grayscale", "grayscale", "--grayscale"),
                ("invert-", "--tw-invert", "invert", "--invert"),
                ("saturate-", "--tw-saturate", "saturate", "--saturate"),
                ("sepia-", "--tw-sepia", "sepia", "--sepia"),
            ] {
                if let Some(arg) = strip_utility_prefix(stem, prefix)
                    && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                        CandidateValue::Arbitrary { value, .. } => Some(value),
                        CandidateValue::Named(n) => {
                            if let Some(v) = theme.resolve_prefix(theme_key, &n) {
                                Some(v)
                            } else if is_positive_integer(&n) {
                                Some(format!("{n}%"))
                            } else {
                                None
                            }
                        }
                    })
                {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl(prop, format!("{func}({val})")),
                        AstNode::decl("filter", FILTER_VALUE),
                    ]));
                }
            }
            for (prefix, prop, func, backdrop_key, filter_key) in [
                (
                    "backdrop-brightness-",
                    "--tw-backdrop-brightness",
                    "brightness",
                    "--backdrop-brightness",
                    "--brightness",
                ),
                (
                    "backdrop-contrast-",
                    "--tw-backdrop-contrast",
                    "contrast",
                    "--backdrop-contrast",
                    "--contrast",
                ),
                (
                    "backdrop-grayscale-",
                    "--tw-backdrop-grayscale",
                    "grayscale",
                    "--backdrop-grayscale",
                    "--grayscale",
                ),
                (
                    "backdrop-invert-",
                    "--tw-backdrop-invert",
                    "invert",
                    "--backdrop-invert",
                    "--invert",
                ),
                (
                    "backdrop-saturate-",
                    "--tw-backdrop-saturate",
                    "saturate",
                    "--backdrop-saturate",
                    "--saturate",
                ),
                (
                    "backdrop-sepia-",
                    "--tw-backdrop-sepia",
                    "sepia",
                    "--backdrop-sepia",
                    "--sepia",
                ),
            ] {
                if let Some(arg) = strip_utility_prefix(stem, prefix)
                    && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                        CandidateValue::Arbitrary { value, .. } => Some(value),
                        CandidateValue::Named(n) => {
                            if let Some(v) =
                                theme.resolve_namespaces(&[backdrop_key, filter_key], &n)
                            {
                                Some(v)
                            } else if is_positive_integer(&n) {
                                Some(format!("{n}%"))
                            } else {
                                None
                            }
                        }
                    })
                {
                    out.push(CompiledUtility::single(backdrop_filter_with_slot(
                        prop,
                        format!("{func}({val})"),
                    )));
                }
            }
            if let Some(arg) = strip_utility_prefix(stem, "backdrop-opacity-")
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => {
                        if let Some(v) =
                            theme.resolve_namespaces(&["--backdrop-opacity", "--opacity"], &n)
                        {
                            Some(v)
                        } else if is_valid_spacing_multiplier(&n) {
                            Some(format!("{n}%"))
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(backdrop_filter_with_slot(
                    "--tw-backdrop-opacity",
                    format!("opacity({val})"),
                )));
            }
            // Transform origin
            if let Some(arg) = strip_utility_prefix(stem, "origin-")
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => {
                        theme.resolve_prefix("--transform-origin", &n).or_else(|| {
                            match n.as_str() {
                                "center" => Some("center"),
                                "top" => Some("top"),
                                "top-left" => Some("0 0"),
                                "top-right" => Some("100% 0"),
                                "right" => Some("100%"),
                                "bottom" => Some("bottom"),
                                "bottom-left" => Some("0 100%"),
                                "bottom-right" => Some("100% 100%"),
                                "left" => Some("0"),
                                _ => None,
                            }
                            .map(str::to_owned)
                        })
                    }
                })
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "transform-origin",
                    val,
                )]));
            }
            // Mix blend
            if let Some(arg) = strip_utility_prefix(stem, "mix-blend-")
                && is_mix_blend_mode(arg)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "mix-blend-mode",
                    arg,
                )]));
            }

            // Transitions / Duration / Delay / Ease / Animate / Content
            if let Some(arg) = strip_utility_prefix(stem, "transition-") {
                let transition_decls = |prop_val: String| {
                    vec![
                        AstNode::decl("transition-property", prop_val),
                        AstNode::decl(
                            "transition-timing-function",
                            "var(--tw-ease, var(--default-transition-timing-function))",
                        ),
                        AstNode::decl(
                            "transition-duration",
                            "var(--tw-duration, var(--default-transition-duration))",
                        ),
                    ]
                };
                if let Some(cv) = parse_candidate_value(arg) {
                    match cv {
                        CandidateValue::Arbitrary { value, .. } => {
                            out.push(CompiledUtility::single(transition_decls(value)));
                        }
                        CandidateValue::Named(n) => {
                            if let Some(v) = theme.resolve_prefix("--transition-property", &n) {
                                out.push(CompiledUtility::single(transition_decls(v)));
                            } else if n == "none" {
                                out.push(CompiledUtility::single(vec![AstNode::decl(
                                    "transition-property",
                                    "none",
                                )]));
                            } else if let Some(static_prop) = match n.as_str() {
                                "all" => Some("all"),
                                "colors" => Some(
                                    "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to",
                                ),
                                "opacity" => Some("opacity"),
                                "shadow" => Some("box-shadow"),
                                "transform" => Some("transform, translate, scale, rotate"),
                                _ => None,
                            } {
                                out.push(CompiledUtility::single(transition_decls(
                                    static_prop.to_owned(),
                                )));
                            }
                        }
                    }
                }
            }
            if let Some(arg) = strip_utility_prefix(stem, "duration-")
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix("--transition-duration", &n) {
                            Some(v)
                        } else if is_positive_integer(&n) {
                            Some(format!("{n}ms"))
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-duration", val.clone()),
                    AstNode::decl("transition-duration", val),
                ]));
            }
            if let Some(arg) = strip_utility_prefix(stem, "delay-")
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix("--transition-delay", &n) {
                            Some(v)
                        } else if is_positive_integer(&n) {
                            Some(format!("{n}ms"))
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "transition-delay",
                    val,
                )]));
            }
            if let Some(arg) = strip_utility_prefix(stem, "ease-")
                && let Some(cv) = parse_candidate_value(arg)
            {
                match cv {
                    CandidateValue::Named(n)
                        if n == "initial" && !theme.has_prefix("--ease", "initial") =>
                    {
                        out.push(CompiledUtility::single(vec![
                            AstNode::at_root(vec![]),
                            AstNode::decl("--tw-ease", "initial"),
                        ]));
                    }
                    other => {
                        let val = match other {
                            CandidateValue::Arbitrary { value, .. } => Some(value),
                            CandidateValue::Named(n) => {
                                if let Some(v) = theme.resolve_prefix("--ease", &n) {
                                    Some(v)
                                } else if n == "linear" {
                                    Some("linear".to_owned())
                                } else {
                                    None
                                }
                            }
                        };
                        if let Some(v) = val {
                            out.push(CompiledUtility::single(vec![
                                AstNode::at_root(vec![]),
                                AstNode::decl("--tw-ease", v.clone()),
                                AstNode::decl("transition-timing-function", v),
                            ]));
                        }
                    }
                }
            }
            if let Some(arg) = strip_utility_prefix(stem, "animate-")
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => theme
                        .resolve_prefix("--animate", &n)
                        .or_else(|| (n == "none").then(|| "none".to_owned())),
                })
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "animation",
                    val,
                )]));
            }
            if let Some(arg) = strip_utility_prefix(stem, "content-")
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => theme.resolve_prefix("--content", &n),
                })
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-content", val),
                    AstNode::decl("content", "var(--tw-content)"),
                ]));
            }
        }
    }

    // `hue-rotate-*` 与 `backdrop-hue-rotate-*` 允许负值、主题覆写与任意值
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(stem, "hue-rotate-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--hue-rotate", &n) {
                    Some(negate_css(&v, negative))
                } else if is_positive_integer(&n) {
                    Some(negate_css(&format!("{n}deg"), negative))
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-hue-rotate", format!("hue-rotate({val})")),
            AstNode::decl("filter", FILTER_VALUE),
        ]));
    }
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(stem, "backdrop-hue-rotate-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => {
                if let Some(v) =
                    theme.resolve_namespaces(&["--backdrop-hue-rotate", "--hue-rotate"], &n)
                {
                    Some(negate_css(&v, negative))
                } else if is_positive_integer(&n) {
                    Some(negate_css(&format!("{n}deg"), negative))
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(backdrop_filter_with_slot(
            "--tw-backdrop-hue-rotate",
            format!("hue-rotate({val})"),
        )));
    }

    // Transforms (`scale-x-`, `scale-y-`, `scale-`, `rotate-`, `skew-x-`, `skew-y-`, `skew-`)
    // 不早退，允许 `scale-x-*` / `skew-x-*` 同时命中父命名空间 `--scale-x-*` / `--skew-x-*`。
    if modifier.is_none() {
        for (prefix, slot) in [("scale-x-", "--tw-scale-x"), ("scale-y-", "--tw-scale-y")] {
            if let Some(arg) = strip_utility_prefix(stem, prefix)
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix("--scale", &n) {
                            Some(negate_css(&v, negative))
                        } else if is_positive_integer(&n) {
                            Some(negate_css(&format!("{n}%"), negative))
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(slot, val),
                    AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
                ]));
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "scale-")
            && let Some(cv) = parse_candidate_value(arg)
        {
            match cv {
                CandidateValue::Arbitrary { value, .. } => {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "scale",
                        negate_css(&value, negative),
                    )]));
                }
                CandidateValue::Named(n) => {
                    let base = theme
                        .resolve_prefix("--scale", &n)
                        .or_else(|| is_positive_integer(&n).then(|| format!("{n}%")));
                    if let Some(v) = base {
                        let val = negate_css(&v, negative);
                        out.push(CompiledUtility::single(vec![
                            AstNode::at_root(vec![]),
                            AstNode::decl("--tw-scale-x", val.clone()),
                            AstNode::decl("--tw-scale-y", val.clone()),
                            AstNode::decl("--tw-scale-z", val),
                            AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
                        ]));
                    }
                }
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "rotate-")
            && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
                CandidateValue::Named(n) => {
                    if let Some(v) = theme.resolve_prefix("--rotate", &n) {
                        Some(negate_css(&v, negative))
                    } else if is_positive_integer(&n) {
                        Some(negate_css(&format!("{n}deg"), negative))
                    } else {
                        None
                    }
                }
            })
        {
            out.push(CompiledUtility::single(vec![AstNode::decl("rotate", val)]));
        }
        for (prefix, slot, func) in [
            ("skew-x-", "--tw-skew-x", "skewX"),
            ("skew-y-", "--tw-skew-y", "skewY"),
        ] {
            if let Some(arg) = strip_utility_prefix(stem, prefix)
                && let Some(angle) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix("--skew", &n) {
                            Some(negate_css(&v, negative))
                        } else if is_positive_integer(&n) {
                            Some(negate_css(&format!("{n}deg"), negative))
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(slot, format!("{func}({angle})")),
                    AstNode::decl("transform", TRANSFORM_VALUE),
                ]));
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "skew-")
            && let Some(angle) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
                CandidateValue::Named(n) => {
                    if let Some(v) = theme.resolve_prefix("--skew", &n) {
                        Some(negate_css(&v, negative))
                    } else if is_positive_integer(&n) {
                        Some(negate_css(&format!("{n}deg"), negative))
                    } else {
                        None
                    }
                }
            })
        {
            out.push(CompiledUtility::single(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-skew-x", format!("skewX({angle})")),
                AstNode::decl("--tw-skew-y", format!("skewY({angle})")),
                AstNode::decl("transform", TRANSFORM_VALUE),
            ]));
        }
    }
}

fn compile_translate_utility(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    out: &mut Vec<CompiledUtility>,
) {
    for (prefix, slot) in [
        ("translate-x-", "--tw-translate-x"),
        ("translate-y-", "--tw-translate-y"),
    ] {
        if let Some(arg) = strip_utility_prefix(full, prefix) {
            let static_val = match arg {
                "full" => Some(if negative { "-100%" } else { "100%" }.to_owned()),
                "px" => Some(if negative { "-1px" } else { "1px" }.to_owned()),
                _ => None,
            };
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--translate", "--spacing"],
                negative,
                true,
                static_val,
            );
            if !vals.is_empty() {
                let sort_nodes = (vals.len() > 1).then(|| {
                    vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl(slot, vals[0].clone()),
                        AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
                    ]
                });
                let mut nodes = Vec::with_capacity(vals.len() + 2);
                nodes.push(AstNode::at_root(vec![]));
                for val in vals {
                    nodes.push(AstNode::decl(slot, val));
                }
                nodes.push(AstNode::decl(
                    "translate",
                    "var(--tw-translate-x) var(--tw-translate-y)",
                ));
                out.push(CompiledUtility { nodes, sort_nodes });
            }
        }
    }
    if let Some(arg) = strip_utility_prefix(full, "translate-") {
        let static_val = match arg {
            "full" => Some(if negative { "-100%" } else { "100%" }.to_owned()),
            "px" => Some(if negative { "-1px" } else { "1px" }.to_owned()),
            _ => None,
        };
        let vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--translate", "--spacing"],
            negative,
            true,
            static_val,
        );
        if !vals.is_empty() {
            let sort_nodes = (vals.len() > 1).then(|| {
                vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-translate-x", vals[0].clone()),
                    AstNode::decl("--tw-translate-y", vals[0].clone()),
                    AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
                ]
            });
            let mut nodes = Vec::with_capacity(2 + vals.len() * 2);
            nodes.push(AstNode::at_root(vec![]));
            for val in vals {
                nodes.push(AstNode::decl("--tw-translate-x", val.clone()));
                nodes.push(AstNode::decl("--tw-translate-y", val));
            }
            nodes.push(AstNode::decl(
                "translate",
                "var(--tw-translate-x) var(--tw-translate-y)",
            ));
            out.push(CompiledUtility { nodes, sort_nodes });
        }
    }
}
