//! Tailwind CSS 4.3.5 主题函数（`--spacing()`、`--alpha()`、`--theme()`、`theme()`）展开器。
//!
//! 在工具类 AST 生成与变体 at-rule 前奏归一化之后、能力校验之前展开任意值、自定义属性、
//! 透明度修饰符与条件 at-rule 前奏中的 Tailwind 编译期函数，确保 `text-[--spacing(4)]`、
//! `bg-[--alpha(var(--c)/50%)]`、`[color:--theme(--color-red-500)]`、`w-[theme(width.4)]` 与
//! `[@media(width>=--theme(--breakpoint-md))]:p-4` 产出标准 CSS 表达式，并在参数缺失或
//! 主题项不存在且无回退时返回 `None`（与上游编译失败一致）。

use crate::candidate::split_top_level;
use crate::ecma::trim_js;
use crate::order::AstNode;
use crate::value_ast::{FlatValueAst, FlatValueNode, UnmatchedCloseParen};

use super::legacy_theme::resolve_legacy_dot_path;
use super::{ThemeLookup, with_alpha};

const MAX_THEME_FN_PASSES: usize = 32;
const MAX_THEME_FN_EXPANSIONS: usize = 1_024;
const MAX_THEME_FN_OUTPUT_LEN: usize = 65_536;

