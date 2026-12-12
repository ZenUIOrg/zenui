//! 记号级 `var()` / `attr()` 词法扫描、安全代换、复解析与 `direction` 优先求值辅助。

use std::collections::HashSet;

use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::parser::parse_inline_style;
use zenui_css::value::{CssValue, CssWideKeyword, parse_value, validate_declaration_value_str};

use super::calc_eval::{format_css_number, format_css_px};
use super::computed::Inherited;
use super::facts::{Environment, Facts, ResolveError};
use super::matcher::resolve_facts_direction_hint;
use super::property::{CustomPropId, PropertyId};
use super::property_syntax::matches_public_syntax_runtime;
use super::resolve::{MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace, RawCandidate};
use super::resolve_custom::{CustomResolver, VarLookup};
use super::sheet::PropertySyntax;
use super::shorthand::serialize_css_value_raw;
use super::types::CascadeDirection;
use super::value::{Value, css_value_contains_attr, css_value_contains_var};

pub(crate) fn contains_var_call_ascii(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        if bytes[i].eq_ignore_ascii_case(&b'v')
            && bytes[i + 1].eq_ignore_ascii_case(&b'a')
            && bytes[i + 2].eq_ignore_ascii_case(&b'r')
            && bytes[i + 3] == b'('
        {
            return true;
        }
    }
    false
}

/// 词法级判定字符串中是否真正包含 `var(...)` 函数记号（排除字符串字面量与 `myvar(` 假阳性，
/// 含 `\` 转义字符如 `\76 ar(--x)` 时绕过纯 ASCII 快速路径直接词法化）。
pub(crate) fn has_real_var_token(s: &str) -> bool {
    if !s.contains('\\') && !contains_var_call_ascii(s) {
        return false;
    }
    let Ok(tokens) = tokenize(s) else {
        return false;
    };
    tokens
        .iter()
        .any(|t| matches!(&t.token, CssToken::Function(n) if n.eq_ignore_ascii_case("var")))
}

/// 词法级判定字符串中是否真正包含 `attr(...)` 函数记号（含转义如 `\61 ttr(...)`）。
pub(crate) fn has_real_attr_token(s: &str) -> bool {
    if !s.contains('\\') && !contains_attr_call_ascii(s) {
        return false;
    }
    let Ok(tokens) = tokenize(s) else {
        return false;
    };
    tokens
        .iter()
        .any(|t| matches!(&t.token, CssToken::Function(n) if n.eq_ignore_ascii_case("attr")))
}

/// 判定字符串中是否包含任意 `var(...)` 或 `attr(...)` 替换函数记号。
pub(crate) fn has_real_var_or_attr_token(s: &str) -> bool {
    has_real_var_token(s) || has_real_attr_token(s)
}

pub(crate) fn parse_single_wide_keyword(raw: &str) -> Option<CssWideKeyword> {
    let tokens = tokenize(raw).ok()?;
    let mut non_ws = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace));
    let first = non_ws.next()?;
    if non_ws.next().is_some() {
        return None;
    }
    let CssToken::Ident(kw) = &first.token else {
        return None;
    };
    match kw.to_ascii_lowercase().as_str() {
        "initial" => Some(CssWideKeyword::Initial),
        "inherit" => Some(CssWideKeyword::Inherit),
        "unset" => Some(CssWideKeyword::Unset),
        "revert" => Some(CssWideKeyword::Revert),
        "revert-layer" => Some(CssWideKeyword::RevertLayer),
        _ => None,
    }
}

pub(crate) fn extract_referenced_custom_ids(raw: &str) -> Vec<CustomPropId> {
    if !raw.contains('\\') && !contains_var_call_ascii(raw) {
        return Vec::new();
    }
    let Ok(tokens) = tokenize(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, _)) = split_var_args(raw, inner)
                && let Ok(PropertyId::Custom(cid)) = PropertyId::try_from_css_name(&var_name)
                && seen.insert(cid)
            {
                out.push(cid);
            }
        }
        i += 1;
    }
    out
}

/// 仅沿当前处于活跃求值路径的 `var()` / `attr()` 边收集自定义属性依赖：
/// 若 `var(--x, <fb>)` 中的 `--x` 已是合法值，或 `attr(data-x, <fb>)` 未激活回退，则跳过 `<fb>`，避免误报 `font-size` 循环。
pub(crate) fn extract_active_referenced_custom_ids(
    raw: &str,
    facts: &Facts,
    is_valid_now: &impl Fn(&str) -> bool,
) -> Vec<CustomPropId> {
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    collect_active_var_ids(raw, facts, is_valid_now, &mut out, &mut seen, 0);
    out
}

