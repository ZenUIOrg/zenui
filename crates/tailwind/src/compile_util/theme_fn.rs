//! Tailwind CSS 4.3.5 主题函数（`--spacing()`、`--alpha()`、`--theme()`、`theme()`）展开器。
//!
//! 在工具类 AST 生成与变体 at-rule 前奏归一化之后、能力校验之前展开任意值、自定义属性、
//! 透明度修饰符与条件 at-rule 前奏中的 Tailwind 编译期函数，确保 `text-[--spacing(4)]`、
//! `bg-[--alpha(var(--c)/50%)]`、`[color:--theme(--color-red-500)]`、`w-[theme(width.4)]` 与
//! `[@media(width>=--theme(--breakpoint-md))]:p-4` 产出标准 CSS 表达式，并在参数缺失或
//! 主题项不存在且无回退时返回 `None`（与上游编译失败一致）。

use crate::candidate::split_top_level;
use crate::order::AstNode;

use super::legacy_theme::resolve_legacy_dot_path;
use super::{ThemeLookup, scale_decimal_to_percent};

const MAX_THEME_FN_PASSES: usize = 32;

pub(super) fn contains_theme_function(s: &str) -> bool {
    s.contains("--spacing(")
        || s.contains("--alpha(")
        || s.contains("--theme(")
        || s.contains("theme(")
}

/// 展开整棵工具 AST 中所有声明值与条件 at-rule 前奏里的 Tailwind 主题函数。
///
/// 若任一函数调用参数非法或解析失败且无回退值，返回 `None`。
pub(super) fn expand_theme_functions_in_ast(
    theme: &ThemeLookup,
    nodes: &mut [AstNode],
) -> Option<()> {
    for node in nodes {
        match node {
            AstNode::Declaration {
                value: Some(val), ..
            } => {
                if contains_theme_function(val) {
                    *val = expand_theme_functions(theme, val, false)?;
                }
            }
            AstNode::Declaration { value: None, .. } => {}
            AstNode::Rule { nodes, .. } | AstNode::AtRoot { nodes } => {
                expand_theme_functions_in_ast(theme, nodes)?;
            }
            AstNode::AtRule {
                name,
                params,
                nodes,
            } => {
                if matches!(
                    name.as_str(),
                    "@media" | "@custom-media" | "@container" | "@supports"
                ) && contains_theme_function(params)
                {
                    *params = expand_theme_functions(theme, params, true)?;
                }
                expand_theme_functions_in_ast(theme, nodes)?;
            }
        }
    }
    Some(())
}

/// 在条件 at-rule（`@media`/`@custom-media`/`@container`/`@supports`）前奏上下文中展开主题函数。
///
/// 在 at-rule 前奏中，`--theme(...)` 自动等价于带 `inline` 修饰（内联字面值而非 `var()`），
/// 若主题项缺失且无回退或参数非法返回 `None`。
pub(crate) fn expand_theme_functions_in_at_rule(
    theme: &ThemeLookup,
    input: &str,
) -> Option<String> {
    if !contains_theme_function(input) {
        return Some(input.to_owned());
    }
    expand_theme_functions(theme, input, true)
}

fn expand_theme_functions(theme: &ThemeLookup, input: &str, in_at_rule: bool) -> Option<String> {
    let mut current = input.to_owned();
    for _ in 0..MAX_THEME_FN_PASSES {
        if !contains_theme_function(&current) {
            return Some(current);
        }
        let (next, changed) = expand_one_pass(theme, &current, in_at_rule)?;
        if !changed {
            return Some(next);
        }
        current = next;
    }
    (!contains_theme_function(&current)).then_some(current)
}

/// 与 Tailwind 4.3.5 值解析器词法切分表一致的非引号词边界字符。
///
/// 引号字符、`\` 转义对、`+`、`;` 等均不截断当前词，确保 `\theme(spacing.4)`、
/// `foo\ --spacing(4)`、`foo+theme(spacing.4)` 与 `""--spacing(4)` 保持字面不展开。
fn is_value_parser_separator(ch: char) -> bool {
    matches!(
        ch,
        '/' | ':' | ',' | '=' | '>' | '<' | ')' | ' ' | '\t' | '\n' | '\r'
    )
}

fn expand_one_pass(theme: &ThemeLookup, input: &str, in_at_rule: bool) -> Option<(String, bool)> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 16);
    let mut word_start = 0usize;
    let mut changed = false;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            out.push(ch);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' || ch == '"' {
            let q = ch;
            out.push(ch);
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                out.push(c);
                if c == '\\' && i + 1 < chars.len() {
                    i += 1;
                    out.push(chars[i]);
                } else if c == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            out.push('/');
            out.push('*');
            i += 2;
            while i < chars.len() {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    out.push('*');
                    out.push('/');
                    i += 2;
                    break;
                }
                out.push(chars[i]);
                i += 1;
            }
            word_start = out.len();
            continue;
        }
        if ch == '(' {
            let fn_name = &out[word_start..];
            if matches!(fn_name, "--spacing" | "--alpha" | "--theme" | "theme") {
                let name = fn_name.to_owned();
                let (inner, end_idx) = extract_paren_body(&chars, i)?;
                let replacement = eval_theme_fn(theme, &name, &inner, in_at_rule)?;
                out.truncate(word_start);
                out.push_str(&replacement);
                word_start = out.len();
                changed = true;
                i = end_idx + 1;
                continue;
            }
            out.push('(');
            word_start = out.len();
            i += 1;
            continue;
        }
        out.push(ch);
        if is_value_parser_separator(ch) {
            word_start = out.len();
        }
        i += 1;
    }
    Some((out, changed))
}

