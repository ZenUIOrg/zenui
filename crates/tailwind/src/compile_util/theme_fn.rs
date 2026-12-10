//! Tailwind CSS 4.3.5 主题函数（`--spacing()`、`--alpha()`、`--theme()`、`theme()`）展开器。
//!
//! 在工具类 AST 生成之后、能力校验之前展开任意值、自定义属性与 at-rule 前奏中的
//! Tailwind 编译期函数，确保 `text-[--spacing(4)]`、`bg-[--alpha(var(--c)/50%)]`、
//! `[color:--theme(--color-red-500)]` 与 `w-[theme(--spacing)]` 产出标准 CSS 表达式，
//! 并在参数缺失或主题项不存在且无回退时返回 `None`（与上游编译失败一致）。

use crate::candidate::split_top_level;
use crate::order::AstNode;

use super::{ThemeLookup, is_valid_spacing_multiplier, scale_decimal_to_percent};

const MAX_THEME_FN_PASSES: usize = 32;

fn contains_theme_function(s: &str) -> bool {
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

fn is_fn_ident_char(c: char) -> bool {
    !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

fn expand_one_pass(theme: &ThemeLookup, input: &str, in_at_rule: bool) -> Option<(String, bool)> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 16);
    let mut quote: Option<char> = None;
    let mut changed = false;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            out.push(ch);
            if ch == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < chars.len() {
            out.push(ch);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            out.push(ch);
            i += 1;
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
            continue;
        }
        if ch == '(' {
            let word_start = out
                .char_indices()
                .rev()
                .find(|&(_, c)| !is_fn_ident_char(c))
                .map_or(0, |(pos, c)| pos + c.len_utf8());
            let fn_name = &out[word_start..];
            if matches!(fn_name, "--spacing" | "--alpha" | "--theme" | "theme") {
                let name = fn_name.to_owned();
                let (inner, end_idx) = extract_paren_body(&chars, i)?;
                let replacement = eval_theme_fn(theme, &name, &inner, in_at_rule)?;
                out.truncate(word_start);
                out.push_str(&replacement);
                changed = true;
                i = end_idx + 1;
                continue;
            }
        }
        out.push(ch);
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

/// 对应 Tailwind 4.3.5 `--spacing(n)`：解析前导数值，0 折为 `0px`，1 折为 `var(--spacing)`，其余为 `calc(var(--spacing) * n)`。
fn eval_spacing_fn(theme: &ThemeLookup, args: &[&str]) -> Option<String> {
    if args.len() != 1 || args[0].is_empty() {
        return None;
    }
    let spacing_ref = theme.resolve_var("--spacing")?;
    let arg = args[0];
    if let Some((num, _unit)) = parse_leading_number_and_unit(arg) {
        if num == 0.0 {
            return Some("0px".to_owned());
        }
        if num == 1.0 {
            return Some(spacing_ref);
        }
    }
    Some(format!("calc({spacing_ref} * {arg})"))
}

fn parse_leading_number_and_unit(s: &str) -> Option<(f64, &str)> {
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
        let dot = i;
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        has_frac = i > frac_start;
        if !has_frac {
            i = dot;
        }
    }
    if !has_int && !has_frac {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let exp_pos = i;
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            i = exp_pos;
        }
    }
    let rest = &s[i..];
    if !rest.bytes().all(|b| b.is_ascii_alphabetic() || b == b'%') {
        return None;
    }
    let num = s[..i].parse::<f64>().ok()?;
    num.is_finite().then_some((num, rest))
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

fn format_alpha_mix(color: &str, alpha: &str) -> String {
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
        None => (expr.trim_ascii(), None),
    };
    let resolved = if force_inline {
        theme.get_var(var_name).map(str::to_owned)?
    } else {
        theme.resolve_var(var_name)?
    };
    if let Some(alpha) = opt_alpha
        && !alpha.is_empty()
    {
        Some(format_alpha_mix(&resolved, alpha))
    } else {
        Some(resolved)
    }
}