fn collect_active_var_ids(
    raw: &str,
    facts: &Facts,
    is_valid_now: &impl Fn(&str) -> bool,
    out: &mut Vec<CustomPropId>,
    seen: &mut HashSet<CustomPropId>,
    depth: usize,
) {
    if depth > MAX_VAR_DEPTH || (!raw.contains('\\') && !contains_var_call_ascii(raw)) {
        return;
    }
    let Ok(tokens) = tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, fb)) = split_var_args(raw, inner) {
                if let Ok(PropertyId::Custom(cid)) = PropertyId::try_from_css_name(&var_name)
                    && seen.insert(cid)
                {
                    out.push(cid);
                }
                if !is_valid_now(&var_name)
                    && let Some(fb_raw) = fb
                {
                    collect_active_var_ids(fb_raw, facts, is_valid_now, out, seen, depth + 1);
                }
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("attr")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some(ParsedAttrCall::Fallback(fb_raw)) =
                parse_attr_call(raw, inner, facts, depth)
            {
                collect_active_var_ids(fb_raw, facts, is_valid_now, out, seen, depth + 1);
            }
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }
}

/// 统一复解析代换后的声明值：拒绝顶层 `;`（含尾部 `;`）与 `!important` 注入，要求恰好产出单条声明。
pub(crate) fn reparse_substituted_value(prop_name: &str, substituted: &str) -> Option<CssValue> {
    let tokens = tokenize(substituted).ok()?;
    let mut depth = 0usize;
    for tok in &tokens {
        match tok.token {
            CssToken::Function(_)
            | CssToken::LeftParen
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Semicolon if depth == 0 => return None,
            _ => {}
        }
    }
    let decl_str = format!("{prop_name}: {substituted}");
    let parsed = parse_inline_style(&decl_str).ok()?;
    if parsed.len() != 1 {
        return None;
    }
    let decl = parsed.into_iter().next()?;
    if decl.important {
        return None;
    }
    Some(decl.value)
}

/// 按真实已产出记号流执行边界保护的写入器：防止相邻 `var()`、空代换 `var(--e)` 或字面记号
/// 在文本拼接后发生词法黏连（如 `/` + `*` -> `/*`、`-` + `10px` -> `-10px`、`10` + `px` -> `10px`）。
pub(crate) struct TokenSafeWriter {
    out: String,
    last_emitted: Option<CssToken>,
}

