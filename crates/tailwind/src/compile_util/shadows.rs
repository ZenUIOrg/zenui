//! 阴影家族（`shadow` / `inset-shadow` / `text-shadow` / `drop-shadow`）与上游 `it()`/`ye()`/`Ct()` 颜色替换。

use crate::candidate::{CandidateModifier, split_top_level};
use crate::order::AstNode;
use crate::properties::at_root_properties;

use super::borders_color_text::{BOX_SHADOW_VALUE, SHADOW_RING_PROPS};
use super::effects_motion::{FILTER_PROPS, FILTER_VALUE};
use super::infer::{infer_data_type, is_named_color_keyword};
use super::registry::{FunctionalValue, UtilityRegistry};
use super::{
    apply_color_modifier, as_color, is_valid_spacing_multiplier, with_alpha, with_oklab_alpha,
};

const ZERO_SHADOW: &str = "0 0 #0000";
const SUPPORTS_LAB: &str = "(color: lab(from red l a b))";

fn shadow_alpha_modifier(modifier: Option<&CandidateModifier>) -> Option<String> {
    let m = modifier?;
    if m.arbitrary {
        return Some(m.value.clone());
    }
    is_valid_spacing_multiplier(&m.value).then(|| format!("{}%", m.value))
}

// ── Tailwind 4.3.5 `it()` / `ye()` / `Ct()` 阴影颜色替换 ──

#[derive(Clone, Copy, PartialEq, Eq)]
enum TopTokenKind {
    Word,
    Function,
    Separator,
}

struct TopToken<'a> {
    kind: TopTokenKind,
    text: &'a str,
    fn_name: &'a str,
}

/// 按 Tailwind 4.3.5 值词法器 `Y(s)` 切分顶层词、函数与分隔符。
fn tokenize_shadow_layer(input: &str) -> Vec<TopToken<'_>> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if matches!(b, b':' | b',' | b'=' | b'>' | b'<' | b'\n' | b' ' | b'\t') {
            let start = i;
            while i < len
                && matches!(
                    bytes[i],
                    b':' | b',' | b'=' | b'>' | b'<' | b'\n' | b' ' | b'\t'
                )
            {
                i += 1;
            }
            out.push(TopToken {
                kind: TopTokenKind::Separator,
                text: &input[start..i],
                fn_name: "",
            });
            continue;
        }
        if b == b'/' {
            out.push(TopToken {
                kind: TopTokenKind::Word,
                text: &input[i..i + 1],
                fn_name: "",
            });
            i += 1;
            continue;
        }
        let start = i;
        while i < len {
            let c = bytes[i];
            if c == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if c == b'\'' || c == b'"' {
                let q = c;
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                    } else if bytes[i] == q {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            if c == b'(' {
                let fn_name = &input[start..i];
                let mut depth = 1usize;
                i += 1;
                while i < len && depth > 0 {
                    let ic = bytes[i];
                    if ic == b'\\' && i + 1 < len {
                        i += 2;
                    } else if ic == b'\'' || ic == b'"' {
                        let q = ic;
                        i += 1;
                        while i < len {
                            if bytes[i] == b'\\' && i + 1 < len {
                                i += 2;
                            } else if bytes[i] == q {
                                i += 1;
                                break;
                            } else {
                                i += 1;
                            }
                        }
                    } else if ic == b'(' {
                        depth += 1;
                        i += 1;
                    } else if ic == b')' {
                        depth -= 1;
                        i += 1;
                    } else {
                        i += 1;
                    }
                }
                out.push(TopToken {
                    kind: TopTokenKind::Function,
                    text: &input[start..i],
                    fn_name,
                });
                break;
            }
            if matches!(
                c,
                b'/' | b':' | b',' | b'=' | b'>' | b'<' | b'\n' | b' ' | b'\t' | b')'
            ) {
                out.push(TopToken {
                    kind: TopTokenKind::Word,
                    text: &input[start..i],
                    fn_name: "",
                });
                break;
            }
            i += 1;
        }
        if i == len
            && start < len
            && out.last().map(|t| t.text.as_ptr() as usize)
                != Some(input[start..].as_ptr() as usize)
        {
            out.push(TopToken {
                kind: TopTokenKind::Word,
                text: &input[start..len],
                fn_name: "",
            });
        }
    }
    out
}