fn inject_var_fallback(var_expr: &str, fallback: &str) -> String {
    if let Some(inner) = var_expr
        .strip_prefix("var(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts = split_top_level(inner, ',');
        if parts.len() == 1 {
            return format!("var({inner}, {fallback})");
        }
        if parts.last().map(|p| p.trim_ascii()) == Some("initial") {
            let head = parts[..parts.len() - 1].join(",");
            return format!("var({head}, {fallback})");
        }
    }
    var_expr.to_owned()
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
        stripped.trim_ascii()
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
            } else if val.starts_with("var(") {
                Some(inject_var_fallback(&val, &fb))
            } else {
                Some(val)
            }
        }
    }
}

fn unquote_theme_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'\'' | b'"') && bytes[0] == bytes[bytes.len() - 1] {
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
    };
    if let Some(val) = resolved {
        Some(val)
    } else if args.len() > 1 {
        Some(args[1..].join(", "))
    } else {
        None
    }
}

fn resolve_legacy_dot_path(theme: &ThemeLookup, path: &str) -> Option<String> {
    let (clean_path, opt_alpha) = match path.rfind('/') {
        Some(idx) => (path[..idx].trim_ascii(), Some(path[idx + 1..].trim_ascii())),
        None => (path.trim_ascii(), None),
    };
    let (head, tail) = match clean_path.split_once('.') {
        Some((h, t)) => (h, Some(t)),
        None => (clean_path, None),
    };
    let resolved = match (head, tail) {
        ("spacing", None) => theme.get_var("--spacing").map(str::to_owned),
        ("spacing", Some(n)) => {
            if let Some(v) = theme.get_prefix("--spacing", n) {
                Some(v.to_owned())
            } else if n == "px" {
                Some("1px".to_owned())
            } else if n == "0" && theme.vars.contains_key("--spacing") {
                Some("0px".to_owned())
            } else if let Some(base) = theme.get_var("--spacing")
                && is_valid_spacing_multiplier(n)
            {
                if let (Some((base_num, unit)), Ok(mult)) =
                    (parse_leading_number_and_unit(base), n.parse::<f64>())
                {
                    let scaled = base_num * mult;
                    if scaled.is_finite() {
                        Some(format!("{scaled}{unit}"))
                    } else {
                        Some(format!("calc({base} * {n})"))
                    }
                } else {
                    Some(format!("calc({base} * {n})"))
                }
            } else {
                None
            }
        }
        ("colors", Some(rest)) => match rest {
            "transparent" => Some("transparent".to_owned()),
            "current" => Some("currentcolor".to_owned()),
            "inherit" => Some("inherit".to_owned()),
            _ => theme
                .get_prefix("--color", &rest.replace('.', "-"))
                .map(str::to_owned),
        },
        (section, Some(rest)) => {
            let prefix = match section {
                "fontSize" => "--text",
                "fontFamily" => "--font",
                "fontWeight" => "--font-weight",
                "lineHeight" => "--leading",
                "letterSpacing" => "--tracking",
                "borderRadius" => "--radius",
                "boxShadow" => "--shadow",
                "insetShadow" => "--inset-shadow",
                "dropShadow" => "--drop-shadow",
                "textShadow" => "--text-shadow",
                "blur" => "--blur",
                "screens" => "--breakpoint",
                "containers" => "--container",
                "aspectRatio" => "--aspect",
                "ease" | "transitionTimingFunction" => "--ease",
                "animation" => "--animate",
                _ => return None,
            };
            theme
                .get_prefix(prefix, &rest.replace('.', "-"))
                .map(str::to_owned)
        }
        _ => None,
    }?;
    if let Some(alpha) = opt_alpha
        && !alpha.is_empty()
    {
        Some(format_alpha_mix(&resolved, alpha))
    } else {
        Some(resolved)
    }
}