impl TokenSafeWriter {
    pub(crate) fn with_capacity(cap: usize) -> Self {
        Self {
            out: String::with_capacity(cap),
            last_emitted: None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.out.len()
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.out
    }

    pub(crate) fn into_string(self) -> String {
        self.out
    }

    pub(crate) fn push_literal(&mut self, tok: &CssToken, slice: &str) {
        if let Some(prev) = &self.last_emitted
            && needs_css_comment_separator(prev, tok)
        {
            self.out.push_str("/**/");
        }
        self.out.push_str(slice);
        self.last_emitted = Some(tok.clone());
    }

    pub(crate) fn push_substituted(&mut self, replacement: &str) {
        let Ok(ts) = tokenize(replacement) else {
            self.out.push_str(replacement);
            self.last_emitted = None;
            return;
        };
        if ts.is_empty() {
            // 空代换（如 `--e: ;`）绝不清空 `last_emitted`，确保两侧记号仍接受黏连检查。
            return;
        }
        if let Some(prev) = &self.last_emitted
            && needs_css_comment_separator(prev, &ts[0].token)
        {
            self.out.push_str("/**/");
        }
        self.out.push_str(replacement);
        self.last_emitted = Some(ts[ts.len() - 1].token.clone());
    }

    pub(crate) fn push_raw_tokens(&mut self, slice: &str) {
        self.push_substituted(slice);
    }
}

/// 判定两个紧邻 CSS 记号直接文本拼接时是否会发生记号黏连（CSS Syntax 3 序列化分隔表）。
pub(crate) fn needs_css_comment_separator(left: &CssToken, right: &CssToken) -> bool {
    if matches!(left, CssToken::Whitespace) || matches!(right, CssToken::Whitespace) {
        return false;
    }
    let left_word_like = matches!(
        left,
        CssToken::Ident(_)
            | CssToken::Hash { .. }
            | CssToken::Number { .. }
            | CssToken::Dimension { .. }
            | CssToken::AtKeyword(_)
    );
    let right_merges_with_word = matches!(
        right,
        CssToken::Ident(_)
            | CssToken::Function(_)
            | CssToken::Url(_)
            | CssToken::Number { .. }
            | CssToken::Dimension { .. }
            | CssToken::Percentage { .. }
            | CssToken::LeftParen
            | CssToken::Delim('-' | '+' | '.' | '%')
    );
    if left_word_like && right_merges_with_word {
        return true;
    }
    matches!(
        (left, right),
        (
            CssToken::Delim('#'),
            CssToken::Ident(_)
                | CssToken::Function(_)
                | CssToken::Url(_)
                | CssToken::Number { .. }
                | CssToken::Dimension { .. }
                | CssToken::Percentage { .. }
                | CssToken::Delim('-'),
        ) | (
            CssToken::Delim('@'),
            CssToken::Ident(_) | CssToken::Function(_) | CssToken::Url(_) | CssToken::Delim('-'),
        ) | (CssToken::Delim('/'), CssToken::Delim('*'))
            | (CssToken::Delim('<'), CssToken::Delim('!'))
            | (
                CssToken::Delim('-'),
                CssToken::Ident(_)
                    | CssToken::Function(_)
                    | CssToken::Url(_)
                    | CssToken::Number { .. }
                    | CssToken::Dimension { .. }
                    | CssToken::Percentage { .. }
                    | CssToken::Delim('-' | '.'),
            )
            | (
                CssToken::Delim('+'),
                CssToken::Number { .. }
                    | CssToken::Dimension { .. }
                    | CssToken::Percentage { .. }
                    | CssToken::Delim('.'),
            )
            | (
                CssToken::Delim('.'),
                CssToken::Number { .. } | CssToken::Dimension { .. } | CssToken::Percentage { .. },
            )
            | (
                CssToken::Delim('!'),
                CssToken::Ident(_) | CssToken::Function(_)
            )
            | (
                CssToken::Delim('$' | '*' | '^' | '|' | '~'),
                CssToken::Delim('=')
            )
            | (CssToken::Delim('|'), CssToken::Delim('|'))
            | (CssToken::Delim('\\'), _)
    )
}

/// 将已含系统 `text_scale` 的自定义属性代换文本中的 `px` 维度除回 `text_scale`，
/// 避免 `font-size` 求值阶段对其施加二次缩放。
pub(crate) fn unscale_px_tokens(input: &str, text_scale: f64) -> String {
    if !text_scale.is_finite() || (text_scale - 1.0).abs() < 1e-9 || text_scale <= 0.0 {
        return input.to_owned();
    }
    let Ok(tokens) = tokenize(input) else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len());
    for tok in &tokens {
        if let CssToken::Dimension { value, unit, .. } = &tok.token
            && unit.eq_ignore_ascii_case("px")
        {
            out.push_str(&format_css_px(*value / text_scale));
        } else {
            out.push_str(&input[tok.span.offset..tok.span.offset + tok.span.len]);
        }
    }
    out
}

/// 转义任意文本为合法 CSS 双引号字符串字面量（含 `\n`、`\r`、`\x0c`、`\0`）。
pub(crate) fn escape_css_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\a "),
            '\r' => out.push_str("\\d "),
            '\u{000C}' => out.push_str("\\c "),
            '\0' => out.push_str("\\fffd "),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// 快速检测原始文本是否包含 ASCII 大小写无关的 `attr(`（零堆分配）。
pub(crate) fn contains_attr_call_ascii(s: &str) -> bool {
    s.as_bytes()
        .windows(5)
        .any(|w| w.eq_ignore_ascii_case(b"attr("))
}

pub(crate) enum ParsedAttrCall<'a> {
    Present(String),
    EmptyString,
    EmptyFallback,
    Fallback(&'a str),
}

