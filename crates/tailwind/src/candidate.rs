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

use std::borrow::Cow;
use std::sync::Arc;

use crate::ecma::trim_js;
use crate::order::{Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind};
use crate::tables::variant_order::VariantKind;
use crate::value_ast::{FlatValueAst, FlatValueNode, UnmatchedCloseParen};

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
    /// 变体链（按书写顺序，从外到内；如 `md:hover:p-4` 存为 `[md, hover]`）。
    ///
    /// 注意 `DesignSystem::parse_candidate` 为对齐 Tailwind 4.3.5 `variant_cache` 插入顺序与短路语义，
    /// 内部按右→左解析后再反转为书写顺序；下沉阶段按 Tailwind `applyVariant` 语义自外向内顺序展开。
    pub variants: Vec<Variant>,
    /// 工具主体。
    pub utility: UtilityCandidate,
    /// 是否携带 `!important`（前置 `!` 或后置 `!`）。
    pub important: bool,
}

/// 对齐 Tailwind 4.3.5 `xt()` 256 槽分隔符栈上限，防止对抗性深层嵌套在解析期耗尽栈或触发二次路径。
const MAX_DELIMITER_DEPTH: usize = 256;

/// 检查候选或变体片段中的 `[...]`、`(...)`、`{...}` 与引号是否严格配对闭合且不超过嵌套深度上限，
/// 拒绝多余闭括号（如 `data-open]]:p-4`、`p-4]`、`hover):p-4`、`p-[10px]]`）或错配括号。
///
/// 相比 Tailwind 4.3.5 `xt()` 会放行未闭合引号（`w-[a"b]`）、未闭合 `{`（`w-[a{b]`）与尾随 `\`
/// （`w-[a\]`）并产出损坏 CSS，此处刻意保持闭默认严格闭合（同时仍允许配对嵌套在 `(...)`/`[...]`
/// 内的 `{...}`，如 `w-[var(--a,{b})]`、`[--x:({a:1})]`）。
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
            '[' => {
                if stack.len() >= MAX_DELIMITER_DEPTH {
                    return false;
                }
                stack.push(']');
            }
            '(' => {
                if stack.len() >= MAX_DELIMITER_DEPTH {
                    return false;
                }
                stack.push(')');
            }
            '{' => {
                if stack.len() >= MAX_DELIMITER_DEPTH {
                    return false;
                }
                stack.push('}');
            }
            ']' | ')' | '}' if stack.pop() != Some(ch) => return false,
            _ => {}
        }
    }
    stack.is_empty() && quote.is_none() && !escaped
}

/// 检查文本中是否存在未被 `(...)`/`[...]` 包裹、未被引号或反斜杠转义的顶层 `{` 或 `}`
/// （对应 Tailwind 4.3.5 `isValidArbitrary` 对顶层花括号的拒绝规则；与 `xt()` 一致不剥离 CSS 注释，
/// 注释内跨引号隐藏的 `}` 如 `[color:/*"*/}/*"*/]` 留待 `CapabilityMatrix::CURRENT` 词法闭默认拒绝）。
fn has_top_level_braces(input: &str) -> bool {
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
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
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '{' | '}' if bracket_depth == 0 && paren_depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// 与 Tailwind 4.3.5 `IS_VALID_NAMED_VALUE = /^[a-zA-Z0-9_.%-]+$/` 一致的命名值与修饰符字符集。
pub(crate) fn is_valid_named_value(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'%' | b'-'))
}

/// 与 Tailwind 4.3.5 `isPositiveInteger`（`Number.isInteger(n) && n >= 0 && String(n) === s`）一致：
/// 接受 `"0"` 及全部满足 IEEE-754 `f64` 最短十进制无指数往返的非负规范整数（含 `100000000000000000000` 等 `< 1e21` 的大整数），
/// 拒绝 `"01"`、`"-1"`、`"9007199254740993"`、`"99999999999999990000"` 及 `>= 1e21`（JS 输出科学计数法）。
pub(crate) fn is_canonical_non_negative_int(s: &str) -> bool {
    if s == "0" {
        return true;
    }
    let bytes = s.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 21
        || !matches!(bytes[0], b'1'..=b'9')
        || !bytes[1..].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let Ok(f) = s.parse::<f64>() else {
        return false;
    };
    f.is_finite() && (0.0..1e21).contains(&f) && f.fract() == 0.0 && format!("{f}") == s
}