fn is_shadow_length_word(w: &str) -> bool {
    let rest = w.strip_prefix('-').unwrap_or(w);
    let bytes = rest.as_bytes();
    match bytes.first() {
        Some(b) if b.is_ascii_digit() => true,
        Some(b'.') => bytes.get(1).is_some_and(u8::is_ascii_digit),
        _ => false,
    }
}

fn is_shadow_color_fn(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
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

fn is_shadow_length_fn(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "calc" | "clamp" | "max" | "min" | "--spacing"
    )
}

/// 对应 Tailwind 4.3.5 `it(shadow, replacement)`。
fn replace_shadow_colors(raw: &str, mut replace: impl FnMut(&str) -> String) -> String {
    split_top_level(raw, ',')
        .into_iter()
        .map(|part| {
            let trimmed = part.trim();
            let tokens = tokenize_shadow_layer(trimmed);
            let mut last_unknown: Option<usize> = None;
            let mut unknown_count = 0usize;
            let mut length_count = 0usize;
            let mut replaced_idx: Option<(usize, String)> = None;

            for (idx, tok) in tokens.iter().enumerate() {
                match tok.kind {
                    TopTokenKind::Separator => {}
                    TopTokenKind::Word => {
                        if matches!(
                            tok.text.to_ascii_lowercase().as_str(),
                            "inset" | "inherit" | "initial" | "revert" | "unset"
                        ) {
                            continue;
                        }
                        if is_shadow_length_word(tok.text) {
                            length_count += 1;
                            continue;
                        }
                        if tok.text.starts_with('#') || is_named_color_keyword(tok.text) {
                            replaced_idx = Some((idx, replace(tok.text)));
                            break;
                        }
                        last_unknown = Some(idx);
                        unknown_count += 1;
                    }
                    TopTokenKind::Function => {
                        if is_shadow_color_fn(tok.fn_name) {
                            replaced_idx = Some((idx, replace(tok.text)));
                            break;
                        }
                        if is_shadow_length_fn(tok.fn_name) {
                            length_count += 1;
                            continue;
                        }
                        last_unknown = Some(idx);
                        unknown_count += 1;
                    }
                }
            }

            if let Some((target, repl)) = replaced_idx {
                let mut buf = String::with_capacity(trimmed.len() + repl.len());
                for (idx, tok) in tokens.iter().enumerate() {
                    if idx == target {
                        buf.push_str(&repl);
                    } else {
                        buf.push_str(tok.text);
                    }
                }
                return buf;
            }
            if length_count < 2 {
                return trimmed.to_owned();
            }
            if unknown_count == 0 {
                return format!("{trimmed} {}", replace("currentcolor"));
            }
            if unknown_count == 1
                && let Some(target) = last_unknown
            {
                let repl = replace(tokens[target].text);
                let mut buf = String::with_capacity(trimmed.len() + repl.len());
                for (idx, tok) in tokens.iter().enumerate() {
                    if idx == target {
                        buf.push_str(&repl);
                    } else {
                        buf.push_str(tok.text);
                    }
                }
                return buf;
            }
            trimmed.to_owned()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn prepend_prefix_to_layers(value: String, prefix: &str) -> String {
    if prefix.is_empty() {
        return value;
    }
    let p = prefix.trim();
    split_top_level(&value, ',')
        .into_iter()
        .map(|layer| format!("{p} {}", layer.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 对应 Tailwind 4.3.5 `ye(prop, value, alpha, wrapColor, prefix)`。
fn emit_shadow_decls(
    prop: &str,
    raw: &str,
    alpha: Option<&str>,
    color_var: &str,
    prefix: &str,
) -> Vec<AstNode> {
    let wrap = |c: &str| format!("var({color_var}, {c})");
    let mut needs_supports = false;
    let alpha_val = replace_shadow_colors(raw, |u| match alpha {
        None => wrap(u),
        Some(a) => {
            if u.starts_with("current") {
                wrap(&with_alpha(u, a))
            } else {
                if u.starts_with("var(") || a.starts_with("var(") {
                    needs_supports = true;
                }
                wrap(&with_oklab_alpha(u, a))
            }
        }
    });
    if needs_supports {
        let fallback = prepend_prefix_to_layers(replace_shadow_colors(raw, wrap), prefix);
        let enhanced = prepend_prefix_to_layers(alpha_val, prefix);
        vec![
            AstNode::decl(prop, fallback),
            AstNode::AtRule {
                name: "@supports".to_owned(),
                params: SUPPORTS_LAB.to_owned(),
                nodes: vec![AstNode::decl(prop, enhanced)],
            },
        ]
    } else {
        vec![AstNode::decl(
            prop,
            prepend_prefix_to_layers(alpha_val, prefix),
        )]
    }
}

/// 对应 Tailwind 4.3.5 `Ct(prop, value, alpha, wrapColor)`（`drop-shadow` 专用）。
fn emit_drop_shadow_size(prop: &str, raw: &str, alpha: Option<&str>) -> Vec<AstNode> {
    let wrap = |c: &str| format!("var(--tw-drop-shadow-color, {c})");
    let mut needs_supports = false;
    let enhanced = split_top_level(raw, ',')
        .into_iter()
        .map(|layer| {
            let replaced = replace_shadow_colors(layer, |u| match alpha {
                None => wrap(u),
                Some(a) => {
                    if u.starts_with("current") {
                        wrap(&with_alpha(u, a))
                    } else {
                        if u.starts_with("var(") || a.starts_with("var(") {
                            needs_supports = true;
                        }
                        wrap(&with_oklab_alpha(u, a))
                    }
                }
            });
            format!("drop-shadow({replaced})")
        })
        .collect::<Vec<_>>()
        .join(" ");
    if needs_supports {
        let fallback = split_top_level(raw, ',')
            .into_iter()
            .map(|layer| format!("drop-shadow({})", replace_shadow_colors(layer, wrap)))
            .collect::<Vec<_>>()
            .join(" ");
        vec![
            AstNode::decl(prop, fallback),
            AstNode::AtRule {
                name: "@supports".to_owned(),
                params: SUPPORTS_LAB.to_owned(),
                nodes: vec![AstNode::decl(prop, enhanced)],
            },
        ]
    } else {
        vec![AstNode::decl(prop, enhanced)]
    }
}

pub(super) fn register_shadows(reg: &mut UtilityRegistry) {
    // 1. 阴影家族：shadow / inset-shadow / text-shadow / drop-shadow
    reg.functional("shadow", |theme, arg| {
        let alpha = shadow_alpha_modifier(arg.modifier);
        let Some(val) = arg.value.as_ref() else {
            let raw = theme.get_var("--shadow")?;
            if arg.modifier.is_some() && alpha.is_none() {
                return None;
            }
            let mut nodes = vec![at_root_properties(SHADOW_RING_PROPS)];
            if let Some(ref a) = alpha {
                nodes.push(AstNode::decl("--tw-shadow-alpha", a.clone()));
            }
            nodes.extend(emit_shadow_decls(
                "--tw-shadow",
                raw,
                alpha.as_deref(),
                "--tw-shadow-color",
                "",
            ));
            nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
            return Some(nodes);
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color"]));
                if dt == Some("color") {
                    let c = apply_color_modifier(theme, value, arg.modifier)?;
                    return Some(vec![
                        at_root_properties(SHADOW_RING_PROPS),
                        AstNode::decl(
                            "--tw-shadow-color",
                            with_alpha(&c, "var(--tw-shadow-alpha)"),
                        ),
                    ]);
                }
                if arg.modifier.is_some() && alpha.is_none() {
                    return None;
                }
                let mut nodes = vec![at_root_properties(SHADOW_RING_PROPS)];
                if let Some(ref a) = alpha {
                    nodes.push(AstNode::decl("--tw-shadow-alpha", a.clone()));
                }
                nodes.extend(emit_shadow_decls(
                    "--tw-shadow",
                    value,
                    alpha.as_deref(),
                    "--tw-shadow-color",
                    "",
                ));
                nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                Some(nodes)
            }
            FunctionalValue::Named { value, .. } => {
                match value.as_str() {
                    "none" => {
                        return arg.modifier.is_none().then(|| {
                            vec![
                                at_root_properties(SHADOW_RING_PROPS),
                                AstNode::decl("--tw-shadow", ZERO_SHADOW),
                                AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                            ]
                        });
                    }
                    "inherit" => {
                        return arg.modifier.is_none().then(|| {
                            vec![
                                at_root_properties(SHADOW_RING_PROPS),
                                AstNode::decl("--tw-shadow-color", "inherit"),
                            ]
                        });
                    }
                    _ => {}
                }
                let key = format!("--shadow-{value}");
                if let Some(raw) = theme.get_first(&[&key]) {
                    if arg.modifier.is_some() && alpha.is_none() {
                        return None;
                    }
                    let mut nodes = vec![at_root_properties(SHADOW_RING_PROPS)];
                    if let Some(ref a) = alpha {
                        nodes.push(AstNode::decl("--tw-shadow-alpha", a.clone()));
                    }
                    nodes.extend(emit_shadow_decls(
                        "--tw-shadow",
                        raw,
                        alpha.as_deref(),
                        "--tw-shadow-color",
                        "",
                    ));
                    nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                    return Some(nodes);
                }
                let c = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--box-shadow-color", "--color"],
                )?;
                Some(vec![
                    at_root_properties(SHADOW_RING_PROPS),
                    AstNode::decl(
                        "--tw-shadow-color",
                        with_alpha(&c, "var(--tw-shadow-alpha)"),
                    ),
                ])
            }
        }
    });

    reg.functional("inset-shadow", |theme, arg| {
        let alpha = shadow_alpha_modifier(arg.modifier);
        let Some(val) = arg.value.as_ref() else {
            let raw = theme.get_var("--inset-shadow")?;
            if arg.modifier.is_some() && alpha.is_none() {
                return None;
            }
            let mut nodes = vec![at_root_properties(SHADOW_RING_PROPS)];
            if let Some(ref a) = alpha {
                nodes.push(AstNode::decl("--tw-inset-shadow-alpha", a.clone()));
            }
            nodes.extend(emit_shadow_decls(
                "--tw-inset-shadow",
                raw,
                alpha.as_deref(),
                "--tw-inset-shadow-color",
                "",
            ));
            nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
            return Some(nodes);
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color"]));
                if dt == Some("color") {
                    let c = apply_color_modifier(theme, value, arg.modifier)?;
                    return Some(vec![
                        at_root_properties(SHADOW_RING_PROPS),
                        AstNode::decl(
                            "--tw-inset-shadow-color",
                            with_alpha(&c, "var(--tw-inset-shadow-alpha)"),
                        ),
                    ]);
                }
                if arg.modifier.is_some() && alpha.is_none() {
                    return None;
                }
                let mut nodes = vec![at_root_properties(SHADOW_RING_PROPS)];
                if let Some(ref a) = alpha {
                    nodes.push(AstNode::decl("--tw-inset-shadow-alpha", a.clone()));
                }
                // 仅任意值按上游 `ye(..., "inset")` 逐层前置 `inset `；裸与命名主题值均不前置。
                nodes.extend(emit_shadow_decls(
                    "--tw-inset-shadow",
                    value,
                    alpha.as_deref(),
                    "--tw-inset-shadow-color",
                    "inset",
                ));
                nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                Some(nodes)
            }
            FunctionalValue::Named { value, .. } => {
                match value.as_str() {
                    "none" => {
                        return arg.modifier.is_none().then(|| {
                            vec![
                                at_root_properties(SHADOW_RING_PROPS),
                                AstNode::decl("--tw-inset-shadow", format!("inset {ZERO_SHADOW}")),
                                AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                            ]
                        });
                    }
                    "inherit" => {
                        return arg.modifier.is_none().then(|| {
                            vec![
                                at_root_properties(SHADOW_RING_PROPS),
                                AstNode::decl("--tw-inset-shadow-color", "inherit"),
                            ]
                        });
                    }
                    _ => {}
                }
                let key = format!("--inset-shadow-{value}");
                if let Some(raw) = theme.get_first(&[&key]) {
                    if arg.modifier.is_some() && alpha.is_none() {
                        return None;
                    }
                    let mut nodes = vec![at_root_properties(SHADOW_RING_PROPS)];
                    if let Some(ref a) = alpha {
                        nodes.push(AstNode::decl("--tw-inset-shadow-alpha", a.clone()));
                    }
                    nodes.extend(emit_shadow_decls(
                        "--tw-inset-shadow",
                        raw,
                        alpha.as_deref(),
                        "--tw-inset-shadow-color",
                        "",
                    ));
                    nodes.push(AstNode::decl("box-shadow", BOX_SHADOW_VALUE));
                    return Some(nodes);
                }
                let c = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--box-shadow-color", "--color"],
                )?;
                Some(vec![
                    at_root_properties(SHADOW_RING_PROPS),
                    AstNode::decl(
                        "--tw-inset-shadow-color",
                        with_alpha(&c, "var(--tw-inset-shadow-alpha)"),
                    ),
                ])
            }
        }
    });

    reg.functional("text-shadow", |theme, arg| {
        let ts_props = &["--tw-text-shadow-color", "--tw-text-shadow-alpha"];
        let alpha = shadow_alpha_modifier(arg.modifier);
        let Some(val) = arg.value.as_ref() else {
            let raw = theme.get_var("--text-shadow")?;
            if arg.modifier.is_some() && alpha.is_none() {
                return None;
            }
            let mut nodes = vec![at_root_properties(ts_props)];
            if let Some(ref a) = alpha {
                nodes.push(AstNode::decl("--tw-text-shadow-alpha", a.clone()));
            }
            nodes.extend(emit_shadow_decls(
                "text-shadow",
                raw,
                alpha.as_deref(),
                "--tw-text-shadow-color",
                "",
            ));
            return Some(nodes);
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color"]));
                if dt == Some("color") {
                    let c = apply_color_modifier(theme, value, arg.modifier)?;
                    return Some(vec![
                        at_root_properties(ts_props),
                        AstNode::decl(
                            "--tw-text-shadow-color",
                            with_alpha(&c, "var(--tw-text-shadow-alpha)"),
                        ),
                    ]);
                }
                if arg.modifier.is_some() && alpha.is_none() {
                    return None;
                }
                let mut nodes = vec![at_root_properties(ts_props)];
                if let Some(ref a) = alpha {
                    nodes.push(AstNode::decl("--tw-text-shadow-alpha", a.clone()));
                }
                nodes.extend(emit_shadow_decls(
                    "text-shadow",
                    value,
                    alpha.as_deref(),
                    "--tw-text-shadow-color",
                    "",
                ));
                Some(nodes)
            }
            FunctionalValue::Named { value, .. } => {
                match value.as_str() {
                    "none" => {
                        return arg.modifier.is_none().then(|| {
                            vec![
                                at_root_properties(ts_props),
                                AstNode::decl("text-shadow", "none"),
                            ]
                        });
                    }
                    "inherit" => {
                        return arg.modifier.is_none().then(|| {
                            vec![
                                at_root_properties(ts_props),
                                AstNode::decl("--tw-text-shadow-color", "inherit"),
                            ]
                        });
                    }
                    _ => {}
                }
                let key = format!("--text-shadow-{value}");
                if let Some(raw) = theme.get_first(&[&key]) {
                    if arg.modifier.is_some() && alpha.is_none() {
                        return None;
                    }
                    let mut nodes = vec![at_root_properties(ts_props)];
                    if let Some(ref a) = alpha {
                        nodes.push(AstNode::decl("--tw-text-shadow-alpha", a.clone()));
                    }
                    nodes.extend(emit_shadow_decls(
                        "text-shadow",
                        raw,
                        alpha.as_deref(),
                        "--tw-text-shadow-color",
                        "",
                    ));
                    return Some(nodes);
                }
                let c = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--text-shadow-color", "--color"],
                )?;
                Some(vec![
                    at_root_properties(ts_props),
                    AstNode::decl(
                        "--tw-text-shadow-color",
                        with_alpha(&c, "var(--tw-text-shadow-alpha)"),
                    ),
                ])
            }
        }
    });

    reg.functional("drop-shadow", |theme, arg| {
        let alpha = shadow_alpha_modifier(arg.modifier);
        let Some(val) = arg.value.as_ref() else {
            let raw = theme.get_var("--drop-shadow")?;
            let resolved = theme.resolve_bare(&["--drop-shadow"])?;
            if arg.modifier.is_some() && alpha.is_none() {
                return None;
            }
            let mut nodes = vec![at_root_properties(FILTER_PROPS)];
            if let Some(ref a) = alpha {
                nodes.push(AstNode::decl("--tw-drop-shadow-alpha", a.clone()));
            }
            nodes.extend(emit_drop_shadow_size(
                "--tw-drop-shadow-size",
                raw,
                alpha.as_deref(),
            ));
            let wrapped = split_top_level(&resolved, ',')
                .into_iter()
                .map(|part| format!("drop-shadow({part})"))
                .collect::<Vec<_>>()
                .join(" ");
            nodes.push(AstNode::decl("--tw-drop-shadow", wrapped));
            nodes.push(AstNode::decl("filter", FILTER_VALUE));
            return Some(nodes);
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color"]));
                if dt == Some("color") {
                    let c = apply_color_modifier(theme, value, arg.modifier)?;
                    return Some(vec![
                        at_root_properties(FILTER_PROPS),
                        AstNode::decl(
                            "--tw-drop-shadow-color",
                            with_alpha(&c, "var(--tw-drop-shadow-alpha)"),
                        ),
                        AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                    ]);
                }
                if arg.modifier.is_some() && alpha.is_none() {
                    return None;
                }
                let mut nodes = vec![at_root_properties(FILTER_PROPS)];
                if let Some(ref a) = alpha {
                    nodes.push(AstNode::decl("--tw-drop-shadow-alpha", a.clone()));
                }
                nodes.extend(emit_drop_shadow_size(
                    "--tw-drop-shadow-size",
                    value,
                    alpha.as_deref(),
                ));
                nodes.push(AstNode::decl(
                    "--tw-drop-shadow",
                    "var(--tw-drop-shadow-size)",
                ));
                nodes.push(AstNode::decl("filter", FILTER_VALUE));
                Some(nodes)
            }
            FunctionalValue::Named { value, .. } => {
                let key = format!("--drop-shadow-{value}");
                if let (Some(raw), Some(resolved)) = (
                    theme.get_first(&[&key]),
                    theme.resolve_prefix("--drop-shadow", value),
                ) {
                    if arg.modifier.is_some() && alpha.is_none() {
                        return None;
                    }
                    let mut nodes = vec![at_root_properties(FILTER_PROPS)];
                    if let Some(ref a) = alpha {
                        nodes.push(AstNode::decl("--tw-drop-shadow-alpha", a.clone()));
                    }
                    nodes.extend(emit_drop_shadow_size(
                        "--tw-drop-shadow-size",
                        raw,
                        alpha.as_deref(),
                    ));
                    let ds_val = if alpha.is_some() {
                        "var(--tw-drop-shadow-size)".to_owned()
                    } else {
                        split_top_level(&resolved, ',')
                            .into_iter()
                            .map(|part| format!("drop-shadow({part})"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    nodes.push(AstNode::decl("--tw-drop-shadow", ds_val));
                    nodes.push(AstNode::decl("filter", FILTER_VALUE));
                    return Some(nodes);
                }
                let c = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--drop-shadow-color", "--color"],
                )?;
                let color_decl = if c == "inherit" {
                    "inherit".to_owned()
                } else {
                    with_alpha(&c, "var(--tw-drop-shadow-alpha)")
                };
                Some(vec![
                    at_root_properties(FILTER_PROPS),
                    AstNode::decl("--tw-drop-shadow-color", color_decl),
                    AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                ])
            }
        }
    });
}