fn extract_paren_body(chars: &[char], open_idx: usize) -> Option<(String, usize)> {
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    let mut body = String::new();
    let mut i = open_idx + 1;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            body.push(ch);
            if ch == '\\' && i + 1 < chars.len() {
                i += 1;
                body.push(chars[i]);
            } else if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < chars.len() {
            body.push(ch);
            body.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            body.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            body.push('/');
            body.push('*');
            i += 2;
            while i < chars.len() {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    body.push('*');
                    body.push('/');
                    i += 2;
                    break;
                }
                body.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if ch == '(' {
            depth += 1;
            body.push(ch);
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some((body, i));
            }
            body.push(ch);
        } else {
            body.push(ch);
        }
        i += 1;
    }
    None
}

fn eval_theme_fn(
    theme: &ThemeLookup,
    name: &str,
    raw_inner: &str,
    in_at_rule: bool,
) -> Option<String> {
    let trimmed = raw_inner.trim_ascii();
    let args: Vec<&str> = split_top_level(trimmed, ',')
        .into_iter()
        .map(str::trim_ascii)
        .collect();
    match name {
        "--spacing" => eval_spacing_fn(theme, &args),
        "--alpha" => eval_alpha_fn(&args),
        "--theme" => eval_css_theme_fn(theme, &args, in_at_rule),
        "theme" => eval_legacy_theme_fn(theme, &args),
        _ => None,
    }
}

/// 对应 Tailwind 4.3.5 `--spacing(n)`：按维度正则解析，0 折为 `0px`，1 折为 `var(--spacing)`，其余为 `calc(var(--spacing) * n)`。
fn eval_spacing_fn(theme: &ThemeLookup, args: &[&str]) -> Option<String> {
    if args.len() != 1 || args[0].is_empty() {
        return None;
    }
    let spacing_ref = theme.resolve_var("--spacing")?;
    let arg = args[0];
    if let Some((num, _unit)) = parse_tailwind_dimension(arg) {
        if num == 0.0 {
            return Some("0px".to_owned());
        }
        if num == 1.0 {
            return Some(spacing_ref);
        }
    }
    Some(format!("calc({spacing_ref} * {arg})"))
}

/// 对应 Tailwind 4.3.5 `dimensions` 正则 `/^(?<value>[-+]?(?:\d*\.)?\d+)(?<unit>[a-z]+|%)?$/i`。
///
/// 不接受科学计数法（`1e0`、`0e5`）或字母与 `%` 混排（`0px%`、`0%%`），确保 `--spacing()` 与 `space-x/y` 零折叠与上游逐字符对齐。
pub(super) fn parse_tailwind_dimension(s: &str) -> Option<(f64, Option<&str>)> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let has_int = i > int_start;
    let mut has_frac = false;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        has_frac = i > frac_start;
        if !has_frac {
            return None;
        }
    }
    if !has_int && !has_frac {
        return None;
    }
    let num_end = i;
    let rest = &s[num_end..];
    let unit = if rest.is_empty() {
        None
    } else if rest == "%" || rest.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(rest)
    } else {
        return None;
    };
    let num = s[..num_end].parse::<f64>().ok()?;
    num.is_finite().then_some((num, unit))
}

/// 对应 Tailwind 4.3.5 `--alpha(color / opacity)` 与内部 `withAlpha(color, alpha)`。
fn eval_alpha_fn(args: &[&str]) -> Option<String> {
    if args.len() != 1 || args[0].is_empty() {
        return None;
    }
    let parts = split_top_level(args[0], '/');
    if parts.len() < 2 {
        return None;
    }
    let color = parts[0].trim_ascii();
    let alpha = parts[1].trim_ascii();
    if color.is_empty() || alpha.is_empty() {
        return None;
    }
    Some(format_alpha_mix(color, alpha))
}

pub(super) fn format_alpha_mix(color: &str, alpha: &str) -> String {
    let pct = if !alpha.ends_with('%')
        && let Ok(num) = alpha.parse::<f64>()
        && num.is_finite()
    {
        match scale_decimal_to_percent(alpha, num) {
            Some(scaled) if num < 0.0 && !scaled.starts_with('-') => format!("-{scaled}"),
            Some(scaled) => scaled,
            None => alpha.to_owned(),
        }
    } else {
        alpha.to_owned()
    };
    if pct == "100%" {
        color.to_owned()
    } else {
        format!("color-mix(in oklab, {color} {pct}, transparent)")
    }
}

fn resolve_theme_expr(theme: &ThemeLookup, expr: &str, force_inline: bool) -> Option<String> {
    let (var_name, opt_alpha) = match expr.rfind('/') {
        Some(idx) => (expr[..idx].trim_ascii(), Some(expr[idx + 1..].trim_ascii())),
        None => (expr, None),
    };
    let resolved = if force_inline {
        theme.get_var(var_name).map(str::to_owned)?
    } else {
        theme.resolve_var(var_name)?
    };
    if resolved.is_empty() {
        return None;
    }
    if let Some(alpha) = opt_alpha
        && !alpha.is_empty()
    {
        Some(format_alpha_mix(&resolved, alpha))
    } else {
        Some(resolved)
    }
}