enum AttrKind<'a> {
    Legacy,
    RawString,
    Number,
    Unit(&'a str),
    TypeSyntax(&'a str),
    UnknownUnit,
}

fn is_known_attr_unit(lower: &str) -> bool {
    matches!(
        lower,
        "px" | "em"
            | "rem"
            | "ex"
            | "rex"
            | "cap"
            | "rcap"
            | "ch"
            | "rch"
            | "ic"
            | "ric"
            | "lh"
            | "rlh"
            | "vw"
            | "vh"
            | "vi"
            | "vb"
            | "vmin"
            | "vmax"
            | "svw"
            | "svh"
            | "svi"
            | "svb"
            | "svmin"
            | "svmax"
            | "lvw"
            | "lvh"
            | "lvi"
            | "lvb"
            | "lvmin"
            | "lvmax"
            | "dvw"
            | "dvh"
            | "dvi"
            | "dvb"
            | "dvmin"
            | "dvmax"
            | "cqw"
            | "cqh"
            | "cqi"
            | "cqb"
            | "cqmin"
            | "cqmax"
            | "cm"
            | "mm"
            | "q"
            | "in"
            | "pt"
            | "pc"
            | "deg"
            | "rad"
            | "grad"
            | "turn"
            | "s"
            | "ms"
            | "hz"
            | "khz"
            | "dpi"
            | "dpcm"
            | "dppx"
            | "x"
            | "fr"
            | "%"
    )
}

fn parse_attr_header<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
) -> Option<(&'a str, AttrKind<'a>, Option<&'a str>)> {
    let mut i = 0;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let CssToken::Ident(attr_name) = &inner.get(i)?.token else {
        return None;
    };
    i += 1;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let kind = match inner.get(i).map(|t| &t.token) {
        Some(CssToken::Ident(ty)) => {
            i += 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            let lower = ty.to_ascii_lowercase();
            if lower == "raw-string" {
                AttrKind::RawString
            } else if lower == "number" {
                AttrKind::Number
            } else if is_known_attr_unit(&lower) {
                AttrKind::Unit(ty.as_str())
            } else {
                // CSS Values 5 将旧 `string` 改名为 `raw-string`；其余单个未知标识符（含 `string`/`foo`）
                // 语法上合法但转换恒失败（有回退走回退，无回退为 guaranteed-invalid / IACVT）。
                AttrKind::UnknownUnit
            }
        }
        Some(CssToken::Delim('%')) => {
            i += 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            AttrKind::Unit("%")
        }
        Some(CssToken::Function(f)) if f.eq_ignore_ascii_case("type") => {
            let close_idx = find_matching_paren(inner, i)?;
            let start = inner[i].span.offset + inner[i].span.len;
            let end = inner[close_idx].span.offset;
            let syntax_str = src.get(start..end)?.trim();
            i = close_idx + 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            AttrKind::TypeSyntax(syntax_str)
        }
        _ => AttrKind::Legacy,
    };
    let fallback_raw = if i < inner.len() {
        if !matches!(inner[i].token, CssToken::Comma) {
            return None;
        }
        let after_comma = inner[i].span.offset + inner[i].span.len;
        let end = inner
            .last()
            .map(|t| t.span.offset + t.span.len)
            .unwrap_or(after_comma);
        Some(src[after_comma..end].trim())
    } else {
        None
    };
    Some((attr_name.as_str(), kind, fallback_raw))
}

fn has_leading_css_ws(s: &str) -> bool {
    s.starts_with([' ', '\t', '\n', '\r', '\x0C'])
}

fn parse_attr_finite_number(attr_val: &str) -> Option<f64> {
    if has_leading_css_ws(attr_val) {
        return None;
    }
    let tokens = tokenize(attr_val).ok()?;
    let non_ws: Vec<&SpannedToken> = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace))
        .collect();
    let [
        SpannedToken {
            token: CssToken::Number { value, .. },
            ..
        },
    ] = non_ws.as_slice()
    else {
        return None;
    };
    value.is_finite().then_some(*value)
}

fn eval_attr_number_value(attr_val: &str) -> Option<String> {
    parse_attr_finite_number(attr_val).map(format_css_number)
}

fn eval_attr_unit_value(attr_val: &str, unit: &str) -> Option<String> {
    let value = parse_attr_finite_number(attr_val)?;
    Some(format!(
        "{}{}",
        format_css_number(value),
        unit.to_ascii_lowercase()
    ))
}

fn is_single_css_wide_keyword(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let non_ws: Vec<&SpannedToken> = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace))
        .collect();
    let [
        SpannedToken {
            token: CssToken::Ident(id),
            ..
        },
    ] = non_ws.as_slice()
    else {
        return false;
    };
    matches!(
        id.to_ascii_lowercase().as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer"
    )
}

