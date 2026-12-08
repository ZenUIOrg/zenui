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
    /// 任意属性声明，例如 `[--foo:1]`、`[color:red]`、`[--sheen:oklch(1_0_0/0.35)]`。
    ArbitraryProperty {
        /// CSS 属性名。
        property: String,
        /// 解码后的 CSS 值文本。
        value: String,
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

/// 在顶层从右向左查找最后一个 `/` 分隔符（忽略 `[...]`、`(...)` 与引号内部）。
fn rfind_top_level_slash(input: &str) -> Option<usize> {
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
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
            '/' if bracket_depth == 0 && paren_depth == 0 => found = Some(idx),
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

/// 解码 Tailwind 任意值/任意选择器中的下划线约定：
///
/// 未转义且不在引号、`url(...)` 或 `var(--name)`/`theme(--name)` 自定义属性名内的 `_` 还原为空格，`\_` 还原为 `_`。
pub fn decode_arbitrary_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;
    let mut fn_stack: Vec<DecodeFnCtx> = Vec::new();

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
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .map_or(0, |pos| pos + 1);
            let fn_name = &out[ident_start..];
            let ctx = if fn_name.eq_ignore_ascii_case("url") {
                DecodeFnCtx::Url
            } else if fn_name.eq_ignore_ascii_case("var") || fn_name.eq_ignore_ascii_case("theme") {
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
        if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '_' {
            out.push('_');
            i += 2;
            continue;
        }
        if ch == '_' {
            let preserve = fn_stack.contains(&DecodeFnCtx::Url)
                || matches!(fn_stack.last(), Some(DecodeFnCtx::VarIdent));
            out.push(if preserve { '_' } else { ' ' });
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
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
    if raw.is_empty() || depth > MAX_COMPOUND_DEPTH {
        return None;
    }

    // 1. 任意变体 `[...]`
    if raw.starts_with('[') && raw.ends_with(']') && is_single_bracket_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if inner.is_empty() {
            return None;
        }
        let selector = decode_arbitrary_value(inner);
        if selector.trim().is_empty() {
            return None;
        }
        return Some(Variant::Arbitrary {
            selector,
            relative: relative_ctx,
        });
    }

    // 2. 拆分顶层 `/modifier`
    let (base, modifier) = if let Some(slash) = rfind_top_level_slash(raw) {
        let mod_raw = &raw[slash + 1..];
        if mod_raw.is_empty() {
            return None;
        }
        let m = if mod_raw.starts_with('[')
            && mod_raw.ends_with(']')
            && is_single_bracket_group(mod_raw)
        {
            let value = decode_arbitrary_value(&mod_raw[1..mod_raw.len() - 1]);
            if value.trim().is_empty() {
                return None;
            }
            VariantModifier {
                arbitrary: true,
                value,
            }
        } else {
            VariantModifier {
                arbitrary: false,
                value: mod_raw.to_owned(),
            }
        };
        (&raw[..slash], Some(m))
    } else {
        (raw, None)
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
        if value.trim().is_empty() {
            return None;
        }
        Some(VariantValue {
            kind: VariantValueKind::Arbitrary,
            value,
        })
    } else {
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
            return Some(CandidateValue::Arbitrary {
                value: decode_arbitrary_value(rest),
                data_type: Some(dtype.to_owned()),
            });
        }
        return Some(CandidateValue::Arbitrary {
            value: decode_arbitrary_value(inner),
            data_type: None,
        });
    }
    if raw.starts_with('(') && raw.ends_with(')') {
        let inner = &raw[1..raw.len() - 1];
        if inner.starts_with("--") {
            return Some(CandidateValue::Arbitrary {
                value: format!("var({inner})"),
                data_type: None,
            });
        }
        if let Some((dtype, var_name)) = inner.split_once(':')
            && !dtype.is_empty()
            && var_name.starts_with("--")
        {
            return Some(CandidateValue::Arbitrary {
                value: format!("var({var_name})"),
                data_type: Some(dtype.to_owned()),
            });
        }
        return None;
    }
    Some(CandidateValue::Named(raw.to_owned()))
}

/// 解析一整条 Tailwind 候选类名（变体链 + `!important` + 工具主体）。
///
/// 任一变体非法、超出深度/层数上限或主体为空时返回 `None`。
pub fn parse_candidate(registry: &VariantRegistry, raw: &str) -> Option<Candidate> {
    if raw.is_empty() || raw.bytes().any(|b| b.is_ascii_whitespace()) {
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

    // 任意属性 `[prop:val]`
    if base.starts_with('[') && base.ends_with(']') && is_single_bracket_group(base) {
        let inner = &base[1..base.len() - 1];
        let (prop, val) = inner.split_once(':')?;
        let prop = prop.trim();
        if prop.is_empty() || val.is_empty() {
            return None;
        }
        return Some((
            UtilityCandidate::ArbitraryProperty {
                property: prop.to_owned(),
                value: decode_arbitrary_value(val),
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
        let mod_raw = &body[slash + 1..];
        if mod_raw.is_empty() {
            return None;
        }
        let m = if mod_raw.starts_with('[')
            && mod_raw.ends_with(']')
            && is_single_bracket_group(mod_raw)
        {
            CandidateModifier {
                arbitrary: true,
                value: decode_arbitrary_value(&mod_raw[1..mod_raw.len() - 1]),
            }
        } else if mod_raw.starts_with('(') && mod_raw.ends_with(')') {
            let inner = &mod_raw[1..mod_raw.len() - 1];
            if !inner.starts_with("--") {
                return None;
            }
            CandidateModifier {
                arbitrary: true,
                value: format!("var({inner})"),
            }
        } else {
            CandidateModifier {
                arbitrary: false,
                value: mod_raw.to_owned(),
            }
        };
        (body[..slash].to_owned(), Some(m))
    } else {
        (body.to_owned(), None)
    };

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
