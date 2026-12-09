//! Tailwind CSS 4.3.5 候选类名与变体解析器。
//!
//! 本模块实现完整的 Tailwind 4 候选语法切分：
//! - 顶层 `:` 切分（尊重 `[...]`、`(...)` 与引号嵌套，不破坏 `supports-[display:flex]`、
//!   `[&::before]`、`[--sheen:oklch(1_0_0/0.35)]`）；
//! - 静态、功能（`aria-*`/`data-*`/`nth-*`/`supports-*`/`min-*`/`max-*`/`@*`）、
//!   复合（`not-*`/`group-*`/`peer-*`/`in-*`/`has-*`）与任意变体 `[...]`；
//! - 前置 `!`（v3 兼容）与后置 `!`（v4 `p-4!`）重要标记；
//! - 负值前缀 `-`、任意属性 `[prop:val]`、任意值 `[...]`、CSS 变量简写 `(--foo)`
//!   与 `/modifier`（含 `/[0.31]` 与 `/(--alpha)`）。

use std::sync::Arc;

use crate::order::{Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind};
use crate::tables::variant_order::VariantKind;

/// 单条候选类名允许叠加的最大变体层数（防止病态输入放大解析开销）。
pub const MAX_VARIANT_STACK: usize = 64;

/// 复合变体（如 `not-group-peer-...`）允许的最大递归嵌套深度（防止栈溢出）。
pub const MAX_COMPOUND_DEPTH: usize = 16;

/// 候选工具的值部分。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CandidateValue {
    /// 命名值（如 `p-4` 的 `"4"`、`bg-red-500` 的 `"red-500"`、`w-1/2` 的 `"1/2"`）。
    Named(String),
    /// 任意值 `[...]` 或 CSS 变量简写 `(--var)` / `(color:--var)`。
    Arbitrary {
        /// 解码后的 CSS 值（`_` 已还原为空格，`(--foo)` 已展开为 `var(--foo)`）。
        value: String,
        /// 可选显式数据类型提示（如 `bg-(color:--x)` 的 `Some("color")`、`text-(length:--fs)` 的 `Some("length")`）。
        data_type: Option<String>,
    },
}

/// 候选工具的 `/modifier` 后缀（如 `bg-red-500/50`、`text-[2.5rem]/6`、`bg-red-500/(--alpha)`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CandidateModifier {
    /// 是否是任意修饰符（`/[...]` 或 `/(--var)`）。
    pub arbitrary: bool,
    /// 修饰符值（`(--alpha)` 展开为 `var(--alpha)`）。
    pub value: String,
}

/// 候选类名的工具部分（去掉变体与 `!` 后）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum UtilityCandidate {
    /// 任意属性声明，例如 `[--foo:1]`、`[color:red]`、`[color:red]/50`、`[--sheen:oklch(1_0_0/0.35)]`。
    ArbitraryProperty {
        /// CSS 属性名。
        property: String,
        /// 解码后的 CSS 值文本。
        value: String,
        /// 可选顶层 `/modifier`（如 `[color:red]/50`）。
        modifier: Option<CandidateModifier>,
    },
    /// 标准或命名工具类（保留原始去掉 `!` 的主体串，方便分数工具如 `w-1/2` 与修饰符并存）。
    Utility {
        /// 是否带负号前缀（如 `-mt-4`、`-rotate-45`）。
        negative: bool,
        /// 去掉前导 `-` 与尾部 `!` 后的完整文本（如 `"w-1/2"`、`"bg-red-500/50"`）。
        full: String,
        /// 去掉顶层 `/modifier` 后的主体（如 `"bg-red-500"`、`"w-1"`）。
        stem: String,
        /// 若存在顶层 `/modifier`，则为解析后的修饰符。
        modifier: Option<CandidateModifier>,
    },
}