fn syntax_contains_url(root: &PropertySyntax) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node {
            PropertySyntax::Url => return true,
            PropertySyntax::Union(items) => stack.extend(items.iter()),
            PropertySyntax::Multiplier(inner, _) => stack.push(inner),
            _ => {}
        }
    }
    false
}

fn eval_attr_type_syntax_value(attr_val: &str, syntax_str: &str) -> Option<String> {
    let trimmed = attr_val.trim();
    validate_declaration_value_str(trimmed, false, false).ok()?;
    if is_single_css_wide_keyword(trimmed) {
        // CSS Values 5 `attr(... type(<syntax>))`（含 `type(*)`）拒绝 CSS-wide 关键字，
        // 触发回退或 guaranteed-invalid，避免属性值伪造级联回滚指令。
        return None;
    }
    if syntax_str == "*" {
        return Some(trimmed.to_owned());
    }
    let syntax = PropertySyntax::parse(syntax_str)?;
    if syntax_contains_url(&syntax) {
        return None;
    }
    let parsed = parse_value(trimmed).ok()?;
    if matches_public_syntax_runtime(&syntax, &parsed, trimmed) {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// 解析 `attr(<name> [<attr-type>]? [, <fallback>]?)` 的求值形态：
/// - 语法非法（空参、非标识符属性名、多余头记号或回退内嵌套非法 `var()`/`attr()`）返回 `None`（guaranteed-invalid / IACVT）；
/// - `Legacy`：命中返回转义双引号字面量，缺失无回退返回 `""`；
/// - `RawString`：命中返回转义双引号字面量，缺失无回退返回 `None`（guaranteed-invalid / IACVT）；
/// - `Unit` / `TypeSyntax`：命中且类型转换通过返回转换后的 CSS 记号串，否则走回退或返回 `None`；
/// - `UnknownUnit`（含旧 `string` 与未知单位）：转换恒失败，有回退走回退，无回退返回 `None`。
pub(crate) fn parse_attr_call<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
    facts: &Facts,
    _depth: usize,
) -> Option<ParsedAttrCall<'a>> {
    let (attr_name, kind, fallback_raw) = parse_attr_header(src, inner)?;
    if let Some(fb) = fallback_raw
        && validate_declaration_value_str(fb, false, true).is_err()
    {
        return None;
    }
    let take_fallback = |fb: Option<&'a str>| match fb {
        Some("") => Some(ParsedAttrCall::EmptyFallback),
        Some(f) => Some(ParsedAttrCall::Fallback(f)),
        None => None,
    };
    let present = facts.subject().and_then(|n| n.attr(attr_name));
    match kind {
        AttrKind::Legacy => {
            if let Some(attr_val) = present {
                return Some(ParsedAttrCall::Present(escape_css_string_literal(attr_val)));
            }
            match fallback_raw {
                Some("") => Some(ParsedAttrCall::EmptyFallback),
                Some(fb) => Some(ParsedAttrCall::Fallback(fb)),
                None => Some(ParsedAttrCall::EmptyString),
            }
        }
        AttrKind::RawString => {
            if let Some(attr_val) = present {
                return Some(ParsedAttrCall::Present(escape_css_string_literal(attr_val)));
            }
            take_fallback(fallback_raw)
        }
        AttrKind::Number => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_number_value(attr_val)
            {
                return Some(ParsedAttrCall::Present(converted));
            }
            take_fallback(fallback_raw)
        }
        AttrKind::Unit(unit) => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_unit_value(attr_val, unit)
            {
                return Some(ParsedAttrCall::Present(converted));
            }
            take_fallback(fallback_raw)
        }
        AttrKind::TypeSyntax(syntax_str) => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_type_syntax_value(attr_val, syntax_str)
            {
                return Some(ParsedAttrCall::Present(converted));
            }
            take_fallback(fallback_raw)
        }
        AttrKind::UnknownUnit => take_fallback(fallback_raw),
    }
}