/// 对应 Tailwind 4.3.5 `substituteFallback`：仅向配对完整的 `var()`/`theme()`/`--theme()` 调用注入回退值，
/// 不破坏多段复合值（如 `var(--a) calc(1px + 2px)`）。
fn inject_var_fallbacks(input: &str, fallback: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + fallback.len() + 4);
    let mut word_start = 0usize;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            out.push(ch);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' || ch == '"' {
            let q = ch;
            out.push(ch);
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                out.push(c);
                if c == '\\' && i + 1 < chars.len() {
                    i += 1;
                    out.push(chars[i]);
                } else if c == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            out.push('/');
            out.push('*');
            i += 2;
            while i < chars.len() {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    out.push('*');
                    out.push('/');
                    i += 2;
                    break;
                }
                out.push(chars[i]);
                i += 1;
            }
            word_start = out.len();
            continue;
        }
        if ch == '(' {
            let fn_name = &out[word_start..];
            if matches!(fn_name, "var" | "theme" | "--theme")
                && let Some((inner, end_idx)) = extract_paren_body(&chars, i)
            {
                let parts = split_top_level(&inner, ',');
                let rewritten = if parts.len() == 1 {
                    format!("{inner}, {fallback}")
                } else if parts.last().map(|p| p.trim_ascii()) == Some("initial") {
                    let head = parts[..parts.len() - 1]
                        .iter()
                        .map(|p| inject_var_fallbacks(p, fallback))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!("{head}, {fallback}")
                } else {
                    parts
                        .iter()
                        .map(|p| inject_var_fallbacks(p, fallback))
                        .collect::<Vec<_>>()
                        .join(",")
                };
                out.push('(');
                out.push_str(&rewritten);
                out.push(')');
                word_start = out.len();
                i = end_idx + 1;
                continue;
            }
            out.push('(');
            word_start = out.len();
            i += 1;
            continue;
        }
        out.push(ch);
        if is_value_parser_separator(ch) {
            word_start = out.len();
        }
        i += 1;
    }
    out
}

/// 对应 Tailwind 4.3.5 `--theme(--var[/alpha] [inline][, fallback...])`。
fn eval_css_theme_fn(theme: &ThemeLookup, args: &[&str], in_at_rule: bool) -> Option<String> {
    let first = *args.first()?;
    if !first.starts_with("--") {
        return None;
    }
    let mut force_inline = in_at_rule;
    let target = if let Some(stripped) = first.strip_suffix(" inline") {
        force_inline = true;
        stripped
    } else {
        first
    };
    let resolved = resolve_theme_expr(theme, target, force_inline);
    let fallback = (args.len() > 1).then(|| args[1..].join(", "));
    match (resolved, fallback) {
        (None, Some(fb)) => Some(fb),
        (None, None) => None,
        (Some(val), None) => Some(val),
        (Some(val), Some(fb)) => {
            if fb == "initial" {
                Some(val)
            } else if val == "initial" {
                Some(fb)
            } else if val.starts_with("var(")
                || val.starts_with("theme(")
                || val.starts_with("--theme(")
            {
                Some(inject_var_fallbacks(&val, &fb))
            } else {
                Some(val)
            }
        }
    }
}

fn unquote_theme_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'\'' | b'"') {
        let q = bytes[0] as char;
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(&next) = chars.peek()
                && (next == q || next == '\\')
            {
                out.push(next);
                chars.next();
                continue;
            }
            out.push(c);
        }
        return out;
    }
    raw.to_owned()
}