/// 解析完成的一条 Tailwind 4.3.5 候选类名。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Candidate {
    /// 原始候选文本（用于自然比较排序与选择器生成）。
    pub raw: String,
    /// 变体链（按书写顺序，从外到内）。
    pub variants: Vec<Variant>,
    /// 工具主体。
    pub utility: UtilityCandidate,
    /// 是否携带 `!important`（前置 `!` 或后置 `!`）。
    pub important: bool,
}

/// 检查候选或变体文本中的 `[...]`、`(...)`、`{...}` 与引号是否严格配对闭合，
/// 拒绝多余闭括号（如 `data-open]]:p-4`、`p-4]`、`hover):p-4`、`p-[10px]]`）或错配括号。
pub(crate) fn has_balanced_delimiters(input: &str) -> bool {
    let mut stack: Vec<char> = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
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
            '[' => stack.push(']'),
            '(' => stack.push(')'),
            '{' => stack.push('}'),
            ']' | ')' | '}' if stack.pop() != Some(ch) => return false,
            _ => {}
        }
    }
    stack.is_empty() && quote.is_none() && !escaped
}

/// 与 Tailwind 4.3.5 `IS_VALID_NAMED_VALUE = /^[a-zA-Z0-9_.%-]+$/` 一致的命名值与修饰符字符集。
fn is_valid_named_value(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'%' | b'-'))
}

/// 与 Tailwind 4.3.5 命名 `nth-*` 整数判定一致的规范非负十进制整数（接受 `"0"`、`"1"`、`"42"`，
/// 拒绝 `"01"`、`"-1"`、`"odd"`、`"even"`、`"2n+1"`）。
fn is_canonical_non_negative_int(s: &str) -> bool {
    if s == "0" {
        return true;
    }
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && matches!(bytes[0], b'1'..=b'9')
        && bytes[1..].iter().all(u8::is_ascii_digit)
}