pub(crate) fn contains_theme_function(s: &str) -> bool {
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
    let mut stack: Vec<&mut AstNode> = Vec::with_capacity(nodes.len());
    for node in nodes.iter_mut().rev() {
        stack.push(node);
    }
    while let Some(node) = stack.pop() {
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
                for child in nodes.iter_mut().rev() {
                    stack.push(child);
                }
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
                for child in nodes.iter_mut().rev() {
                    stack.push(child);
                }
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

/// 对应 Tailwind 4.3.5 `yi()`：经 `FlatValueAst`（`Y()`/`B()`）单遍前序迭代遍历展开
/// `--spacing()`、`--alpha()`、`--theme()` 与 `theme()`；每次展开结果经 `Y(replacement)`
/// 独立切片替换当前节点（对应 `V.Replace(Y(l))`），递归遍历替换子树但不与兄弟节点重新拼合，
/// 同时以嵌套深度、总展开次数与输出字节上限封顶防环与指数膨胀。
fn expand_theme_functions(theme: &ThemeLookup, input: &str, in_at_rule: bool) -> Option<String> {
    enum Step {
        Node {
            ast_idx: usize,
            node_id: usize,
            depth: usize,
        },
        CloseParen,
    }

    let initial_ast = FlatValueAst::parse(input, UnmatchedCloseParen::DiscardWordAndParen);
    let mut work: Vec<Step> = initial_ast
        .roots
        .iter()
        .rev()
        .map(|&node_id| Step::Node {
            ast_idx: 0,
            node_id,
            depth: 0,
        })
        .collect();
    let mut asts = vec![initial_ast];
    let mut out = String::with_capacity(input.len() + 16);
    let mut expansions = 0usize;

    while let Some(step) = work.pop() {
        match step {
            Step::CloseParen => {
                if out.len() >= MAX_THEME_FN_OUTPUT_LEN {
                    return None;
                }
                out.push(')');
            }
            Step::Node {
                ast_idx,
                node_id,
                depth,
            } => {
                let replacement_ast = match &asts[ast_idx].nodes[node_id] {
                    FlatValueNode::Word(w) | FlatValueNode::Separator(w) => {
                        if out.len().saturating_add(w.len()) > MAX_THEME_FN_OUTPUT_LEN {
                            return None;
                        }
                        out.push_str(w);
                        None
                    }
                    FlatValueNode::Function {
                        value,
                        children,
                        closed,
                    } => {
                        if matches!(
                            value.as_str(),
                            "--spacing" | "--alpha" | "--theme" | "theme"
                        ) {
                            if depth >= MAX_THEME_FN_PASSES || expansions >= MAX_THEME_FN_EXPANSIONS
                            {
                                return None;
                            }
                            expansions += 1;
                            let mut inner = String::new();
                            asts[ast_idx].serialize_ids(children, &mut inner);
                            let replacement = eval_theme_fn(theme, value, &inner, in_at_rule)?;
                            if replacement.len() > MAX_THEME_FN_OUTPUT_LEN {
                                return None;
                            }
                            Some(FlatValueAst::parse(
                                &replacement,
                                UnmatchedCloseParen::DiscardWordAndParen,
                            ))
                        } else {
                            if out.len().saturating_add(value.len()).saturating_add(1)
                                > MAX_THEME_FN_OUTPUT_LEN
                            {
                                return None;
                            }
                            out.push_str(value);
                            out.push('(');
                            if *closed {
                                work.push(Step::CloseParen);
                            }
                            for &cid in children.iter().rev() {
                                work.push(Step::Node {
                                    ast_idx,
                                    node_id: cid,
                                    depth,
                                });
                            }
                            None
                        }
                    }
                };
                if let Some(rep_ast) = replacement_ast {
                    let rep_idx = asts.len();
                    let next_depth = depth + 1;
                    for &rid in rep_ast.roots.iter().rev() {
                        work.push(Step::Node {
                            ast_idx: rep_idx,
                            node_id: rid,
                            depth: next_depth,
                        });
                    }
                    asts.push(rep_ast);
                }
            }
        }
    }
    Some(out)
}

fn eval_theme_fn(
    theme: &ThemeLookup,
    name: &str,
    raw_inner: &str,
    in_at_rule: bool,
) -> Option<String> {
    let trimmed = trim_js(raw_inner);
    let args: Vec<&str> = split_top_level(trimmed, ',')
        .into_iter()
        .map(trim_js)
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
    let color = trim_js(parts[0]);
    let alpha = trim_js(parts[1]);
    if color.is_empty() || alpha.is_empty() {
        return None;
    }
    Some(with_alpha(color, alpha))
}

fn resolve_theme_expr(theme: &ThemeLookup, expr: &str, force_inline: bool) -> Option<String> {
    let (var_name, opt_alpha) = match expr.rfind('/') {
        Some(idx) => (trim_js(&expr[..idx]), Some(trim_js(&expr[idx + 1..]))),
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
        Some(with_alpha(&resolved, alpha))
    } else {
        Some(resolved)
    }
}

const MAX_VAR_FALLBACK_DEPTH: usize = 64;

/// 对应 Tailwind 4.3.5 `Sl()`（`substituteFallback`）：经 `FlatValueAst` 迭代遍历，
/// 仅向单子节点或末尾为 `Word("initial")` 的 `var()`/`theme()`/`--theme()` 节点注入回退值；
/// 嵌套层数超出 `MAX_VAR_FALLBACK_DEPTH` 返回 `None` 避免栈深放大。
pub(super) fn inject_var_fallbacks(input: &str, fallback: &str) -> Option<String> {
    let mut ast = FlatValueAst::parse(input, UnmatchedCloseParen::DiscardWordAndParen);
    let mut work: Vec<(usize, usize)> = ast.roots.iter().rev().map(|&id| (id, 0)).collect();

    while let Some((id, var_depth)) = work.pop() {
        let (is_var_fn, children_len, last_child_id, children_copy) = match &ast.nodes[id] {
            FlatValueNode::Function {
                value, children, ..
            } => (
                matches!(value.as_str(), "var" | "theme" | "--theme"),
                children.len(),
                children.last().copied(),
                children.clone(),
            ),
            _ => continue,
        };
        let next_depth = if is_var_fn {
            let d = var_depth + 1;
            if d > MAX_VAR_FALLBACK_DEPTH {
                return None;
            }
            if children_len == 0 {
                // 对齐 Tailwind `Sl()`：空 `var()`/`theme()`/`--theme()` 访问末节点抛出 `TypeError` 导致编译失败。
                return None;
            }
            if children_len == 1 {
                let added_id = ast.nodes.len();
                ast.nodes.push(FlatValueNode::Word(format!(", {fallback}")));
                if let FlatValueNode::Function { children, .. } = &mut ast.nodes[id] {
                    children.push(added_id);
                }
            } else if let Some(last_id) = last_child_id
                && let FlatValueNode::Word(w) = &mut ast.nodes[last_id]
                && w == "initial"
            {
                *w = fallback.to_owned();
            }
            d
        } else {
            var_depth
        };
        for &cid in children_copy.iter().rev() {
            work.push((cid, next_depth));
        }
    }

    let mut out = String::with_capacity(input.len() + fallback.len() + 4);
    ast.serialize_into(&mut out);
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