/// Tailwind 4.3.5 任意值显式数据类型前缀（`/^[a-z-]+$/`）。
fn is_valid_data_type_hint(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b == b'-' || b.is_ascii_lowercase())
}

/// 命名工具主干字符集（允许 `@container` 等前导 `@`，其余须全部落入 Tailwind 命名值字符集）。
fn is_valid_named_utility_stem(s: &str) -> bool {
    let rest = s.strip_prefix('@').unwrap_or(s);
    is_valid_named_value(rest)
}

/// 判断选择器文本中是否存在位于引号与反斜杠转义之外的真实 CSS 嵌套 `&` 符号。
pub(crate) fn has_unquoted_amp(s: &str) -> bool {
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for b in s.bytes() {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'&' => return true,
            _ => {}
        }
    }
    false
}

/// 与 Tailwind 4.3.5 `parseVariant` 一致地归一化任意变体选择器：
/// - 以 `@` 开头保持原样（`relative = false`）；
/// - 以 `>`/`+`/`~` 开头的相对选择器保持原样并标 `relative = true`；
/// - 不含未引用 `&` 的普通选择器包裹为 `&:is(<sel>)`，使 `[.foo]` 与 `[&:is(.foo)]` 排序键等价且不丢失类作用域。
fn normalize_arbitrary_variant_selector(selector: String) -> (String, bool) {
    if selector.starts_with('@') {
        return (selector, false);
    }
    if selector.starts_with(['>', '+', '~']) {
        return (selector, true);
    }
    if !has_unquoted_amp(&selector) {
        return (format!("&:is({selector})"), false);
    }
    (selector, false)
}