/// 命名 `data-*`/`aria-*` 变体的合法属性名后缀字符集（不含 `.`、`%`、`=` 等非 CSS 属性标识符字符）。
fn is_valid_named_attr_suffix(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// 在顶层按分隔符 `sep` 切分字符串，忽略 `[...]`、`(...)`、`{...}` 与引号内的分隔符。
pub fn split_top_level(input: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut start = 0usize;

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
            '\\' => escaped = true,
            '\'' | '"' => quote = Some(ch),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            c if c == sep && bracket_depth == 0 && paren_depth == 0 && brace_depth == 0 => {
                parts.push(&input[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

/// 在顶层从右向左查找最后一个 `/` 分隔符（忽略 `[...]`、`(...)`、`{...}` 与引号内部）。
fn rfind_top_level_slash(input: &str) -> Option<usize> {
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut found = None;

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
            '\\' => escaped = true,
            '\'' | '"' => quote = Some(ch),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '/' if bracket_depth == 0 && paren_depth == 0 && brace_depth == 0 => found = Some(idx),
            _ => {}
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeFnCtx {
    /// `url(...)` 内原样保留下划线。
    Url,
    /// `var(--my_var, ...)` / `theme(--my_var, ...)` 第一个参数（自定义属性名）内保留下划线，遇到 `,` 后恢复转换。
    VarIdent,
    /// 其他函数调用。
    Other,
}

fn is_css_ident_char(c: char) -> bool {
    !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

/// 解码 Tailwind 任意值/任意选择器中的下划线约定（对齐 Tailwind 4.3.5 `decodeArbitraryValue`）：
///
/// 除 `url(...)`（及 `*_url(...)`）整段参数与 `var(...)`/`theme(...)`（及 `*_var(...)`/`*_theme(...)`）
/// 第 1 个参数外，其余位置（含引号字符串内部）将未转义 `_` 还原为空格、将 `\_` 还原为 `_`。
pub fn decode_arbitrary_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;
    let mut fn_stack: Vec<DecodeFnCtx> = Vec::new();

    while i < chars.len() {
        let ch = chars[i];
        let in_url = fn_stack.contains(&DecodeFnCtx::Url);
        let in_var_ident = matches!(fn_stack.last(), Some(DecodeFnCtx::VarIdent));

        if let Some(q) = quote {
            if ch == '\\' && i + 1 < chars.len() {
                if !in_url && chars[i + 1] == '_' {
                    out.push('_');
                    i += 2;
                    continue;
                }
                if chars[i + 1] == q || chars[i + 1] == '\\' {
                    out.push('\\');
                    out.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
            }
            if ch == q {
                quote = None;
                out.push(ch);
            } else if ch == '_' {
                out.push(if in_url || in_var_ident { '_' } else { ' ' });
            } else {
                out.push(ch);
            }
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '(' {
            let ident_start = out
                .char_indices()
                .rev()
                .find(|&(_, c)| !is_css_ident_char(c))
                .map_or(0, |(pos, c)| pos + c.len_utf8());
            let fn_lower = out[ident_start..].to_ascii_lowercase();
            let ctx = if fn_lower == "url" || fn_lower.ends_with("_url") {
                DecodeFnCtx::Url
            } else if fn_lower == "var"
                || fn_lower.ends_with("_var")
                || fn_lower == "theme"
                || fn_lower.ends_with("_theme")
            {
                DecodeFnCtx::VarIdent
            } else {
                DecodeFnCtx::Other
            };
            fn_stack.push(ctx);
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ')' {
            fn_stack.pop();
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ',' {
            if let Some(top) = fn_stack.last_mut()
                && *top == DecodeFnCtx::VarIdent
            {
                *top = DecodeFnCtx::Other;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if !in_url && ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '_' {
            out.push('_');
            i += 2;
            continue;
        }
        if ch == '_' {
            out.push(if in_url || in_var_ident { '_' } else { ' ' });
        } else {
            out.push(ch);
        }
        i += 1;
    }
    normalize_math_operators(&out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MathFnCtx {
    /// `calc()` / `min()` / `max()` / `clamp()` 或其内部的纯分组 `(...)`。
    Math,
    /// `url()` / `var()` / `theme()` / `env()` 内部不做运算符空白插值。
    Opaque,
    /// 其它普通 CSS 函数（如 `oklch()` / `rgb()`）。
    Other,
}

/// 对应 Tailwind `addWhitespaceAroundMathOperators`：在 `calc()`/`min()`/`max()`/`clamp()`
/// 内部为紧贴操作数的二元 `+`/`-`/`*`/`/` 补齐空白（如 `calc(100%-1rem)` -> `calc(100% - 1rem)`），
/// 同时保留一元负号（`calc(-1rem + 2px)`）、科学计数法（`1e-3`）以及 `var(--x)`/`url(...)` 内部。
fn normalize_math_operators(input: &str) -> String {
    let lower_has_math = input.as_bytes().windows(4).any(|w| {
        w.eq_ignore_ascii_case(b"calc")
            || w.eq_ignore_ascii_case(b"min(")
            || w.eq_ignore_ascii_case(b"max(")
            || w.eq_ignore_ascii_case(b"clam")
    });
    if !lower_has_math {
        return input.to_owned();
    }

    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 8);
    let mut quote: Option<char> = None;
    let mut stack: Vec<MathFnCtx> = Vec::new();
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
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '(' {
            let ident_start = out
                .char_indices()
                .rev()
                .find(|&(_, c)| !is_css_ident_char(c))
                .map_or(0, |(pos, c)| pos + c.len_utf8());
            let fn_name = &out[ident_start..];
            let ctx = if fn_name.is_empty() {
                // 纯分组括号继承外层数学上下文（`calc((100%-2px)/2)`）。
                if matches!(stack.last(), Some(MathFnCtx::Math)) {
                    MathFnCtx::Math
                } else {
                    MathFnCtx::Other
                }
            } else if fn_name.eq_ignore_ascii_case("calc")
                || fn_name.eq_ignore_ascii_case("min")
                || fn_name.eq_ignore_ascii_case("max")
                || fn_name.eq_ignore_ascii_case("clamp")
            {
                MathFnCtx::Math
            } else if fn_name.eq_ignore_ascii_case("url")
                || fn_name.eq_ignore_ascii_case("var")
                || fn_name.eq_ignore_ascii_case("theme")
                || fn_name.eq_ignore_ascii_case("env")
            {
                MathFnCtx::Opaque
            } else {
                MathFnCtx::Other
            };
            stack.push(ctx);
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ')' {
            stack.pop();
            out.push(ch);
            i += 1;
            continue;
        }

        let in_math = matches!(stack.last(), Some(MathFnCtx::Math));
        if in_math && ch == ',' {
            out.push(',');
            i += 1;
            while i < chars.len() && chars[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < chars.len() && chars[i] != ')' {
                out.push(' ');
            }
            continue;
        }
        if in_math
            && matches!(ch, '+' | '-' | '*' | '/')
            && is_binary_math_operator(&out, ch, chars.get(i + 1).copied())
        {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            out.push(ch);
            i += 1;
            while i < chars.len() && chars[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < chars.len() && chars[i] != ')' {
                out.push(' ');
            }
            continue;
        }

        out.push(ch);
        i += 1;
    }
    out
}

/// 判断数学上下文中的运算符是否紧接前一个操作数结尾（而非一元符号或科学计数法指数）。
fn is_binary_math_operator(before: &str, op: char, next: Option<char>) -> bool {
    let trimmed = before.trim_ascii_end();
    let Some(last) = trimmed.chars().last() else {
        return false;
    };
    if matches!(last, '(' | ',' | '+' | '-' | '*' | '/') {
        return false;
    }
    // 科学计数法指数（如 `1e-3`、`2.5E+4`）：紧接在无空格的 `[0-9][eE]` 后且后跟数字。
    if matches!(op, '+' | '-')
        && before.len() == trimmed.len()
        && matches!(last, 'e' | 'E')
        && next.is_some_and(|c| c.is_ascii_digit())
    {
        let prefix = &trimmed[..trimmed.len() - 1];
        if prefix.chars().last().is_some_and(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    if matches!(last, ')' | '%') || last.is_ascii_digit() {
        return true;
    }
    // 紧接带单位的数值（如 `1rem`、`10px`）或 `pi`/`e`/`infinity` 等数学常量。
    let tok_start = trimmed
        .char_indices()
        .rev()
        .find(|&(_, c)| !(is_css_ident_char(c) || c == '.'))
        .map_or(0, |(pos, c)| pos + c.len_utf8());
    let prev_tok = &trimmed[tok_start..];
    let unsigned = prev_tok
        .strip_prefix('-')
        .or_else(|| prev_tok.strip_prefix('+'))
        .unwrap_or(prev_tok);
    unsigned
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_digit() || b == b'.')
        || unsigned.eq_ignore_ascii_case("pi")
        || unsigned.eq_ignore_ascii_case("e")
        || unsigned.eq_ignore_ascii_case("infinity")
        || unsigned.eq_ignore_ascii_case("nan")
}

/// 解析一条 Tailwind 变体（对应 `DesignSystem.parseVariant`）。
pub fn parse_variant(registry: &VariantRegistry, raw: &str) -> Option<Variant> {
    parse_variant_uncached(registry, raw, false, 0)
}

pub(crate) fn parse_variant_uncached(
    registry: &VariantRegistry,
    raw: &str,
    relative_ctx: bool,
    depth: usize,
) -> Option<Variant> {
    parse_variant_with_resolver(
        registry,
        raw,
        relative_ctx,
        depth,
        &mut |reg, inner_raw, inner_rel, inner_depth| {
            parse_variant_uncached(reg, inner_raw, inner_rel, inner_depth).map(Arc::new)
        },
    )
}

/// 解析一条变体，并通过 `resolve_inner` 回调解析复合变体的内层变体（供 `DesignSystem` 共享缓存 `Arc<Variant>`）。
pub(crate) fn parse_variant_with_resolver<F>(
    registry: &VariantRegistry,
    raw: &str,
    relative_ctx: bool,
    depth: usize,
    resolve_inner: &mut F,
) -> Option<Variant>
where
    F: FnMut(&VariantRegistry, &str, bool, usize) -> Option<Arc<Variant>>,
{
    if raw.is_empty() || depth > MAX_COMPOUND_DEPTH || !has_balanced_delimiters(raw) {
        return None;
    }

    // 1. 任意变体 `[...]`
    if raw.starts_with('[') && raw.ends_with(']') && is_single_bracket_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if inner.is_empty() {
            return None;
        }
        let selector = decode_arbitrary_value(inner);
        if selector.trim_ascii().is_empty() || zenui_css::lexer::has_top_level_semicolon(&selector)
        {
            return None;
        }
        return Some(Variant::Arbitrary {
            selector,
            relative: relative_ctx,
        });
    }

    // 2. 拆分顶层 `/modifier`（同时保留原始修饰符文本，供 `not-`/`has-`/`in-` 透传至内层变体）
    let (base, modifier, mod_raw_opt) = if let Some(slash) = rfind_top_level_slash(raw) {
        let mod_raw = &raw[slash + 1..];
        if mod_raw.is_empty() {
            return None;
        }
        let m = if mod_raw.starts_with('[')
            && mod_raw.ends_with(']')
            && is_single_bracket_group(mod_raw)
        {
            let value = decode_arbitrary_value(&mod_raw[1..mod_raw.len() - 1]);
            if value.trim_ascii().is_empty() || zenui_css::lexer::has_top_level_semicolon(&value) {
                return None;
            }
            VariantModifier {
                arbitrary: true,
                value,
            }
        } else {
            if !is_valid_named_value(mod_raw) {
                return None;
            }
            VariantModifier {
                arbitrary: false,
                value: mod_raw.to_owned(),
            }
        };
        (&raw[..slash], Some(m), Some(mod_raw))
    } else {
        (raw, None, None)
    };

    // 3. 精确静态变体（不含 modifier）
    if modifier.is_none()
        && let Some(reg) = registry.get(base)
        && reg.kind == VariantKind::Static
    {
        return Some(Variant::Static {
            root: base.to_owned(),
        });
    }

    // 4. 容器查询变体 `@min-...`、`@max-...`、`@...`
    if let Some(rest) = base.strip_prefix("@min-") {
        let val = parse_variant_value(rest)?;
        return Some(Variant::Functional {
            root: "@min".to_owned(),
            value: Some(val),
            modifier,
        });
    }
    if let Some(rest) = base.strip_prefix("@max-") {
        let val = parse_variant_value(rest)?;
        return Some(Variant::Functional {
            root: "@max".to_owned(),
            value: Some(val),
            modifier,
        });
    }
    if let Some(rest) = base.strip_prefix('@') {
        if rest.is_empty() {
            return None;
        }
        let val = parse_variant_value(rest)?;
        return Some(Variant::Functional {
            root: "@".to_owned(),
            value: Some(val),
            modifier,
        });
    }

    // 5. 复合变体：`not-`、`group-`、`peer-`、`in-`、`has-`
    for compound_root in ["not", "group", "peer", "in", "has"] {
        if let Some(rest) = base
            .strip_prefix(compound_root)
            .and_then(|s| s.strip_prefix('-'))
        {
            if rest.is_empty() {
                return None;
            }
            // 与 Tailwind 4.3.5 一致：`not-`/`has-`/`in-` 将顶层 `/modifier` 透传给内层变体
            // （如 `not-group-hover/name`、`not-@md/card`、`in-group-hover/sidebar`）；
            // 仅 `group-*` 与 `peer-*` 在自身保留 `modifier`。
            if let Some(mod_raw) = mod_raw_opt
                && matches!(compound_root, "not" | "has" | "in")
            {
                let forwarded = format!("{rest}/{mod_raw}");
                let inner = resolve_inner(registry, &forwarded, compound_root == "has", depth + 1)?;
                return Some(Variant::Compound {
                    root: compound_root.to_owned(),
                    variant: inner,
                    modifier: None,
                });
            }
            let inner = resolve_inner(registry, rest, compound_root == "has", depth + 1)?;
            return Some(Variant::Compound {
                root: compound_root.to_owned(),
                variant: inner,
                modifier,
            });
        }
    }

    // 6. 功能变体（按最长前缀优先匹配，防止 `nth-last-` 被 `nth-` 抢先）
    const FUNCTIONAL_ROOTS: &[&str] = &[
        "nth-last-of-type",
        "nth-of-type",
        "nth-last",
        "supports",
        "aria",
        "data",
        "nth",
        "min",
        "max",
    ];
    for func_root in FUNCTIONAL_ROOTS {
        if let Some(rest) = base
            .strip_prefix(func_root)
            .and_then(|s| s.strip_prefix('-'))
        {
            // 仅容器变体允许 `/modifier`，普通功能变体不带 modifier。
            if modifier.is_some() {
                return None;
            }
            let val = parse_variant_value(rest)?;
            if val.kind == VariantValueKind::Named {
                if matches!(
                    *func_root,
                    "nth" | "nth-last" | "nth-of-type" | "nth-last-of-type"
                ) && !is_canonical_non_negative_int(&val.value)
                {
                    return None;
                }
                if matches!(*func_root, "data" | "aria") && !is_valid_named_attr_suffix(&val.value)
                {
                    return None;
                }
            }
            return Some(Variant::Functional {
                root: (*func_root).to_owned(),
                value: Some(val),
                modifier: None,
            });
        }
    }

    None
}

fn parse_variant_value(raw: &str) -> Option<VariantValue> {
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('[') && raw.ends_with(']') && is_single_bracket_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if inner.is_empty() {
            return None;
        }
        let value = decode_arbitrary_value(inner);
        if value.trim_ascii().is_empty() || zenui_css::lexer::has_top_level_semicolon(&value) {
            return None;
        }
        Some(VariantValue {
            kind: VariantValueKind::Arbitrary,
            value,
        })
    } else {
        if !is_valid_named_value(raw) {
            return None;
        }
        Some(VariantValue {
            kind: VariantValueKind::Named,
            value: raw.to_owned(),
        })
    }
}

/// 判断 `[...]` 是否恰好是一个完整的配对括号块（避免 `[a]:[b]` 误判为单个块）。
pub(crate) fn is_single_bracket_group(s: &str) -> bool {
    if !s.starts_with('[') || !s.ends_with(']') {
        return false;
    }
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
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
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + 1 < s.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// 判断 `(...)` 是否恰好是一个完整的配对圆括号块（防止 `(--a)(--b)` 被误判为单个块）。
pub(crate) fn is_single_paren_group(s: &str) -> bool {
    if !s.starts_with('(') || !s.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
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
                if depth == 0 && idx + 1 < s.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn is_valid_custom_prop_ident(s: &str) -> bool {
    let Ok(tokens) = zenui_css::lexer::tokenize(s) else {
        return false;
    };
    matches!(
        tokens.as_slice(),
        [tok]
            if tok.span.offset == 0
                && tok.span.len == s.len()
                && matches!(
                    &tok.token,
                    zenui_css::lexer::CssToken::Ident(id) if id.starts_with("--") && id.len() > 2
                )
    )
}

/// Tailwind 4 任意值方括号内合法的显式 CSS 数据类型前缀（按字典序排列供二分查找）。
const BRACKET_DATA_TYPES: &[&str] = &[
    "absolute-size",
    "angle",
    "bg-position",
    "bg-size",
    "color",
    "family-name",
    "generic-name",
    "image",
    "integer",
    "length",
    "line-width",
    "number",
    "percentage",
    "position",
    "ratio",
    "relative-size",
    "shadow",
    "size",
    "string",
    "time",
    "url",
];

/// 解析候选的值部分：`[...]`、`[type:...]`、`(--var)`、`(type:--var)` 或普通命名值。
pub fn parse_candidate_value(raw: &str) -> Option<CandidateValue> {
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('[') && raw.ends_with(']') && is_single_bracket_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if inner.is_empty() {
            return None;
        }
        // 支持 `[color:red]` / `[length:var(--my-fs)]` / `[shadow:0_4px_12px_black]` 数据类型提示。
        if let Some((dtype, rest)) = inner.split_once(':')
            && !rest.is_empty()
            && BRACKET_DATA_TYPES.binary_search(&dtype).is_ok()
        {
            let value = decode_arbitrary_value(rest);
            if zenui_css::lexer::has_top_level_semicolon(&value) {
                return None;
            }
            return Some(CandidateValue::Arbitrary {
                value,
                data_type: Some(dtype.to_owned()),
            });
        }
        let value = decode_arbitrary_value(inner);
        if zenui_css::lexer::has_top_level_semicolon(&value) {
            return None;
        }
        return Some(CandidateValue::Arbitrary {
            value,
            data_type: None,
        });
    }
    if raw.starts_with('(') && raw.ends_with(')') && is_single_paren_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if is_valid_custom_prop_ident(inner) {
            return Some(CandidateValue::Arbitrary {
                value: format!("var({inner})"),
                data_type: None,
            });
        }
        if let Some((dtype, var_name)) = inner.split_once(':')
            && is_valid_named_value(dtype)
            && is_valid_custom_prop_ident(var_name)
        {
            return Some(CandidateValue::Arbitrary {
                value: format!("var({var_name})"),
                data_type: Some(dtype.to_owned()),
            });
        }
        return None;
    }
    if raw.contains(';') {
        return None;
    }
    Some(CandidateValue::Named(raw.to_owned()))
}

/// 解析一整条 Tailwind 候选类名（变体链 + `!important` + 工具主体）。
///
/// 任一变体非法、超出深度/层数上限或主体为空时返回 `None`。
pub fn parse_candidate(registry: &VariantRegistry, raw: &str) -> Option<Candidate> {
    if raw.is_empty()
        || raw.bytes().any(|b| b.is_ascii_whitespace())
        || !has_balanced_delimiters(raw)
    {
        return None;
    }
    let parts = split_top_level(raw, ':');
    let (&base_raw, variant_strs) = parts.split_last()?;
    if base_raw.is_empty() || variant_strs.len() > MAX_VARIANT_STACK {
        return None;
    }

    let mut variants = Vec::with_capacity(variant_strs.len());
    for &v_str in variant_strs {
        variants.push(parse_variant(registry, v_str)?);
    }

    let (utility, important) = parse_candidate_utility(base_raw)?;
    Some(Candidate {
        raw: raw.to_owned(),
        variants,
        utility,
        important,
    })
}

/// 解析去掉变体前缀后的工具主体与 `!important` 标记（供 `DesignSystem::parse_candidate` 复用）。
pub(crate) fn parse_candidate_utility(base_raw: &str) -> Option<(UtilityCandidate, bool)> {
    // 处理前置 `!` 与后置 `!`
    let (base, important) = if let Some(stripped) = base_raw.strip_suffix('!') {
        (stripped, true)
    } else if let Some(stripped) = base_raw.strip_prefix('!') {
        (stripped, true)
    } else {
        (base_raw, false)
    };
    if base.is_empty() {
        return None;
    }

    // 任意属性 `[prop:val]` 或带透明度修饰符的 `[prop:val]/50`
    let (arb_base, arb_modifier) = if let Some(slash) = rfind_top_level_slash(base) {
        let lhs = &base[..slash];
        if lhs.starts_with('[') && lhs.ends_with(']') && is_single_bracket_group(lhs) {
            (lhs, Some(parse_candidate_modifier(&base[slash + 1..])?))
        } else {
            (base, None)
        }
    } else {
        (base, None)
    };
    if arb_base.starts_with('[') && arb_base.ends_with(']') && is_single_bracket_group(arb_base) {
        let inner = &arb_base[1..arb_base.len() - 1];
        let (prop, val) = inner.split_once(':')?;
        let prop = prop.trim_ascii();
        if prop.is_empty()
            || !matches!(prop.as_bytes()[0], b'-' | b'a'..=b'z')
            || val.is_empty()
            || zenui_css::lexer::has_top_level_semicolon(prop)
        {
            return None;
        }
        let decoded_val = decode_arbitrary_value(val);
        if zenui_css::lexer::has_top_level_semicolon(&decoded_val) {
            return None;
        }
        return Some((
            UtilityCandidate::ArbitraryProperty {
                property: prop.to_owned(),
                value: decoded_val,
                modifier: arb_modifier,
            },
            important,
        ));
    }

    // 普通/负值工具
    let (negative, body) = if let Some(rest) = base.strip_prefix('-') {
        if rest.is_empty() {
            return None;
        }
        (true, rest)
    } else {
        (false, base)
    };

    let (stem, modifier) = if let Some(slash) = rfind_top_level_slash(body) {
        let m = parse_candidate_modifier(&body[slash + 1..])?;
        (body[..slash].to_owned(), Some(m))
    } else {
        (body.to_owned(), None)
    };
    if zenui_css::lexer::has_top_level_semicolon(&stem) {
        return None;
    }
    // 同步校验尾部 `-[...]` / `-(...)` 任意值组中的顶层分号与自定义属性格式，保持独立 `parse_candidate` 与 `DesignSystem` 一致。
    if let Some(trailing) = trailing_arbitrary_value_group(&stem)
        && parse_candidate_value(trailing).is_none()
    {
        return None;
    }

    Some((
        UtilityCandidate::Utility {
            negative,
            full: body.to_owned(),
            stem,
            modifier,
        },
        important,
    ))
}

fn trailing_arbitrary_value_group(stem: &str) -> Option<&str> {
    if !(stem.ends_with(']') || stem.ends_with(')')) {
        return None;
    }
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in stem.char_indices() {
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
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '-' if bracket_depth == 0 && paren_depth == 0 && brace_depth == 0 => {
                let rest = &stem[idx + 1..];
                if (rest.starts_with('[') && is_single_bracket_group(rest))
                    || (rest.starts_with('(') && is_single_paren_group(rest))
                {
                    return Some(rest);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_candidate_modifier(mod_raw: &str) -> Option<CandidateModifier> {
    if mod_raw.is_empty() {
        return None;
    }
    if mod_raw.starts_with('[') && mod_raw.ends_with(']') && is_single_bracket_group(mod_raw) {
        let value = decode_arbitrary_value(&mod_raw[1..mod_raw.len() - 1]);
        if value.trim_ascii().is_empty() || zenui_css::lexer::has_top_level_semicolon(&value) {
            return None;
        }
        Some(CandidateModifier {
            arbitrary: true,
            value,
        })
    } else if mod_raw.starts_with('(') && mod_raw.ends_with(')') && is_single_paren_group(mod_raw) {
        let inner = &mod_raw[1..mod_raw.len() - 1];
        if !is_valid_custom_prop_ident(inner) {
            return None;
        }
        Some(CandidateModifier {
            arbitrary: true,
            value: format!("var({inner})"),
        })
    } else {
        if !is_valid_named_value(mod_raw) {
            return None;
        }
        Some(CandidateModifier {
            arbitrary: false,
            value: mod_raw.to_owned(),
        })
    }
}