fn expand_attr_in_text_depth(
    input: &str,
    facts: &Facts,
    skip_inside_var: bool,
    depth: usize,
) -> Option<String> {
    if depth > MAX_VAR_DEPTH {
        return None;
    }
    if !input.contains('\\') && !contains_attr_call_ascii(input) {
        return Some(input.to_owned());
    }
    let tokens = tokenize(input).ok()?;
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if skip_inside_var
            && let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            writer.push_raw_tokens(&input[tok.span.offset..end_off]);
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return None;
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let close_idx = find_matching_paren(&tokens, i)?;
            let inner = &tokens[i + 1..close_idx];
            let parsed = parse_attr_call(input, inner, facts, depth)?;
            match parsed {
                ParsedAttrCall::Present(rep) => writer.push_substituted(&rep),
                ParsedAttrCall::EmptyString => writer.push_substituted("\"\""),
                ParsedAttrCall::EmptyFallback => {}
                ParsedAttrCall::Fallback(fb_raw) => {
                    let expanded_fb =
                        expand_attr_in_text_depth(fb_raw, facts, skip_inside_var, depth + 1)?;
                    if !expanded_fb.is_empty() {
                        writer.push_substituted(&expanded_fb);
                    }
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return None;
            }
            i = close_idx + 1;
            continue;
        }
        writer.push_literal(
            &tok.token,
            &input[tok.span.offset..tok.span.offset + tok.span.len],
        );
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return None;
        }
        i += 1;
    }
    Some(writer.into_string())
}

/// 在跳过 `var(...)` 内部的前提下递归展开顶层 `attr(...)`（供 `var()` 求值前预处理及 `var()` 回退分支调用）。
pub(crate) fn expand_attr_in_text_skip_var(input: &str, facts: &Facts) -> Option<String> {
    expand_attr_in_text_depth(input, facts, true, 0)
}

/// 递归展开文本中全部 `attr(...)`（含嵌套 `attr()` 回退，带深度与字节数硬上限保护）。
pub(crate) fn expand_attr_in_text(input: &str, facts: &Facts) -> Option<String> {
    expand_attr_in_text_depth(input, facts, false, 0)
}

pub(crate) fn find_matching_paren(tokens: &[SpannedToken], func_idx: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = func_idx + 1;
    while i < tokens.len() {
        match tokens[i].token {
            CssToken::Function(_) | CssToken::LeftParen => depth += 1,
            CssToken::RightParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn split_var_args<'a>(
    src: &'a str,
    inner: &[SpannedToken],
) -> Option<(String, Option<&'a str>)> {
    let mut i = 0;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let CssToken::Ident(name) = &inner.get(i)?.token else {
        return None;
    };
    if !PropertyId::is_valid_custom_name(name) {
        return None;
    }
    i += 1;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    if i >= inner.len() {
        return Some((name.clone(), None));
    }
    if !matches!(inner[i].token, CssToken::Comma) {
        return None;
    }
    let after_comma = inner[i].span.offset + inner[i].span.len;
    let end = inner
        .last()
        .map(|t| t.span.offset + t.span.len)
        .unwrap_or(after_comma);
    Some((name.clone(), Some(&src[after_comma..end])))
}

/// 优先求值 `direction` 并同时返回追踪记录（支持 `var()` 展开为 `revert`/`revert-layer`、
/// `NodeFacts.direction` / `dir` 属性提示与 `strict_theme_tokens`）。
pub(crate) fn resolve_direction(
    cands: &[RawCandidate],
    custom: &CustomResolver<'_>,
    facts: &Facts,
    inherited: &Inherited,
    has_parent_style: bool,
    env: &Environment,
    record_trace: bool,
) -> Result<(CascadeDirection, Option<PropertyTrace>), ResolveError> {
    let fallback_dir =
        resolve_facts_direction_hint(facts, !has_parent_style).unwrap_or(inherited.direction);
    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| cands[i].key);

    let mut chosen: Option<(usize, CssValue, bool)> = None;
    let mut reverted_past_author = false;
    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if let Value::Wide(kw) = cand.decl.value {
            match kw.to_css() {
                CssWideKeyword::RevertLayer => {
                    let win_ll = cand.logical_layer;
                    active.retain(|&i| cands[i].logical_layer < win_ll);
                    continue;
                }
                CssWideKeyword::Revert => {
                    // 四档 Origin 均属 Author 原点，且 HTML `dir` 属 Author 表现提示；
                    // `revert` 回滚全部 Author 候选与 `dir` 提示至继承方向。
                    reverted_past_author = true;
                    break;
                }
                other => {
                    chosen = Some((idx, CssValue::Wide(other), false));
                    break;
                }
            }
        }
        let val = cand.decl.value.to_css_value();
        let (effective, iacvt) = if css_value_contains_var(&val) || css_value_contains_attr(&val) {
            let raw = cand
                .decl
                .value
                .raw_var_text()
                .unwrap_or_else(|| serialize_css_value_raw(&val));
            match substitute_resolved_vars_checked(&raw, custom, facts, env.strict_theme_tokens, 0)?
            {
                Some(sub) => match reparse_substituted_value("direction", &sub) {
                    Some(CssValue::Wide(CssWideKeyword::RevertLayer)) => {
                        let win_ll = cand.logical_layer;
                        active.retain(|&i| cands[i].logical_layer < win_ll);
                        continue;
                    }
                    Some(CssValue::Wide(CssWideKeyword::Revert)) => {
                        reverted_past_author = true;
                        break;
                    }
                    Some(parsed_val) => (parsed_val, false),
                    None => (CssValue::Wide(CssWideKeyword::Inherit), true),
                },
                None => (CssValue::Wide(CssWideKeyword::Inherit), true),
            }
        } else {
            (val, false)
        };
        chosen = Some((idx, effective, iacvt));
        break;
    }

    let Some((idx, effective, mut iacvt)) = chosen else {
        let dir = if reverted_past_author {
            inherited.direction
        } else {
            fallback_dir
        };
        let trace = (record_trace && !cands.is_empty()).then(|| {
            let mut matched: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
            matched.sort();
            matched.dedup();
            PropertyTrace {
                value: match dir {
                    CascadeDirection::Ltr => "ltr".to_owned(),
                    CascadeDirection::Rtl => "rtl".to_owned(),
                },
                winner: None,
                matched,
                invalid_at_computed_value_time: false,
            }
        });
        return Ok((dir, trace));
    };
    let winner = &cands[idx];
    let dir = match &effective {
        CssValue::Wide(CssWideKeyword::Initial) => CascadeDirection::Ltr,
        CssValue::Wide(CssWideKeyword::Inherit | CssWideKeyword::Unset) => inherited.direction,
        CssValue::Ident(s) if s.eq_ignore_ascii_case("rtl") => CascadeDirection::Rtl,
        CssValue::Ident(s) if s.eq_ignore_ascii_case("ltr") => CascadeDirection::Ltr,
        _ => {
            iacvt = true;
            inherited.direction
        }
    };
    let trace = record_trace.then(|| {
        let mut matched: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
        matched.sort();
        matched.dedup();
        PropertyTrace {
            value: match dir {
                CascadeDirection::Ltr => "ltr".to_owned(),
                CascadeDirection::Rtl => "rtl".to_owned(),
            },
            winner: winner.label.clone(),
            matched,
            invalid_at_computed_value_time: iacvt,
        }
    });
    Ok((dir, trace))
}

