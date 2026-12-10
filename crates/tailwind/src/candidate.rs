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

/// 对齐 Tailwind 4.3.5 `xt()` 256 槽分隔符栈上限，防止对抗性深层嵌套在解析期耗尽栈或触发二次路径。
const MAX_DELIMITER_DEPTH: usize = 256;

/// 检查候选或变体文本中的 `[...]`、`(...)`、`{...}` 与引号是否严格配对闭合且不超过嵌套深度上限，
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
/// （对应 Tailwind 4.3.5 `isValidArbitrary` 对顶层花括号的拒绝规则）。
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

/// 命名 `data-*`/`aria-*` 变体的合法属性名后缀字符集（不含 `.`、`%`、`=` 等非 CSS 属性标识符字符）。
fn is_valid_named_attr_suffix(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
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

/// 与 Tailwind 4.3.5 `parseVariant` 一致地归一化任意变体选择器：
/// - 以 `@` 开头保持原样（`relative = false`）；
/// - 以 `>`/`+`/`~` 开头的相对选择器保持原样并标 `relative = true`；
/// - 不含 `&` 的普通选择器包裹为 `&:is(<sel>)`，使 `[.foo]` 与 `[&:is(.foo)]` 排序键等价。
fn normalize_arbitrary_variant_selector(selector: String) -> (String, bool) {
    if selector.starts_with('@') {
        return (selector, false);
    }
    if selector.starts_with(['>', '+', '~']) {
        return (selector, true);
    }
    if !selector.contains('&') {
        return (format!("&:is({selector})"), false);
    }
    (selector, false)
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

/// 扁平索引存储的值词法节点，解析、解码、序列化与 `Drop` 全程迭代，杜绝任意深度嵌套引发栈溢出。
enum FlatValueNode {
    Word(String),
    Separator(String),
    Function {
        value: String,
        children: Vec<usize>,
        closed: bool,
    },
}

struct FlatValueAst {
    nodes: Vec<FlatValueNode>,
    roots: Vec<usize>,
}

fn is_css_ident_char(c: char) -> bool {
    !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

fn is_value_ast_separator(c: char) -> bool {
    matches!(c, ',' | ':' | '=' | '>' | '<' | '\n' | ' ' | '\t')
}

/// 对应 Tailwind 4.3.5 值词法树 `Y(e)`：按分隔符、引号、反斜杠转义与函数调用切分为扁平索引 AST。
fn parse_value_ast(raw: &str) -> FlatValueAst {
    let normalized = if raw.contains("\r\n") {
        std::borrow::Cow::Owned(raw.replace("\r\n", "\n"))
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    let chars: Vec<char> = normalized.chars().collect();
    let mut nodes: Vec<FlatValueNode> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut word = String::new();
    let mut i = 0;

    let push_node = |nodes: &mut Vec<FlatValueNode>,
                     roots: &mut Vec<usize>,
                     stack: &[usize],
                     node: FlatValueNode|
     -> usize {
        let id = nodes.len();
        nodes.push(node);
        if let Some(&parent) = stack.last() {
            if let FlatValueNode::Function { children, .. } = &mut nodes[parent] {
                children.push(id);
            }
        } else {
            roots.push(id);
        }
        id
    };

    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\\' => {
                word.push('\\');
                if let Some(&next) = chars.get(i + 1) {
                    word.push(next);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '/' => {
                if !word.is_empty() {
                    push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Word(std::mem::take(&mut word)),
                    );
                }
                push_node(
                    &mut nodes,
                    &mut roots,
                    &stack,
                    FlatValueNode::Word("/".to_owned()),
                );
                i += 1;
            }
            c if is_value_ast_separator(c) => {
                if !word.is_empty() {
                    push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Word(std::mem::take(&mut word)),
                    );
                }
                let start = i;
                i += 1;
                while i < chars.len() && is_value_ast_separator(chars[i]) {
                    i += 1;
                }
                let sep: String = chars[start..i].iter().collect();
                push_node(
                    &mut nodes,
                    &mut roots,
                    &stack,
                    FlatValueNode::Separator(sep),
                );
            }
            '\'' | '"' => {
                let q = ch;
                let start = i;
                let mut end = i;
                let mut j = i + 1;
                while j < chars.len() {
                    if chars[j] == '\\' {
                        j += 2;
                        continue;
                    }
                    if chars[j] == q {
                        end = j;
                        break;
                    }
                    j += 1;
                }
                for &c in &chars[start..=end] {
                    word.push(c);
                }
                i = end + 1;
            }
            '(' => {
                let fn_name = std::mem::take(&mut word);
                let id = push_node(
                    &mut nodes,
                    &mut roots,
                    &stack,
                    FlatValueNode::Function {
                        value: fn_name,
                        children: Vec::new(),
                        closed: false,
                    },
                );
                stack.push(id);
                i += 1;
            }
            ')' => {
                if !word.is_empty() {
                    push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Word(std::mem::take(&mut word)),
                    );
                }
                if let Some(id) = stack.pop() {
                    if let FlatValueNode::Function { closed, .. } = &mut nodes[id] {
                        *closed = true;
                    }
                } else {
                    push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Word(")".to_owned()),
                    );
                }
                i += 1;
            }
            _ => {
                word.push(ch);
                i += 1;
            }
        }
    }
    if !word.is_empty() {
        push_node(&mut nodes, &mut roots, &stack, FlatValueNode::Word(word));
    }
    FlatValueAst { nodes, roots }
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