/// 在顶层按分隔符 `sep` 切分字符串，使用与 Tailwind 4.3.5 `segment()` 一致的匹配括号栈，
/// 忽略 `[...]`、`(...)`、`{...}` 与引号内的分隔符。
pub fn split_top_level(input: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut stack: Vec<char> = Vec::new();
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
        if ch == sep && stack.is_empty() {
            parts.push(&input[start..idx]);
            start = idx + ch.len_utf8();
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' | '"' => quote = Some(ch),
            '[' => stack.push(']'),
            '(' => stack.push(')'),
            '{' => stack.push('}'),
            ']' | ')' | '}' if stack.last() == Some(&ch) => {
                stack.pop();
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

fn decode_underscores(s: &str, skip_underscore: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'_') {
            out.push('_');
            chars.next();
        } else if c == '_' && !skip_underscore {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// 对应 Tailwind 4.3.5 `rr(ast)` 的非递归迭代实现：精确小写匹配 `url`/`var`/`theme`（含 `_*` 前缀），
/// 仅在 `var`/`theme` 首子节点为 `Word` 时保留其未转义 `_`。
fn decode_value_ast(ast: &mut FlatValueAst) {
    let mut work: Vec<(usize, bool)> = ast.roots.iter().rev().map(|&id| (id, false)).collect();
    while let Some((id, skip_underscore)) = work.pop() {
        enum Action {
            Done,
            Children(Vec<(usize, bool)>),
        }
        let action = match &mut ast.nodes[id] {
            FlatValueNode::Word(s) => {
                *s = decode_underscores(s, skip_underscore);
                Action::Done
            }
            FlatValueNode::Separator(s) => {
                *s = decode_underscores(s, false);
                Action::Done
            }
            FlatValueNode::Function {
                value, children, ..
            } => {
                let is_url = value == "url" || value.ends_with("_url");
                let is_var_or_theme = value == "var"
                    || value.ends_with("_var")
                    || value == "theme"
                    || value.ends_with("_theme");
                *value = decode_underscores(value, false);
                if is_url {
                    Action::Done
                } else if is_var_or_theme {
                    let child_ids: Vec<usize> = children.clone();
                    Action::Children(
                        child_ids
                            .into_iter()
                            .enumerate()
                            .map(|(idx, cid)| (cid, idx == 0))
                            .collect(),
                    )
                } else {
                    Action::Children(children.iter().map(|&cid| (cid, false)).collect())
                }
            }
        };
        if let Action::Children(next) = action {
            for (cid, maybe_skip_word) in next.into_iter().rev() {
                let skip = maybe_skip_word && matches!(ast.nodes[cid], FlatValueNode::Word(_));
                work.push((cid, skip));
            }
        }
    }
}

/// 解码 Tailwind 任意值/任意选择器中的下划线约定：
///
/// 对所有括号平衡输入与 Tailwind 4.3.5 `decodeArbitraryValue`（`ir(e)`）完全一致：不含 `(`
/// 时直接走 `decode_underscores` 保留字面 `\r\n`；含 `(` 时经 `FlatValueAst` 解析（同步把
/// `\r\n` 规范化为 `\n`），除小写 `url(...)`（及 `*_url(...)`）整段参数与小写
/// `var(...)`/`theme(...)`（及 `*_var(...)`/`*_theme(...)`）首个 word 子节点外，其余位置
/// （含引号字符串内部）将未转义 `_` 还原为空格、将 `\_` 还原为 `_`，再对数学函数执行
/// 运算符空白规范化。直接调用本函数并传入未配对的 `)` 时采用无损
/// `UnmatchedCloseParen::KeepAsWord` 保留该段文本。
pub fn decode_arbitrary_value(raw: &str) -> String {
    if !raw.contains('(') {
        return decode_underscores(raw, false);
    }
    let mut ast = FlatValueAst::parse(raw, UnmatchedCloseParen::KeepAsWord);
    decode_value_ast(&mut ast);
    let mut out = String::with_capacity(raw.len());
    ast.serialize_into(&mut out);
    normalize_math_operators(&out)
}

/// 1:1 移植 Tailwind 4.3.5 `addWhitespaceAroundMathOperators`（`ae()`）：
/// 在全部 19 个 CSS 数学函数及纯分组括号内部为二元 `+`/`-`/`*`/`/` 与逗号补齐空白，
/// 复用 ECMA-262 `trimEnd` 与双游标数值/单位词尾状态机，保留一元负号、科学计数法及
/// 非数学函数（如 `var()`/`url()`）内部原样。
pub(crate) fn normalize_math_operators(input: &str) -> String {
    let math_fns = crate::compile_util::infer::MATH_FUNCTION_NAMES;
    if !math_fns.iter().any(|&name| input.contains(name)) {
        return input.to_owned();
    }

    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut out = String::with_capacity(input.len() + 8);
    let mut math_stack: Vec<bool> = Vec::new();
    let mut num_unit_end: Option<usize> = None;
    let mut prev_num_unit_end: Option<usize> = None;

    for (n, &(byte_idx, ch)) in chars.iter().enumerate() {
        if ch.is_ascii_digit()
            || (num_unit_end.is_some() && (ch == '%' || ch.is_ascii_alphabetic()))
        {
            num_unit_end = Some(n);
        } else {
            prev_num_unit_end = num_unit_end;
            num_unit_end = None;
        }

        let in_math = math_stack.last().copied().unwrap_or(false);
        if ch == '(' {
            out.push('(');
            let mut fn_start = n;
            for p in (0..n).rev() {
                let c = chars[p].1;
                if c.is_ascii_digit() || c.is_ascii_lowercase() {
                    fn_start = p;
                } else {
                    break;
                }
            }
            let fn_name = &input[chars[fn_start].0..byte_idx];
            if math_fns.contains(&fn_name) || (in_math && fn_name.is_empty()) {
                math_stack.push(true);
            } else {
                math_stack.push(false);
            }
        } else if ch == ')' {
            out.push(')');
            math_stack.pop();
        } else if ch == ',' && in_math {
            out.push_str(", ");
        } else if ch == ' ' && in_math && out.ends_with(' ') {
            continue;
        } else if in_math && matches!(ch, '+' | '*' | '/' | '-') {
            let trimmed = crate::ecma::trim_js_end(&out);
            let mut rev = trimmed.chars().rev();
            let prev = rev.next();
            let prev2 = rev.next();
            let next = chars.get(n + 1).map(|&(_, c)| c);
            if (matches!(prev, Some('e' | 'E')) && prev2.is_some_and(|c| c.is_ascii_digit()))
                || matches!(prev, Some('+' | '*' | '/' | '-' | '(' | ','))
            {
                out.push(ch);
            } else if n > 0 && chars[n - 1].1 == ' ' {
                out.push(ch);
                out.push(' ');
            } else if prev.is_some_and(|c| c.is_ascii_digit() || c == ')')
                || next
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '(' | '+' | '*' | '/' | '-'))
                || prev_num_unit_end.is_some_and(|idx| idx + 1 == n)
            {
                out.push(' ');
                out.push(ch);
                out.push(' ');
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// 解析一条 Tailwind 变体（对应 `DesignSystem.parseVariant`）。
pub fn parse_variant(registry: &VariantRegistry, raw: &str) -> Option<Variant> {
    parse_variant_uncached(registry, raw, 0)
}

fn parse_variant_uncached(registry: &VariantRegistry, raw: &str, depth: usize) -> Option<Variant> {
    parse_variant_with_resolver(registry, raw, depth, &mut |reg, inner_raw, inner_depth| {
        parse_variant_uncached(reg, inner_raw, inner_depth).map(Arc::new)
    })
}

/// 1:1 移植 Tailwind 4.3.5 `pi()`（`findRoots`）：按完整名 → 右向左 `-` 切分 → 前导 `@` 顺序
/// 枚举 `base` 在 `registry` 中命中的 `(root, value_opt)` 候选切分。
fn collect_variant_root_splits<'a>(
    registry: &VariantRegistry,
    base: &'a str,
) -> Vec<(&'a str, Option<&'a str>)> {
    let mut out = Vec::new();
    if registry.get(base).is_some() {
        out.push((base, None));
    }
    let mut search_end = base.len();
    while let Some(r) = base[..search_end].rfind('-') {
        if r == 0 {
            break;
        }
        let root = &base[..r];
        if registry.get(root).is_some() {
            let val = &base[r + 1..];
            if val.is_empty() || (root == "@" && registry.get("@").is_some()) {
                break;
            }
            out.push((root, Some(val)));
        }
        search_end = r;
    }
    if let Some(rest) = base.strip_prefix('@')
        && !rest.is_empty()
        && registry.get("@").is_some()
    {
        out.push(("@", Some(rest)));
    }
    out
}

/// 1:1 移植 Tailwind 4.3.5 `lr()`（变体修饰符解析）：仅在分派到具体功能/复合变体后按需调用，
/// 避免在复合变体递归缓存内层变体前因外层非法 modifier 提前短路。
fn parse_variant_modifier(mod_raw: &str) -> Option<VariantModifier> {
    if mod_raw.is_empty() {
        return None;
    }
    if mod_raw.starts_with('[') && mod_raw.ends_with(']') && is_single_bracket_group(mod_raw) {
        let inner = &mod_raw[1..mod_raw.len() - 1];
        if inner.is_empty() || !has_balanced_delimiters(inner) {
            return None;
        }
        let value = decode_arbitrary_value(inner);
        if trim_js(&value).is_empty()
            || has_top_level_braces(&value)
            || zenui_css::lexer::has_top_level_semicolon(&value)
        {
            return None;
        }
        Some(VariantModifier {
            arbitrary: true,
            value,
        })
    } else if mod_raw.starts_with('(') && mod_raw.ends_with(')') && is_single_paren_group(mod_raw) {
        let inner = &mod_raw[1..mod_raw.len() - 1];
        let value = parse_custom_prop_shorthand_payload(inner)?;
        Some(VariantModifier {
            arbitrary: true,
            value,
        })
    } else {
        if !is_valid_named_value(mod_raw) {
            return None;
        }
        Some(VariantModifier {
            arbitrary: false,
            value: mod_raw.to_owned(),
        })
    }
}

fn parse_bracket_variant_value(raw: &str) -> Option<VariantValue> {
    if !is_single_bracket_group(raw) {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    if inner.is_empty() || !has_balanced_delimiters(inner) {
        return None;
    }
    let value = decode_arbitrary_value(inner);
    if trim_js(&value).is_empty()
        || has_top_level_braces(&value)
        || zenui_css::lexer::has_top_level_semicolon(&value)
    {
        return None;
    }
    Some(VariantValue {
        kind: VariantValueKind::Arbitrary,
        value,
    })
}

fn parse_paren_variant_value(raw: &str) -> Option<VariantValue> {
    if !is_single_paren_group(raw) {
        return None;
    }
    // 对齐 Tailwind 4.3.5 `ci()` 变体圆括号 CSS 变量简写（如 `supports-(--foo)`、`nth-(--foo)`）：
    // 先校验括号平衡与下划线解码，再校验 `--` 前缀并包装为 `var(...)`。
    let inner = &raw[1..raw.len() - 1];
    if inner.is_empty() || !has_balanced_delimiters(inner) {
        return None;
    }
    let decoded = decode_arbitrary_value(inner);
    if trim_js(&decoded).is_empty()
        || !decoded.starts_with("--")
        || has_top_level_braces(&decoded)
        || zenui_css::lexer::has_top_level_semicolon(&decoded)
    {
        return None;
    }
    Some(VariantValue {
        kind: VariantValueKind::Arbitrary,
        value: format!("var({decoded})"),
    })
}

/// 1:1 移植 Tailwind 4.3.5 `ci()`：解析一条变体，并通过 `resolve_inner` 回调递归解析复合变体的
/// 内层变体（供 `DesignSystem` 共享缓存 `Arc<Variant>` 并与上游缓存插入顺序逐项同构）。
pub(crate) fn parse_variant_with_resolver<F>(
    registry: &VariantRegistry,
    raw: &str,
    depth: usize,
    resolve_inner: &mut F,
) -> Option<Variant>
where
    F: FnMut(&VariantRegistry, &str, usize) -> Option<Arc<Variant>>,
{
    if raw.is_empty() || depth > MAX_COMPOUND_DEPTH {
        return None;
    }

    // 1. 任意变体 `[...]`
    if raw.starts_with('[') && raw.ends_with(']') && is_single_bracket_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if inner.is_empty() || !has_balanced_delimiters(inner) {
            return None;
        }
        let decoded = decode_arbitrary_value(inner);
        if trim_js(&decoded).is_empty()
            || (decoded.starts_with('@') && decoded.contains('&'))
            || has_top_level_braces(&decoded)
            || zenui_css::lexer::has_top_level_semicolon_or_unclosed(&decoded)
        {
            return None;
        }
        let (selector, relative) = normalize_arbitrary_variant_selector(decoded);
        return Some(Variant::Arbitrary { selector, relative });
    }

    // 2. 用与 Tailwind `F(e, "/")` 一致的匹配括号栈切分顶层 `/modifier`（不提前校验 `mod_raw`）
    let slash_parts = split_top_level(raw, '/');
    if slash_parts.len() > 2 {
        return None;
    }
    let base = slash_parts[0];
    let mod_raw_opt = slash_parts.get(1).copied();

    // 3. 按 `pi()` 顺序遍历注册表命中根，严格保持 static / functional / compound 阶段边界
    for (root, val_opt) in collect_variant_root_splits(registry, base) {
        let kind = registry.get(root)?.kind;
        match kind {
            VariantKind::Static => {
                return (val_opt.is_none() && mod_raw_opt.is_none()).then(|| Variant::Static {
                    root: root.to_owned(),
                });
            }
            VariantKind::Functional => {
                let modifier = match mod_raw_opt {
                    None => None,
                    Some(m) => Some(parse_variant_modifier(m)?),
                };
                let Some(val_raw) = val_opt else {
                    return Some(Variant::Functional {
                        root: root.to_owned(),
                        value: None,
                        modifier,
                    });
                };
                if val_raw.ends_with(']') {
                    if !val_raw.starts_with('[') {
                        continue;
                    }
                    let val = parse_bracket_variant_value(val_raw)?;
                    return Some(Variant::Functional {
                        root: root.to_owned(),
                        value: Some(val),
                        modifier,
                    });
                }
                if val_raw.ends_with(')') {
                    if !val_raw.starts_with('(') {
                        continue;
                    }
                    let val = parse_paren_variant_value(val_raw)?;
                    return Some(Variant::Functional {
                        root: root.to_owned(),
                        value: Some(val),
                        modifier,
                    });
                }
                if !is_valid_named_value(val_raw) {
                    continue;
                }
                return Some(Variant::Functional {
                    root: root.to_owned(),
                    value: Some(VariantValue {
                        kind: VariantValueKind::Named,
                        value: val_raw.to_owned(),
                    }),
                    modifier,
                });
            }
            VariantKind::Compound => {
                let inner_base = val_opt?;
                // 对齐 Tailwind `ci()` 的 JS 真值透传：`not`/`has`/`in` 仅当 `mod_raw` 非空时
                // 拼入内层；空后缀（如 `not-[.x]/`）不透传，先递归缓存内层再因 `lr("")` 失败。
                let (inner_raw, remaining_mod): (Cow<'_, str>, Option<&str>) = if let Some(m) =
                    mod_raw_opt
                    && !m.is_empty()
                    && matches!(root, "not" | "has" | "in")
                {
                    (Cow::Owned(format!("{inner_base}/{m}")), None)
                } else {
                    (Cow::Borrowed(inner_base), mod_raw_opt)
                };
                let inner = resolve_inner(registry, &inner_raw, depth + 1)?;
                if !registry.compounds_with(root, &inner) {
                    return None;
                }
                let modifier = match remaining_mod {
                    None => None,
                    Some(m) => Some(parse_variant_modifier(m)?),
                };
                return Some(Variant::Compound {
                    root: root.to_owned(),
                    variant: inner,
                    modifier,
                });
            }
        }
    }

    None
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

fn find_top_level_char(input: &str, target: char) -> Option<usize> {
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;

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
            c if c == target && bracket_depth == 0 && paren_depth == 0 && brace_depth == 0 => {
                return Some(idx);
            }
            _ => {}
        }
    }
    None
}

fn is_valid_custom_prop_ident(s: &str) -> bool {
    let Ok(tokens) = zenui_css::lexer::tokenize(s) else {
        return false;
    };
    let is_custom_ident = |tok: &zenui_css::lexer::SpannedToken| {
        tok.span.offset == 0
            && matches!(
                &tok.token,
                zenui_css::lexer::CssToken::Ident(id) if id.starts_with("--") && id.len() > 2
            )
    };
    match tokens.as_slice() {
        [tok] => is_custom_ident(tok) && tok.span.len == s.len(),
        // 允许变量名后紧跟合法 CSS 空白（如 `p-(--x )`、`p-(--x , 1rem)`），同时拒绝注释缝隙或多 token。
        [tok, ws] => {
            is_custom_ident(tok)
                && matches!(ws.token, zenui_css::lexer::CssToken::Whitespace)
                && ws.span.offset == tok.span.len
                && ws.span.offset + ws.span.len == s.len()
        }
        _ => false,
    }
}

/// 解析 Tailwind 4 CSS 自定义属性简写主体（`--var` 或 `--var,fallback`），校验首参为合法自定义属性
/// 且不含顶层花括号、顶层分号或失配括号，再按 `var(<payload>)` 执行任意值解码（保留变量名下划线、解码回退值下划线）。
fn parse_custom_prop_shorthand_payload(payload: &str) -> Option<String> {
    if !payload.starts_with("--")
        || !has_balanced_delimiters(payload)
        || has_top_level_braces(payload)
        || zenui_css::lexer::has_top_level_semicolon(payload)
    {
        return None;
    }
    let name_part = match find_top_level_char(payload, ',') {
        Some(comma) => &payload[..comma],
        None => payload,
    };
    if !is_valid_custom_prop_ident(name_part) {
        return None;
    }
    Some(decode_arbitrary_value(&format!("var({payload})")))
}

/// 解析候选的值部分：`[...]`、`[type:...]`、`(--var[,fallback])`、`(type:--var[,fallback])` 或普通命名值。
pub fn parse_candidate_value(raw: &str) -> Option<CandidateValue> {
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('[') && raw.ends_with(']') && is_single_bracket_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        if inner.is_empty() || !has_balanced_delimiters(inner) {
            return None;
        }
        let decoded = decode_arbitrary_value(inner);
        if has_top_level_braces(&decoded) || zenui_css::lexer::has_top_level_semicolon(&decoded) {
            return None;
        }
        // 与 Tailwind 4.3.5 `parseCandidate` 一致：自左向右仅跨 `[a-z-]` 扫描首个 `:` 作为显式数据类型提示；
        // 拒绝前导空提示（如 `[:x]`）、空提示值或纯空白值（如 `[length:]`、`[length:_]`、`[_]`），
        // 同时保留非提示前缀（如 `[foo.bar:baz]`）按普通任意值透传。
        let mut data_type: Option<&str> = None;
        let mut value_slice: &str = &decoded;
        for (idx, b) in decoded.bytes().enumerate() {
            if b == b':' {
                data_type = Some(&decoded[..idx]);
                value_slice = &decoded[idx + 1..];
                break;
            }
            if !(b == b'-' || b.is_ascii_lowercase()) {
                break;
            }
        }
        if trim_js(value_slice).is_empty() || data_type == Some("") {
            return None;
        }
        return Some(CandidateValue::Arbitrary {
            value: value_slice.to_owned(),
            data_type: data_type.map(str::to_owned),
        });
    }
    if raw.starts_with('(') && raw.ends_with(')') && is_single_paren_group(raw) {
        let inner = &raw[1..raw.len() - 1];
        let parts = split_top_level(inner, ':');
        let (data_type, payload) = match parts.as_slice() {
            [only] => (None, *only),
            [dtype, payload] => {
                if !is_valid_data_type_hint(dtype) {
                    return None;
                }
                (Some((*dtype).to_owned()), *payload)
            }
            _ => return None,
        };
        let value = parse_custom_prop_shorthand_payload(payload)?;
        return Some(CandidateValue::Arbitrary { value, data_type });
    }
    if !is_valid_named_value(raw) {
        return None;
    }
    Some(CandidateValue::Named(raw.to_owned()))
}

/// 解析一整条 Tailwind 候选类名（变体链 + `!important` + 工具主体）。
///
/// 任一变体非法、超出深度/层数上限或主体为空时返回 `None`。
pub fn parse_candidate(registry: &VariantRegistry, raw: &str) -> Option<Candidate> {
    if raw.is_empty() {
        return None;
    }
    let parts = split_top_level(raw, ':');
    let (&base_raw, variant_strs) = parts.split_last()?;
    if variant_strs.len() > MAX_VARIANT_STACK {
        return None;
    }

    let mut variants = Vec::with_capacity(variant_strs.len());
    for &v_str in variant_strs.iter().rev() {
        variants.push(parse_variant(registry, v_str)?);
    }
    variants.reverse();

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
    if base_raw.is_empty() || !has_balanced_delimiters(base_raw) {
        return None;
    }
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

    // 用匹配括号栈统一拆分顶层 `/modifier`（拒绝双顶层 `/`）
    let slash_parts = split_top_level(base, '/');
    if slash_parts.len() > 2 {
        return None;
    }
    let lhs = slash_parts[0];
    let mod_raw_opt = slash_parts.get(1).copied();

    // 任意属性 `[prop:val]` 或带透明度修饰符的 `[prop:val]/50`
    if lhs.starts_with('[') && lhs.ends_with(']') && is_single_bracket_group(lhs) {
        let arb_modifier = match mod_raw_opt {
            None => None,
            Some(m) => Some(parse_candidate_modifier(m)?),
        };
        let inner = &lhs[1..lhs.len() - 1];
        let (prop, val) = inner.split_once(':')?;
        if prop.is_empty()
            || !matches!(prop.as_bytes()[0], b'-' | b'a'..=b'z')
            || val.is_empty()
            || !has_balanced_delimiters(prop)
            || !has_balanced_delimiters(val)
            || has_top_level_braces(prop)
            || zenui_css::lexer::has_top_level_semicolon(prop)
        {
            return None;
        }
        let decoded_val = decode_arbitrary_value(val);
        if has_top_level_braces(&decoded_val)
            || zenui_css::lexer::has_top_level_semicolon(&decoded_val)
        {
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

    let stem = if negative {
        lhs.strip_prefix('-')?.to_owned()
    } else {
        lhs.to_owned()
    };
    let modifier = match mod_raw_opt {
        None => None,
        Some(m) => Some(parse_candidate_modifier(m)?),
    };
    if zenui_css::lexer::has_top_level_semicolon(&stem) {
        return None;
    }
    // 同步校验尾部 `-[...]` / `-(...)` 任意值组及其前缀，以及纯命名工具主干的 ASCII 字符集。
    if let Some(trailing) = trailing_arbitrary_value_group(&stem) {
        parse_candidate_value(trailing)?;
        let prefix = &stem[..stem.len() - trailing.len()];
        if !is_valid_named_utility_stem(prefix) {
            return None;
        }
    } else if !is_valid_named_utility_stem(&stem) {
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

pub(crate) fn trailing_arbitrary_value_group(stem: &str) -> Option<&str> {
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
        let inner = &mod_raw[1..mod_raw.len() - 1];
        if inner.is_empty() || !has_balanced_delimiters(inner) {
            return None;
        }
        let value = decode_arbitrary_value(inner);
        if trim_js(&value).is_empty()
            || has_top_level_braces(&value)
            || zenui_css::lexer::has_top_level_semicolon(&value)
        {
            return None;
        }
        Some(CandidateModifier {
            arbitrary: true,
            value,
        })
    } else if mod_raw.starts_with('(') && mod_raw.ends_with(')') && is_single_paren_group(mod_raw) {
        let inner = &mod_raw[1..mod_raw.len() - 1];
        let value = parse_custom_prop_shorthand_payload(inner)?;
        Some(CandidateModifier {
            arbitrary: true,
            value,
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

#[cfg(test)]
mod tests {
    use super::decode_arbitrary_value;

    #[test]
    fn decode_arbitrary_value_matches_tailwind_value_ast_rules() {
        for (raw, expected) in [
            ("var(--a_b(c_d)_e_f)", "var(--a b(c d) e f)"),
            ("URL(a_b.png)", "URL(a b.png)"),
            ("VAR(--a_b)", "VAR(--a b)"),
            ("THEME(colors.red.500_a)", "THEME(colors.red.500 a)"),
            ("a+url(a_b.png)", "a+url(a b.png)"),
            ("a+var(--a_b)", "a+var(--a b)"),
            ("foo_url(a_b.png)", "foo url(a_b.png)"),
            ("foo_var(--a_b,c_d)", "foo var(--a_b,c d)"),
            ("var(--a_b_c)", "var(--a_b_c)"),
            ("var(_--a_b_)", "var(_--a_b_)"),
            ("var(--a_b/_c_d)", "var(--a_b/ c d)"),
            ("var(--a_b:c_d)", "var(--a_b:c d)"),
            ("var('a_b')", "var('a_b')"),
            ("var(--a,'b_c')", "var(--a,'b c')"),
            ("url(a\\_b)", "url(a\\_b)"),
            ("var(--a\\_b)", "var(--a_b)"),
            ("'a_b'", "'a b'"),
            ("'a\\_b'", "'a_b'"),
        ] {
            assert_eq!(decode_arbitrary_value(raw), expected, "{raw}");
        }

        // 深层嵌套 `(`：直接调用 `decode_arbitrary_value` 全程迭代无栈溢出；
        // 候选解析在 `MAX_DELIMITER_DEPTH`（256）处拒绝超深嵌套。
        let deep_open = "(".repeat(25_000);
        assert_eq!(decode_arbitrary_value(&deep_open).len(), 25_000);
        let deep_balanced = format!("{}x{}", "f(".repeat(25_000), ")".repeat(25_000));
        assert_eq!(decode_arbitrary_value(&deep_balanced), deep_balanced);
        let at_limit = format!("w-[{}x{}]", "(".repeat(255), ")".repeat(255));
        let over_limit = format!("w-[{}x{}]", "(".repeat(256), ")".repeat(256));
        assert!(super::has_balanced_delimiters(&at_limit));
        assert!(!super::has_balanced_delimiters(&over_limit));
        assert!(
            crate::utility::DesignSystem::new()
                .parse_candidate(&format!("w-[{deep_balanced}]"))
                .is_none()
        );
    }

    #[test]
    fn decode_arbitrary_value_preserves_crlf_without_parens_and_normalizes_with_parens() {
        for (raw, expected) in [
            ("10px\r\n", "10px\r\n"),
            ("red\r\n", "red\r\n"),
            ("50%\r\n", "50%\r\n"),
            ("\"a\r\nb\"", "\"a\r\nb\""),
            ("a_b\r\nc", "a b\r\nc"),
            ("a\\_\r\nb", "a_\r\nb"),
            ("'a_b'", "'a b'"),
            ("a_\\\\__b", "a \\_ b"),
            ("10px\r", "10px\r"),
            ("calc(10px\r\n+1px)", "calc(10px\n + 1px)"),
            ("calc(10px\r\n+_1px)", "calc(10px\n+ 1px)"),
            ("calc(10px\r+1px)", "calc(10px\r + 1px)"),
            ("var(--a)\r\n", "var(--a)\n"),
            ("a\r\nb(c)", "a\nb(c)"),
            ("url(a_b\r\nc)", "url(a_b\nc)"),
        ] {
            assert_eq!(decode_arbitrary_value(raw), expected, "{raw:?}");
        }
    }

    #[test]
    fn rejects_unbalanced_bracket_values_and_post_split_arbitrary_properties() {
        for bad_val in ["[10px)]", "[a(b]", "[a\"b]", "[a\\]"] {
            assert!(
                super::parse_candidate_value(bad_val).is_none(),
                "direct parse_candidate_value must reject unbalanced `{bad_val}`"
            );
        }
        for bad_prop in [
            "[a(b:c):d]",
            "[a[b:c]:d]",
            "[--a(b:c):d]",
            "[--a[b:c]:d]",
            "[a\"b:c\":d]",
            "[a'b:c':d]",
            "[a{b:c}:d]",
            "[a\\:b:c]",
        ] {
            assert!(
                super::parse_candidate_utility(bad_prop).is_none(),
                "post-split unbalanced arbitrary property must be rejected: `{bad_prop}`"
            );
        }
    }
}