/// 对应 Tailwind 4.3.5 `theme(path[/alpha][, fallback...])`（始终内联展开主题字面值）。
fn eval_legacy_theme_fn(theme: &ThemeLookup, args: &[&str]) -> Option<String> {
    let first = *args.first()?;
    if first.is_empty() {
        return None;
    }
    let path = unquote_theme_path(first);
    let resolved = if path.starts_with("--") {
        resolve_theme_expr(theme, &path, true)
    } else {
        resolve_legacy_dot_path(theme, &path)
    }
    .filter(|v| !v.is_empty());
    if let Some(val) = resolved {
        Some(val)
    } else if args.len() > 1 {
        Some(args[1..].join(", "))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use zenui_style::cascade::CapabilityMatrix;

    use crate::order::{AstNode, Variant};
    use crate::utility::DesignSystem;

    use super::inject_var_fallbacks;

    fn find_decl<'a>(nodes: &'a [AstNode], prop: &str) -> Option<&'a str> {
        for n in nodes {
            match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == prop => return Some(v.as_str()),
                AstNode::Rule { nodes, .. }
                | AstNode::AtRule { nodes, .. }
                | AstNode::AtRoot { nodes } => {
                    if let Some(found) = find_decl(nodes, prop) {
                        return Some(found);
                    }
                }
                AstNode::Declaration { .. } => {}
            }
        }
        None
    }

    fn compiled_decl(ds: &mut DesignSystem, raw: &str, prop: &str) -> String {
        let c = ds
            .compile_candidate(raw)
            .unwrap_or_else(|| panic!("expected `{raw}` to compile"));
        find_decl(&c.nodes, prop)
            .unwrap_or_else(|| panic!("expected `{prop}` declaration in `{raw}`: {:?}", c.nodes))
            .to_owned()
    }

    #[test]
    fn expands_theme_functions_in_variant_at_rules_and_arbitrary_opacity_modifiers() {
        let mut ds = DesignSystem::new();

        // 1. 变体条件 at-rule 前奏中的 `--theme()` / `theme()` / `--spacing()` 展开与 CURRENT 校验。
        let media = ds
            .compile_checked(
                "[@media(width>=--theme(--breakpoint-md))]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("arbitrary @media with --theme should compile");
        assert!(matches!(
            &media.candidate.variants[0],
            Variant::Arbitrary { selector, relative: false } if selector == "@media(width>=48rem)"
        ));

        let media_legacy = ds
            .compile_checked(
                "[@media(width>=theme(screens.md))]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("arbitrary @media with legacy theme() should compile");
        assert!(matches!(
            &media_legacy.candidate.variants[0],
            Variant::Arbitrary { selector, relative: false } if selector == "@media(width>=48rem)"
        ));

        let min_v = ds
            .compile_checked(
                "min-[--theme(--breakpoint-md)]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("min-[--theme(...)] should compile and pass CURRENT");
        assert!(matches!(
            &min_v.candidate.variants[0],
            Variant::Functional { root, value: Some(v), .. } if root == "min" && v.value == "48rem"
        ));

        let container_v = ds
            .compile_checked("@[--theme(--container-sm)]:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .expect("@[--theme(...)] should compile and pass CURRENT");
        assert!(matches!(
            &container_v.candidate.variants[0],
            Variant::Functional { root, value: Some(v), .. } if root == "@" && v.value == "24rem"
        ));

        let sup_color = ds
            .compile_checked(
                "supports-[color:--theme(--color-red-500)]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("supports-[color:--theme(...)] should pass CURRENT");
        assert!(sup_color.supports_active(CapabilityMatrix::CURRENT));
        assert!(!sup_color.nodes.is_empty());

        let sup_spacing = ds
            .compile_checked(
                "supports-[width:--spacing(4)]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("supports-[width:--spacing(4)] should pass CURRENT");
        assert!(sup_spacing.supports_active(CapabilityMatrix::CURRENT));
        assert!(!sup_spacing.nodes.is_empty());

        let arb_sup = ds
            .compile_checked(
                "[@supports(color:--theme(--color-red-500))]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("[@supports(...)] with --theme should pass CURRENT");
        assert!(arb_sup.supports_active(CapabilityMatrix::CURRENT));

        let not_sup = ds
            .compile_checked(
                "not-supports-[color:--theme(--color-red-500)]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("not-supports-[color:--theme(...)] should prune cleanly");
        assert!(!not_sup.supports_active(CapabilityMatrix::CURRENT));
        assert!(not_sup.nodes.is_empty());

        // 缺失主题项在变体 at-rule 中必须使候选编译为 `None`。
        for missing in [
            "[@media(width>=--theme(--missing))]:p-4",
            "[@supports(color:--theme(--missing))]:p-4",
            "min-[--theme(--missing)]:p-4",
            "@[--theme(--missing)]:p-4",
            "supports-[color:--theme(--missing)]:p-4",
            "not-supports-[color:--theme(--missing)]:p-4",
            "not-[@media(width>=--theme(--missing))]:p-4",
        ] {
            assert!(
                ds.compile_candidate(missing).is_none(),
                "`{missing}` must fail compilation"
            );
            assert!(
                ds.compile_checked(missing, CapabilityMatrix::CURRENT)
                    .unwrap()
                    .is_none(),
                "`{missing}` must return Ok(None)"
            );
        }

        // 非 at-rule 任意选择器不展开主题函数，也不因 `--missing` 失败。
        let non_at = ds
            .compile_candidate("[&[data-x=--theme(--missing)]]:p-4")
            .expect("non-at-rule arbitrary selector must stay literal");
        assert!(matches!(
            &non_at.candidate.variants[0],
            Variant::Arbitrary { selector, .. } if selector == "&[data-x=--theme(--missing)]"
        ));

        // 变体排序保留原始变体身份，不受展开值干扰；缺失主题候选排位为 None。
        let order = ds.get_class_order(&[
            "min-[--theme(--breakpoint-md)]:p-4",
            "min-[40rem]:p-4",
            "min-[60rem]:p-4",
            "min-[--theme(--missing)]:p-4",
        ]);
        assert_eq!(order[0].1, Some(0));
        assert_eq!(order[1].1, Some(1));
        assert_eq!(order[2].1, Some(2));
        assert_eq!(order[3].1, None);

        // 2. 颜色任意透明度 `/[...]` 中的主题函数展开。
        assert!(
            ds.compile_candidate("bg-red-500/[--theme(--missing)]")
                .is_none()
        );
        assert_eq!(
            compiled_decl(
                &mut ds,
                "bg-red-500/[--theme(--missing,50%)]",
                "background-color"
            ),
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)"
        );
        assert!(
            ds.compile_checked(
                "bg-red-500/[--theme(--missing,50%)]",
                CapabilityMatrix::CURRENT
            )
            .unwrap()
            .is_some()
        );
        // `theme(opacity.50)` 展开为无单位 `0.5`，与上游 `compile_candidate` 一致，但 CURRENT 拒绝非法 `color-mix()` 百分比。
        assert_eq!(
            compiled_decl(
                &mut ds,
                "bg-red-500/[theme(opacity.50)]",
                "background-color"
            ),
            "color-mix(in oklab, var(--color-red-500) 0.5, transparent)"
        );
        assert!(
            ds.compile_checked("bg-red-500/[theme(opacity.50)]", CapabilityMatrix::CURRENT)
                .is_err()
        );

        let mut custom_opacity = DesignSystem::with_theme_overrides(&[("--opacity-half", "50%")]);
        assert_eq!(
            compiled_decl(
                &mut custom_opacity,
                "bg-red-500/[--theme(--opacity-half)]",
                "background-color"
            ),
            "color-mix(in oklab, var(--color-red-500) var(--opacity-half), transparent)"
        );
        assert_eq!(
            compiled_decl(
                &mut custom_opacity,
                "bg-red-500/[theme(--opacity-half)]",
                "background-color"
            ),
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)"
        );
        assert!(
            custom_opacity
                .compile_checked(
                    "bg-red-500/[theme(--opacity-half)]",
                    CapabilityMatrix::CURRENT
                )
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn aligns_spacing_dimension_theme_inline_escapes_and_var_fallback_injection() {
        let mut ds = DesignSystem::new();

        // `--spacing()` 严格对齐无科学计数法、无字母+%混排正则。
        for (raw, expected) in [
            ("w-[--spacing(1e0)]", "calc(var(--spacing) * 1e0)"),
            ("w-[--spacing(0e5)]", "calc(var(--spacing) * 0e5)"),
            ("w-[--spacing(0px%)]", "calc(var(--spacing) * 0px%)"),
            ("w-[--spacing(0%%)]", "calc(var(--spacing) * 0%%)"),
            ("w-[--spacing(1px%)]", "calc(var(--spacing) * 1px%)"),
            ("w-[--spacing(0px)]", "0px"),
            ("w-[--spacing(1)]", "var(--spacing)"),
        ] {
            assert_eq!(compiled_decl(&mut ds, raw, "width"), expected, "{raw}");
        }

        // `--theme(... inline)` 不吞掉多余空白。
        assert!(
            ds.compile_candidate("w-[--theme(--spacing__inline)]")
                .is_none()
        );
        assert_eq!(
            compiled_decl(&mut ds, "w-[--theme(--spacing_inline)]", "width"),
            "0.25rem"
        );

        // 转义、引号与非分隔符（如 `+`）不截断函数词边界。
        for (raw, expected) in [
            (r"w-[\theme(spacing.4)]", r"\theme(spacing.4)"),
            (r"w-[foo\_--spacing(4)]", "foo_--spacing(4)"),
            ("w-[foo+theme(spacing.4)]", "foo+theme(spacing.4)"),
            ("w-[1px+--spacing(4)]", "1px+--spacing(4)"),
            (r#"w-[""--spacing(4)]"#, r#"""--spacing(4)"#),
        ] {
            assert_eq!(compiled_decl(&mut ds, raw, "width"), expected, "{raw}");
        }

        // 多段值中的 `var(...)` 回退注入不破坏后续 `calc(...)`。
        assert_eq!(
            inject_var_fallbacks("var(--a) calc(1px + 2px)", "4px"),
            "var(--a, 4px) calc(1px + 2px)"
        );
        assert_eq!(
            inject_var_fallbacks("var(--a, initial) calc(1px + 2px)", "4px"),
            "var(--a, 4px) calc(1px + 2px)"
        );
    }

    #[test]
    fn matches_tailwind_v4_legacy_theme_compat_table_and_override_precedence() {
        let mut ds = DesignSystem::new();

        // 点/方括号路径切片：允许 `spacing[0.5]`，拒绝 `spacing.0.5`/`spacing.1.5` 并触发回退。
        for (raw, prop, expected) in [
            ("w-[theme(spacing[0.5])]", "width", "0.125rem"),
            ("w-[theme(spacing[1.5])]", "width", "0.375rem"),
            ("w-[theme(spacing[4])]", "width", "1rem"),
            ("w-[theme(spacing.1.5,7px)]", "width", "7px"),
            (
                "w-[theme(colors.red[500])]",
                "width",
                "oklch(63.7% 0.237 25.331)",
            ),
            ("w-[theme(width.4)]", "width", "1rem"),
            ("p-[theme(padding.4)]", "padding", "1rem"),
            ("opacity-[theme(opacity.50)]", "opacity", "0.5"),
            ("z-[theme(zIndex.10)]", "z-index", "10"),
            ("[border-width:theme(borderWidth.2)]", "border-width", "2px"),
            ("[border-width:theme(borderWidth)]", "border-width", "1px"),
            ("[max-width:theme(maxWidth.2xl)]", "max-width", "42rem"),
            ("[max-width:theme(maxWidth.prose)]", "max-width", "65ch"),
            (
                "[transition-duration:theme(transitionDuration.150)]",
                "transition-duration",
                "150ms",
            ),
            (
                "[transition-duration:theme(transitionDuration.DEFAULT)]",
                "transition-duration",
                "150ms",
            ),
            (
                "[border-color:theme(ringColor.blue.500)]",
                "border-color",
                "oklch(62.3% 0.214 259.815)",
            ),
            (
                "[border-color:theme(borderColor.DEFAULT)]",
                "border-color",
                "currentcolor",
            ),
            ("[line-height:theme(lineHeight.none)]", "line-height", "1"),
            (
                "[line-height:theme(lineHeight.tight)]",
                "line-height",
                "1.25",
            ),
            ("[flex:theme(flex.1)]", "flex", "1 1 0%"),
            (
                "[grid-template-columns:theme(gridTemplateColumns.4)]",
                "grid-template-columns",
                "repeat(4, minmax(0, 1fr))",
            ),
            (
                "w-[theme(fontSize.sm.1.lineHeight)]",
                "width",
                "calc(1.25 / 0.875)",
            ),
            ("w-[theme(containers.sm)]", "width", "24rem"),
            ("w-[theme(blur.none,1px)]", "width", "1px"),
            ("w-[theme(backdropBlur.sm)]", "width", "8px"),
            ("blur-[theme(blur.sm)]", "--tw-blur", "blur(4px)"),
            (
                "[box-shadow:theme(dropShadow.md)]",
                "box-shadow",
                "0 4px 3px rgb(0 0 0 / 0.07)",
            ),
            (
                "drop-shadow-[theme(dropShadow.md)]",
                "--tw-drop-shadow-size",
                "drop-shadow(0 4px 3px rgb(0 0 0 / 0.07))",
            ),
            (
                "w-[theme(dropShadow.md[1])]",
                "width",
                "0 2px 2px rgb(0 0 0 / 0.06)",
            ),
        ] {
            assert_eq!(compiled_decl(&mut ds, raw, prop), expected, "{raw}");
        }

        for rejected in [
            "w-[theme(spacing.0.5)]",
            "w-[theme(spacing.1.5)]",
            "w-[theme(spacing.2.5)]",
            "w-[theme(spacing.13)]",
            "w-[theme(colors.transparent)]",
            "w-[theme(colors.current)]",
            "w-[theme(colors.inherit)]",
            "w-[theme(container.sm)]",
            "w-[theme(blur.none)]",
        ] {
            assert!(
                ds.compile_candidate(rejected).is_none(),
                "`{rejected}` must not resolve"
            );
        }

        // 用户显式 `@theme` 覆写优先于遗留默认兼容表，且 `--spacing-px` 优先于内置 `1px`。
        let mut custom = DesignSystem::with_theme_overrides(&[
            ("--blur-sm", "9px"),
            ("--drop-shadow-md", "0 9px 9px black"),
            ("--spacing-4", "99px"),
            ("--spacing-px", "2px"),
        ]);
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(blur.sm)]", "width"),
            "9px"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(dropShadow.md)]", "width"),
            "0 9px 9px black"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(spacing.4)]", "width"),
            "99px"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(width.4)]", "width"),
            "99px"
        );
        assert_eq!(
            compiled_decl(&mut custom, "p-px", "padding"),
            "var(--spacing-px)"
        );
    }

    #[test]
    fn matches_tailwind_v4_space_x_and_space_y_zero_folding() {
        let mut ds = DesignSystem::new();
        assert_eq!(
            compiled_decl(&mut ds, "space-x-[0%]", "margin-inline-start"),
            "calc(0% * var(--tw-space-x-reverse))"
        );
        assert_eq!(
            compiled_decl(&mut ds, "space-y-[0%]", "margin-block-start"),
            "calc(0% * var(--tw-space-y-reverse))"
        );
        assert_eq!(
            compiled_decl(&mut ds, "-space-x-[0px]", "margin-inline-start"),
            "calc(calc(0px * -1) * var(--tw-space-x-reverse))"
        );
        assert_eq!(
            compiled_decl(&mut ds, "-space-y-[0]", "margin-block-start"),
            "calc(calc(0 * -1) * var(--tw-space-y-reverse))"
        );
        assert_eq!(
            compiled_decl(&mut ds, "space-x-[--spacing(0)]", "margin-inline-start"),
            "0"
        );
        assert_eq!(
            compiled_decl(&mut ds, "space-x-[--spacing(-0)]", "margin-inline-start"),
            "0"
        );
        assert_eq!(
            compiled_decl(&mut ds, "space-x-[--spacing(0px)]", "margin-inline-start"),
            "calc(0px * var(--tw-space-x-reverse))"
        );
        for zero_raw in [
            "space-x-[0px]",
            "space-x-[-0px]",
            "space-x-[0]",
            "-space-x-0",
        ] {
            assert_eq!(
                compiled_decl(&mut ds, zero_raw, "margin-inline-start"),
                "0",
                "{zero_raw}"
            );
        }

        // 即使主题未定义 `--spacing`，`space-x-[--spacing(0)]` 也在展开前直接折为 `0`。
        let mut empty_theme = DesignSystem::with_theme(&[]);
        assert_eq!(
            compiled_decl(
                &mut empty_theme,
                "space-x-[--spacing(0)]",
                "margin-inline-start"
            ),
            "0"
        );
    }

    #[test]
    fn enforces_supports_pass_order_exact_at_rule_case_var_ident_sizing_px_and_legacy_shapes() {
        let mut ds = DesignSystem::new();

        // 1. `supports-[...]` 必须在主题函数展开前执行包装与运算符规范化：
        // 裸 `theme(...)`/`--spacing(...)` 命中 `/^[\w-]*\s*\(/` 而不被包成 `(prop: var(--tw))`，在 CURRENT 下应被拒。
        for invalid_supports in [
            "supports-[theme(transitionProperty.opacity)]:p-4",
            "supports-[theme(willChange.transform)]:p-4",
            "not-supports-[theme(transitionProperty.opacity)]:p-4",
            "supports-[--spacing(4)]:p-4",
        ] {
            assert!(
                ds.compile_checked(invalid_supports, CapabilityMatrix::CURRENT)
                    .is_err(),
                "`{invalid_supports}` must fail CURRENT capability check"
            );
        }

        let mut sup_custom = DesignSystem::with_theme_overrides(&[
            ("--my-prop", "display"),
            ("--my-decl", "display: flex"),
            ("--my-not", "not(display:flex)"),
            ("--my-paren-cond", "(display: grid)"),
            ("--my-a", "foo and(1)"),
        ]);
        for invalid_custom in [
            "supports-[--theme(--my-prop)]:p-4",
            "supports-[--theme(--my-decl)]:p-4",
            "supports-[--theme(--my-not)]:p-4",
        ] {
            assert!(
                sup_custom
                    .compile_checked(invalid_custom, CapabilityMatrix::CURRENT)
                    .is_err(),
                "`{invalid_custom}` must fail CURRENT capability check"
            );
        }
        let valid_paren = sup_custom
            .compile_checked(
                "supports-[--theme(--my-paren-cond)]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("parenthesized theme condition should compile");
        assert!(valid_paren.supports_active(CapabilityMatrix::CURRENT));
        let valid_and_lit = sup_custom
            .compile_checked(
                "supports-[(--x:--theme(--my-a))]:p-4",
                CapabilityMatrix::CURRENT,
            )
            .unwrap()
            .expect("theme value containing `and(` must not be mutated post-expansion");
        assert!(valid_and_lit.supports_active(CapabilityMatrix::CURRENT));

        // 2. 任意 at-rule 仅在偏移 0 精确小写匹配 `@media`/`@custom-media`/`@container`/`@supports`。
        for literal_missing in [
            "[@MEDIA(width>=--theme(--missing))]:p-4",
            "[/*x*/@media(width>=--theme(--missing))]:p-4",
        ] {
            assert!(
                ds.compile_candidate(literal_missing).is_some(),
                "`{literal_missing}` must remain unexpanded and compile"
            );
        }
        for unexpanded_err in [
            "[@MEDIA(width>=--theme(--breakpoint-md))]:p-4",
            "[@media/*x*/(width>=--theme(--breakpoint-md))]:p-4",
            r"[@\6dedia(width>=--theme(--breakpoint-md))]:p-4",
            "[_@media(width>=--theme(--breakpoint-md))]:p-4",
        ] {
            assert!(
                ds.compile_checked(unexpanded_err, CapabilityMatrix::CURRENT)
                    .is_err(),
                "`{unexpanded_err}` must not expand `--theme(...)` and must fail CURRENT"
            );
        }

        // 3. `@media` 布尔 `or` 与大写 CSS 函数经 Tailwind 端到端通过 CURRENT。
        assert!(
            ds.compile_checked(
                "[@media(width>100px)_or_(height>200px)]:flex",
                CapabilityMatrix::CURRENT
            )
            .unwrap()
            .is_some()
        );
        for upper_fn in [
            "w-[CALC(1px_+_2px)]",
            "p-[VAR(--spacing)]",
            "text-[RGB(1_2_3)]",
        ] {
            assert!(
                ds.compile_checked(upper_fn, CapabilityMatrix::CURRENT)
                    .unwrap()
                    .is_some(),
                "`{upper_fn}` must pass CURRENT with case-insensitive CSS function dispatch"
            );
        }

        // 4. `decode_arbitrary_value` 在 `var()`/`theme()` 遇到非逗号分隔符时退出 `VarIdent`。
        assert_eq!(
            compiled_decl(
                &mut ds,
                "bg-[theme(colors.red.500/_50%)]",
                "background-color"
            ),
            "color-mix(in oklab, oklch(63.7% 0.237 25.331) 50%, transparent)"
        );
        assert!(
            ds.compile_checked("bg-[theme(colors.red.500/_50%)]", CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            compiled_decl(&mut ds, "w-[var(--a_b/_c)]", "width"),
            "var(--a_b/ c)"
        );
        assert_eq!(
            compiled_decl(&mut ds, "w-[var(--a_b:c_d)]", "width"),
            "var(--a_b:c d)"
        );
        assert_eq!(
            compiled_decl(&mut ds, "w-[var(_--a_b_)]", "width"),
            "var(_--a_b_)"
        );

        // 5. 尺寸工具 `*-px` 优先尊重 `--<sizing>-px` 与 `--spacing-px`。
        let mut spacing_px = DesignSystem::with_theme_overrides(&[("--spacing-px", "2px")]);
        for (raw, prop) in [
            ("w-px", "width"),
            ("h-px", "height"),
            ("size-px", "width"),
            ("min-w-px", "min-width"),
            ("max-w-px", "max-width"),
            ("min-h-px", "min-height"),
            ("max-h-px", "max-height"),
            ("basis-px", "flex-basis"),
        ] {
            assert_eq!(
                compiled_decl(&mut spacing_px, raw, prop),
                "var(--spacing-px)",
                "{raw}"
            );
        }
        let mut axis_px = DesignSystem::with_theme_overrides(&[
            ("--width-px", "3px"),
            ("--height-px", "4px"),
            ("--spacing-px", "2px"),
        ]);
        assert_eq!(
            compiled_decl(&mut axis_px, "w-px", "width"),
            "var(--width-px)"
        );
        assert_eq!(
            compiled_decl(&mut axis_px, "h-px", "height"),
            "var(--height-px)"
        );
        assert_eq!(
            compiled_decl(&mut axis_px, "size-px", "width"),
            "var(--spacing-px)"
        );

        // 6. 遗留 `theme()` 根解析、聚合/标量 `/alpha` 形态、数组索引与空主题/空内联值行为。
        for (raw, prop, expected) in [
            ("[--x:theme(width)]", "--x", "0.25rem"),
            ("[--x:theme(width.DEFAULT)]", "--x", "0.25rem"),
            ("[--x:theme(maxWidth)]", "--x", "0.25rem"),
            ("[--x:theme(padding)]", "--x", "0.25rem"),
            ("w-[theme(fontFamily.sans[0])]", "width", "-apple-system"),
            (
                "w-[theme(fontFamily.sans[1])]",
                "width",
                "BlinkMacSystemFont",
            ),
            ("w-[theme(fontFamily.serif[0])]", "width", "ui-serif"),
            ("w-[theme(fontFamily.mono[0])]", "width", "ui-monospace"),
            // 聚合节点（对象根 / 元组 / 数组）不套用 `/alpha`
            ("w-[theme(fontSize.sm/50)]", "width", "0.875rem"),
            ("w-[theme(spacing/50)]", "width", "0.25rem"),
            ("w-[theme(width/50)]", "width", "0.25rem"),
            ("w-[theme(transitionDuration/50)]", "width", "150ms"),
            (
                "w-[theme(dropShadow/50)]",
                "width",
                "0 1px 2px rgb(0 0 0 / 0.1), 0 1px 1px rgb(0 0 0 / 0.06)",
            ),
            (
                "w-[theme(dropShadow.DEFAULT/50)]",
                "width",
                "0 1px 2px rgb(0 0 0 / 0.1)",
            ),
            (
                "w-[theme(dropShadow.md/50)]",
                "width",
                "0 4px 3px rgb(0 0 0 / 0.07)",
            ),
            ("w-[theme(blur/50)]", "width", "8px"),
            ("w-[theme(borderColor/50)]", "width", "currentcolor"),
            ("w-[theme(borderWidth/50)]", "width", "1px"),
            // 标量叶节点套用 `/alpha`
            (
                "w-[theme(fontSize.sm[0]/50)]",
                "width",
                "color-mix(in oklab, 0.875rem 5000%, transparent)",
            ),
            (
                "w-[theme(spacing.DEFAULT/50)]",
                "width",
                "color-mix(in oklab, 0.25rem 5000%, transparent)",
            ),
            (
                "w-[theme(width.DEFAULT/50)]",
                "width",
                "color-mix(in oklab, 0.25rem 5000%, transparent)",
            ),
            (
                "w-[theme(transitionDuration.DEFAULT/50)]",
                "width",
                "color-mix(in oklab, 150ms 5000%, transparent)",
            ),
            (
                "w-[theme(dropShadow.sm/50)]",
                "width",
                "color-mix(in oklab, 0 1px 1px rgb(0 0 0 / 0.05) 5000%, transparent)",
            ),
            (
                "w-[theme(dropShadow.md[0]/50)]",
                "width",
                "color-mix(in oklab, 0 4px 3px rgb(0 0 0 / 0.07) 5000%, transparent)",
            ),
            (
                "w-[theme(fontFamily.sans[0]/50)]",
                "width",
                "color-mix(in oklab, -apple-system 5000%, transparent)",
            ),
            (
                "w-[theme(blur.sm/50)]",
                "width",
                "color-mix(in oklab, 4px 5000%, transparent)",
            ),
            (
                "w-[theme(blur.DEFAULT/50)]",
                "width",
                "color-mix(in oklab, 8px 5000%, transparent)",
            ),
            (
                "w-[theme(borderColor.DEFAULT/50)]",
                "width",
                "color-mix(in oklab, currentcolor 5000%, transparent)",
            ),
            (
                "w-[theme(borderWidth.DEFAULT/50)]",
                "width",
                "color-mix(in oklab, 1px 5000%, transparent)",
            ),
        ] {
            assert_eq!(compiled_decl(&mut ds, raw, prop), expected, "{raw}");
        }
        assert!(
            !compiled_decl(&mut ds, "w-[theme(fontFamily.sans/50)]", "width")
                .starts_with("color-mix(")
        );

        // 空主题下不编造 `--default-transition-*`、`--spacing` 或两层 `--drop-shadow`。
        let mut empty = DesignSystem::with_theme(&[]);
        assert_eq!(
            compiled_decl(&mut empty, "[--x:theme(dropShadow)]", "--x"),
            "0 1px 2px rgb(0 0 0 / 0.1)"
        );
        assert_eq!(
            compiled_decl(
                &mut empty,
                "w-[theme(transitionDuration.DEFAULT,1s)]",
                "width"
            ),
            "1s"
        );
        assert_eq!(
            compiled_decl(
                &mut empty,
                "w-[theme(transitionTimingFunction.DEFAULT,linear)]",
                "width"
            ),
            "linear"
        );
        for empty_none in [
            "[--x:theme(width)]",
            "[--x:theme(width.DEFAULT)]",
            "w-[theme(transitionDuration.DEFAULT)]",
            "w-[theme(transitionTimingFunction.DEFAULT)]",
        ] {
            assert!(
                empty.compile_candidate(empty_none).is_none(),
                "{empty_none}"
            );
        }

        // 空内联 `--theme()` 视为未解析（触发回退或失败）；非内联空变量保持 `var(--x)`；子属性与覆写生效。
        let mut custom = DesignSystem::with_theme_overrides(&[
            ("--x", ""),
            ("--drop-shadow", ""),
            ("--text-sm", "1.5rem"),
            ("--text-sm--letter-spacing", "0.1em"),
            ("--text-sm--font-weight", "600"),
            ("--font-sans", "Inter"),
        ]);
        assert_eq!(
            compiled_decl(&mut custom, "[--y:--theme(--x_inline,red)]", "--y"),
            "red"
        );
        assert!(
            custom
                .compile_candidate("[--y:--theme(--x_inline)]")
                .is_none()
        );
        assert_eq!(
            compiled_decl(&mut custom, "[--y:--theme(--x/50%_inline,blue)]", "--y"),
            "blue"
        );
        assert_eq!(
            compiled_decl(&mut custom, "[--y:--theme(--x,red)]", "--y"),
            "var(--x, red)"
        );
        assert_eq!(
            compiled_decl(&mut custom, "[--y:--theme(--x)]", "--y"),
            "var(--x)"
        );
        assert!(
            custom
                .compile_candidate("[--x:theme(dropShadow)]")
                .is_none()
        );
        assert_eq!(
            compiled_decl(
                &mut custom,
                "w-[theme(fontSize.sm.1.letterSpacing)]",
                "width"
            ),
            "0.1em"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(fontSize.sm.1.fontWeight)]", "width"),
            "600"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(fontSize.sm/50)]", "width"),
            "1.5rem"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(fontFamily.sans/50)]", "width"),
            "color-mix(in oklab, Inter 5000%, transparent)"
        );
        assert_eq!(
            compiled_decl(&mut custom, "w-[theme(fontFamily.sans[0])]", "width"),
            "-apple-system"
        );
    }
}