fn serialize_value_ast(ast: &FlatValueAst, out: &mut String) {
    enum Step {
        Node(usize),
        CloseParen,
    }
    let mut work: Vec<Step> = ast.roots.iter().rev().map(|&id| Step::Node(id)).collect();
    while let Some(step) = work.pop() {
        match step {
            Step::CloseParen => out.push(')'),
            Step::Node(id) => match &ast.nodes[id] {
                FlatValueNode::Word(w) | FlatValueNode::Separator(w) => out.push_str(w),
                FlatValueNode::Function {
                    value,
                    children,
                    closed,
                } => {
                    out.push_str(value);
                    out.push('(');
                    if *closed {
                        work.push(Step::CloseParen);
                    }
                    for &cid in children.iter().rev() {
                        work.push(Step::Node(cid));
                    }
                }
            },
        }
    }
}

/// 解码 Tailwind 任意值/任意选择器中的下划线约定（对齐 Tailwind 4.3.5 `decodeArbitraryValue`）：
///
/// 除小写 `url(...)`（及 `*_url(...)`）整段参数与小写 `var(...)`/`theme(...)`
/// （及 `*_var(...)`/`*_theme(...)`）首个 word 子节点外，其余位置（含引号字符串内部）
/// 将未转义 `_` 还原为空格、将 `\_` 还原为 `_`。
pub fn decode_arbitrary_value(raw: &str) -> String {
    let mut ast = parse_value_ast(raw);
    decode_value_ast(&mut ast);
    let mut out = String::with_capacity(raw.len());
    serialize_value_ast(&ast, &mut out);
    normalize_math_operators(&out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MathFnCtx {
    /// Tailwind 4.3.5 19 个 CSS 数学函数（`calc`/`min`/`max`/`clamp`/`mod`/`rem`/`round`/三角/幂指对等）或其内部的纯分组 `(...)`。
    Math,
    /// `url()` / `var()` / `theme()` / `env()` 内部不做运算符空白插值。
    Opaque,
    /// 其它普通 CSS 函数（如 `oklch()` / `rgb()`）。
    Other,
}

/// 对应 Tailwind 4.3.5 `addWhitespaceAroundMathOperators`：在全部 19 个 CSS 数学函数
/// 内部为紧贴操作数的二元 `+`/`-`/`*`/`/` 与逗号补齐空白（如 `calc(100%-1rem)` -> `calc(100% - 1rem)`、
/// `round(1+2)` -> `round(1 + 2)`），同时保留一元负号、科学计数法（`1e-3`）以及 `var(--x)`/`url(...)` 内部。
pub(crate) fn normalize_math_operators(input: &str) -> String {
    let math_fns = crate::compile_util::infer::MATH_FUNCTION_NAMES;
    if !math_fns.iter().any(|&name| input.contains(name)) {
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
            } else if math_fns.contains(&fn_name) {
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
        if in_math && ch == ' ' && out.ends_with(' ') {
            i += 1;
            continue;
        }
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
    parse_variant_uncached(registry, raw, 0)
}

fn parse_variant_uncached(registry: &VariantRegistry, raw: &str, depth: usize) -> Option<Variant> {
    parse_variant_with_resolver(registry, raw, depth, &mut |reg, inner_raw, inner_depth| {
        parse_variant_uncached(reg, inner_raw, inner_depth).map(Arc::new)
    })
}

/// 解析一条变体，并通过 `resolve_inner` 回调解析复合变体的内层变体（供 `DesignSystem` 共享缓存 `Arc<Variant>`）。
pub(crate) fn parse_variant_with_resolver<F>(
    registry: &VariantRegistry,
    raw: &str,
    depth: usize,
    resolve_inner: &mut F,
) -> Option<Variant>
where
    F: FnMut(&VariantRegistry, &str, usize) -> Option<Arc<Variant>>,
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
        let decoded = decode_arbitrary_value(inner);
        if decoded.trim_ascii().is_empty()
            || (decoded.starts_with('@') && decoded.contains('&'))
            || has_top_level_braces(&decoded)
            || zenui_css::lexer::has_top_level_semicolon(&decoded)
        {
            return None;
        }
        let (selector, relative) = normalize_arbitrary_variant_selector(decoded);
        return Some(Variant::Arbitrary { selector, relative });
    }

    // 2. 拆分顶层 `/modifier`（禁止同一变体内出现多个顶层 `/`；保留原始修饰符文本供 `not-`/`has-`/`in-` 透传）
    let (base, modifier, mod_raw_opt) = if let Some(slash) = rfind_top_level_slash(raw) {
        if rfind_top_level_slash(&raw[..slash]).is_some() {
            return None;
        }
        let mod_raw = &raw[slash + 1..];
        if mod_raw.is_empty() {
            return None;
        }
        let m = if mod_raw.starts_with('[')
            && mod_raw.ends_with(']')
            && is_single_bracket_group(mod_raw)
        {
            let value = decode_arbitrary_value(&mod_raw[1..mod_raw.len() - 1]);
            if value.trim_ascii().is_empty()
                || has_top_level_braces(&value)
                || zenui_css::lexer::has_top_level_semicolon(&value)
            {
                return None;
            }
            VariantModifier {
                arbitrary: true,
                value,
            }
        } else if mod_raw.starts_with('(')
            && mod_raw.ends_with(')')
            && is_single_paren_group(mod_raw)
        {
            let inner = &mod_raw[1..mod_raw.len() - 1];
            let value = parse_custom_prop_shorthand_payload(inner)?;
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
                let inner = resolve_inner(registry, &forwarded, depth + 1)?;
                return Some(Variant::Compound {
                    root: compound_root.to_owned(),
                    variant: inner,
                    modifier: None,
                });
            }
            let inner = resolve_inner(registry, rest, depth + 1)?;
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
        if value.trim_ascii().is_empty()
            || has_top_level_braces(&value)
            || zenui_css::lexer::has_top_level_semicolon(&value)
        {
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
        if inner.is_empty() {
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
        if value_slice.trim_ascii().is_empty() || data_type == Some("") {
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

    let (stem, modifier) = if let Some(slash) = rfind_top_level_slash(body) {
        if rfind_top_level_slash(&body[..slash]).is_some() {
            return None;
        }
        let m = parse_candidate_modifier(&body[slash + 1..])?;
        (body[..slash].to_owned(), Some(m))
    } else {
        (body.to_owned(), None)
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
        let value = decode_arbitrary_value(&mod_raw[1..mod_raw.len() - 1]);
        if value.trim_ascii().is_empty()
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
}
