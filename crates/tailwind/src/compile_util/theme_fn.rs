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

const MAX_VAR_FALLBACK_DEPTH: usize = 64;

/// 对应 Tailwind 4.3.5 `substituteFallback`：仅向配对完整的 `var()`/`theme()`/`--theme()` 调用注入回退值，
/// 不破坏多段复合值（如 `var(--a) calc(1px + 2px)`）；超出递归深度上限返回 `None` 避免栈溢出。
pub(super) fn inject_var_fallbacks(input: &str, fallback: &str) -> Option<String> {
    inject_var_fallbacks_depth(input, fallback, 0)
}

fn inject_var_fallbacks_depth(input: &str, fallback: &str, depth: usize) -> Option<String> {
    if depth > MAX_VAR_FALLBACK_DEPTH {
        return None;
    }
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
                    let mut head_parts = Vec::with_capacity(parts.len() - 1);
                    for p in &parts[..parts.len() - 1] {
                        head_parts.push(inject_var_fallbacks_depth(p, fallback, depth + 1)?);
                    }
                    format!("{}, {fallback}", head_parts.join(","))
                } else {
                    let mut all_parts = Vec::with_capacity(parts.len());
                    for p in &parts {
                        all_parts.push(inject_var_fallbacks_depth(p, fallback, depth + 1)?);
                    }
                    all_parts.join(",")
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
    Some(out)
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
                inject_var_fallbacks(&val, &fb)
            } else {
                Some(val)
            }
        }
    }
}

fn unquote_theme_path(raw: &str) -> String {
    // 仅当首尾为配对 ASCII 引号时才去引号，避免对尾随多字节 UTF-8 字符执行非法字节切片。
    let Some((q, inner)) = raw
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .map(|s| ('\'', s))
        .or_else(|| {
            raw.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .map(|s| ('"', s))
        })
    else {
        return raw.to_owned();
    };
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
    out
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