/// 在标准属性或简写中执行记号级 `var()` / `attr()` 互递归代换（含记号邻接安全与 `strict_theme_tokens` 严格检查）。
pub(crate) fn substitute_resolved_vars_checked(
    input: &str,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: bool,
    depth: usize,
) -> Result<Option<String>, ResolveError> {
    substitute_resolved_vars_inner(input, custom, facts, strict_missing, false, depth)
}

/// 供 `font-size` 专用的 `var()` / `attr()` 代换入口：优先读取自定义属性的精确去缩放字体轨道串，
/// 确保混合 `calc(1rem + 1px)` 及多跳 `@property` / 未注册链在 `text_scale != 1.0` 下代数精确。
pub(crate) fn substitute_resolved_vars_for_font_size(
    input: &str,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: bool,
    depth: usize,
) -> Result<Option<String>, ResolveError> {
    substitute_resolved_vars_inner(input, custom, facts, strict_missing, true, depth)
}

fn substitute_resolved_vars_inner(
    input: &str,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: bool,
    for_font_size: bool,
    depth: usize,
) -> Result<Option<String>, ResolveError> {
    if depth > MAX_VAR_DEPTH {
        return Err(ResolveError::EvalDepthExceeded {
            property: input.chars().take(64).collect(),
        });
    }
    if !has_real_var_or_attr_token(input) {
        return Ok(Some(input.to_owned()));
    }
    if depth == 0
        && let Err(err) = validate_declaration_value_str(input, false, true)
    {
        if err.message().contains("maximum depth") {
            return Err(ResolveError::EvalDepthExceeded {
                property: input.chars().take(64).collect(),
            });
        }
        return Ok(None);
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(None);
    };
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(None);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(input, inner) else {
                return Ok(None);
            };
            let rep = match custom.lookup_for_var(&var_name) {
                VarLookup::Valid(val) => {
                    if for_font_size
                        && let Some(unscaled) = custom.lookup_font_size_unscaled(&var_name)
                    {
                        unscaled.to_owned()
                    } else {
                        val
                    }
                }
                VarLookup::GuaranteedInvalid => {
                    if let Some(fb_raw) = fb {
                        match substitute_resolved_vars_inner(
                            fb_raw,
                            custom,
                            facts,
                            strict_missing,
                            for_font_size,
                            depth + 1,
                        )? {
                            Some(s) => s,
                            None => return Ok(None),
                        }
                    } else {
                        return Ok(None);
                    }
                }
                VarLookup::Missing(missing_name) => {
                    if let Some(fb_raw) = fb {
                        match substitute_resolved_vars_inner(
                            fb_raw,
                            custom,
                            facts,
                            strict_missing,
                            for_font_size,
                            depth + 1,
                        )? {
                            Some(s) => s,
                            None => return Ok(None),
                        }
                    } else {
                        if strict_missing {
                            return Err(ResolveError::MissingThemeToken { name: missing_name });
                        }
                        return Ok(None);
                    }
                }
            };
            writer.push_substituted(&rep);
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(None);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some(parsed) = parse_attr_call(input, inner, facts, depth) else {
                return Ok(None);
            };
            match parsed {
                ParsedAttrCall::Present(rep) => writer.push_substituted(&rep),
                ParsedAttrCall::EmptyString => writer.push_substituted("\"\""),
                ParsedAttrCall::EmptyFallback => {}
                ParsedAttrCall::Fallback(fb_raw) => {
                    let Some(sub_fb) = substitute_resolved_vars_inner(
                        fb_raw,
                        custom,
                        facts,
                        strict_missing,
                        for_font_size,
                        depth + 1,
                    )?
                    else {
                        return Ok(None);
                    };
                    if !sub_fb.is_empty() {
                        writer.push_substituted(&sub_fb);
                    }
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded {
                    property: "attr()".to_owned(),
                });
            }
            i = close_idx + 1;
            continue;
        }
        writer.push_literal(
            &tok.token,
            &input[tok.span.offset..tok.span.offset + tok.span.len],
        );
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return Err(ResolveError::EvalDepthExceeded {
                property: input.chars().take(64).collect(),
            });
        }
        i += 1;
    }
    Ok(Some(writer.into_string()))
}

/// 提取顶层活跃 `var(--name, ...)` 的直接引用句柄（跳过未激活回退分支），用于 O(V + E) 调度与 SCC 建图。
pub(crate) fn extract_top_level_var_targets(raw: &str) -> Vec<CustomPropId> {
    let Ok(tokens) = tokenize(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut i = 0usize;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, _)) = split_var_args(raw, inner)
                && let Ok(PropertyId::Custom(target_id)) = PropertyId::try_from_css_name(&var_name)
                && seen.insert(target_id)
            {
                out.push(target_id);
            }
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }
    out
}

/// 迭代式 Tarjan SCC 算法：返回有向邻接表中全部属于长度 >= 2 强连通分量或含自环的顶点下标。
pub(crate) fn tarjan_cyclic_nodes(adj: &[Vec<usize>]) -> Vec<usize> {
    let n = adj.len();
    let mut disc = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut timer = 0usize;
    let mut cyclic = Vec::new();

    for start in 0..n {
        if disc[start] != usize::MAX {
            continue;
        }
        let mut call_stack: Vec<(usize, usize)> = vec![(start, 0)];
        disc[start] = timer;
        low[start] = timer;
        timer += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;

        while let Some((u, edge_idx)) = call_stack.last_mut() {
            let u_val = *u;
            if *edge_idx < adj[u_val].len() {
                let v = adj[u_val][*edge_idx];
                *edge_idx += 1;
                if disc[v] == usize::MAX {
                    disc[v] = timer;
                    low[v] = timer;
                    timer += 1;
                    tarjan_stack.push(v);
                    on_stack[v] = true;
                    call_stack.push((v, 0));
                } else if on_stack[v] {
                    low[u_val] = low[u_val].min(disc[v]);
                }
            } else {
                if low[u_val] == disc[u_val] {
                    let mut scc = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        scc.push(w);
                        if w == u_val {
                            break;
                        }
                    }
                    let is_cycle =
                        scc.len() >= 2 || (scc.len() == 1 && adj[scc[0]].contains(&scc[0]));
                    if is_cycle {
                        cyclic.extend(scc);
                    }
                }
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    low[parent] = low[parent].min(low[u_val]);
                }
            }
        }
    }
    cyclic
}
