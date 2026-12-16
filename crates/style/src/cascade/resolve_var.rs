//! 记号级 `var()` / `attr()` 词法扫描、安全代换、复解析与 `direction` 优先求值辅助。

use std::borrow::Cow;
use std::collections::HashSet;

use zenui_css::lexer::{
    CssToken, SpannedToken, needs_token_comment_separator, token_ends_with_eof_backslash_escape,
    tokenize,
};
use zenui_css::parser::parse_inline_style;
use zenui_css::value::{CssValue, CssWideKeyword, validate_declaration_value_str};

use super::CascadeKey;
use super::calc_eval::format_css_px;
use super::computed::Inherited;
use super::facts::{Environment, Facts, ResolveError, StrictMissing};
use super::matcher::resolve_facts_direction_hint;
use super::property::{CustomPropId, PropertyId, StandardProperty};
use super::resolve::{
    MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PhysicalCandidate, PropertyTrace,
    RawCandidate,
};
use super::resolve_attr::{
    AttrActiveProbe, AttrKind, AttrPrepareOutcome, StandardAttrOutcome, StandardSubOutcome,
    consume_subst_step, contains_attr_call_ascii, eval_attr_in_standard_prop,
    eval_attr_number_value, eval_attr_unit_value, parse_allowed_attr_syntax, parse_attr_header,
    prepare_attr_type_syntax_input, probe_attr_type_syntax_active, trim_end_css_ws,
};
use super::resolve_custom::{CustomLookup, CustomResolver, VarLookup};
use super::shorthand::{ExpandedDecl, expand_shorthand_after_var, serialize_css_value_raw};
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

pub(crate) fn extract_referenced_custom_ids(raw: &str, facts: &Facts) -> Vec<CustomPropId> {
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut visited_attrs: HashSet<String> = HashSet::new();
    let mut remaining_steps = MAX_SUBST_STEPS;
    collect_all_var_ids(
        raw,
        facts,
        &mut visited_attrs,
        &mut out,
        &mut seen,
        0,
        &mut remaining_steps,
    );
    out
}

fn collect_all_var_ids(
    raw: &str,
    facts: &Facts,
    visited_attrs: &mut HashSet<String>,
    out: &mut Vec<CustomPropId>,
    seen: &mut HashSet<CustomPropId>,
    depth: usize,
    remaining_steps: &mut usize,
) {
    if depth > MAX_VAR_DEPTH
        || *remaining_steps == 0
        || (!raw.contains('\\') && !contains_var_call_ascii(raw) && !contains_attr_call_ascii(raw))
    {
        return;
    }
    let Ok(tokens) = tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() && *remaining_steps > 0 {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, fb)) = split_var_args(raw, inner) {
                if let Some(cid) = CustomPropId::lookup_existing(&var_name)
                    && seen.insert(cid)
                {
                    out.push(cid);
                }
                if let Some(fb_raw) = fb {
                    collect_all_var_ids(
                        fb_raw,
                        facts,
                        visited_attrs,
                        out,
                        seen,
                        depth + 1,
                        remaining_steps,
                    );
                }
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("attr")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            if let Some((attr_name, kind, fb)) = parse_attr_header(raw, inner) {
                if let AttrKind::TypeSyntax(syntax_str) = kind
                    && parse_allowed_attr_syntax(syntax_str).is_some()
                    && let Some(attr_val) = facts.subject().and_then(|n| n.attr(attr_name))
                    && visited_attrs.insert(attr_name.to_owned())
                    && let AttrPrepareOutcome::Valid(prepared) =
                        prepare_attr_type_syntax_input(attr_val.as_ref())
                {
                    collect_all_var_ids(
                        &prepared,
                        facts,
                        visited_attrs,
                        out,
                        seen,
                        depth + 1,
                        remaining_steps,
                    );
                }
                if let Some(fb_raw) = fb {
                    collect_all_var_ids(
                        fb_raw.text,
                        facts,
                        visited_attrs,
                        out,
                        seen,
                        depth + 1,
                        remaining_steps,
                    );
                }
            }
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }
}

/// 仅沿当前处于活跃求值路径的 `var()` / `attr()` 边收集自定义属性依赖：
/// 若 `var(--x, <fb>)` 中的 `--x` 已是合法值，或 `attr(data-x, <fb>)` 未激活回退，则跳过 `<fb>`，避免误报 `font-size` 循环。
pub(crate) fn extract_active_referenced_custom_ids(
    raw: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    full_cascade: bool,
) -> Vec<CustomPropId> {
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut active_attrs: Vec<String> = Vec::new();
    let mut remaining_steps = MAX_SUBST_STEPS;
    collect_active_var_ids(
        raw,
        facts,
        lookup_var,
        full_cascade,
        &mut active_attrs,
        &mut out,
        &mut seen,
        0,
        &mut remaining_steps,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn collect_active_var_ids(
    raw: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    full_cascade: bool,
    active_attrs: &mut Vec<String>,
    out: &mut Vec<CustomPropId>,
    seen: &mut HashSet<CustomPropId>,
    depth: usize,
    remaining_steps: &mut usize,
) {
    if depth > MAX_VAR_DEPTH
        || *remaining_steps == 0
        || (!raw.contains('\\') && !contains_var_call_ascii(raw) && !contains_attr_call_ascii(raw))
    {
        return;
    }
    let Ok(tokens) = tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() && *remaining_steps > 0 {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, fb)) = split_var_args(raw, inner) {
                if let Some(cid) = CustomPropId::lookup_existing(&var_name)
                    && seen.insert(cid)
                {
                    out.push(cid);
                }
                if !matches!(lookup_var(&var_name), CustomLookup::Valid { .. })
                    && let Some(fb_raw) = fb
                {
                    collect_active_var_ids(
                        fb_raw,
                        facts,
                        lookup_var,
                        full_cascade,
                        active_attrs,
                        out,
                        seen,
                        depth + 1,
                        remaining_steps,
                    );
                }
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("attr")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            if let Some((attr_name, kind, fb_meta)) = parse_attr_header(raw, inner) {
                let fb_raw = fb_meta.map(|fb| fb.text);
                let fb_valid =
                    fb_raw.is_none_or(|fb| validate_declaration_value_str(fb, false, true).is_ok());
                let parsed_type_syntax = match kind {
                    AttrKind::TypeSyntax(syntax_str) => match parse_allowed_attr_syntax(syntax_str)
                    {
                        Some(ps) => Some(ps),
                        None => {
                            i = close_idx + 1;
                            continue;
                        }
                    },
                    _ => None,
                };
                if fb_valid && !active_attrs.iter().any(|a| a == attr_name) {
                    let present = facts.subject().and_then(|n| n.attr(attr_name));
                    let mut take_fallback = false;
                    match kind {
                        AttrKind::Legacy | AttrKind::RawString => {
                            take_fallback = present.is_none();
                        }
                        AttrKind::Number => {
                            take_fallback = present
                                .as_deref()
                                .and_then(eval_attr_number_value)
                                .is_none();
                        }
                        AttrKind::Unit(u) => {
                            take_fallback = present
                                .as_deref()
                                .and_then(|v| eval_attr_unit_value(v, u))
                                .is_none();
                        }
                        AttrKind::TypeSyntax(_) => {
                            let parsed_syntax = parsed_type_syntax.flatten();
                            if let Some(attr_val) = present.as_deref() {
                                match prepare_attr_type_syntax_input(attr_val) {
                                    AttrPrepareOutcome::Valid(prepared) => {
                                        match probe_attr_type_syntax_active(
                                            attr_name,
                                            &prepared,
                                            parsed_syntax.as_ref(),
                                            facts,
                                            lookup_var,
                                            full_cascade,
                                            active_attrs,
                                            depth,
                                            remaining_steps,
                                        ) {
                                            AttrActiveProbe::Succeeded => {
                                                active_attrs.push(attr_name.to_owned());
                                                collect_active_var_ids(
                                                    &prepared,
                                                    facts,
                                                    lookup_var,
                                                    full_cascade,
                                                    active_attrs,
                                                    out,
                                                    seen,
                                                    depth + 1,
                                                    remaining_steps,
                                                );
                                                active_attrs.pop();
                                            }
                                            AttrActiveProbe::Fallback => take_fallback = true,
                                            AttrActiveProbe::BubbleCycle => {}
                                        }
                                    }
                                    AttrPrepareOutcome::Invalid => take_fallback = true,
                                    AttrPrepareOutcome::BudgetExceeded => {}
                                }
                            } else {
                                take_fallback = true;
                            }
                        }
                        AttrKind::UnknownUnit => {
                            take_fallback = true;
                        }
                    }
                    if take_fallback && let Some(fb) = fb_raw {
                        active_attrs.push(attr_name.to_owned());
                        collect_active_var_ids(
                            fb,
                            facts,
                            lookup_var,
                            full_cascade,
                            active_attrs,
                            out,
                            seen,
                            depth + 1,
                            remaining_steps,
                        );
                        active_attrs.pop();
                    }
                }
            }
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }
}

/// 统一复解析代换后的声明值：拒绝顶层 `;`（含尾部 `;`）与 `!important` 注入，要求恰好产出单条声明。
pub(crate) fn reparse_substituted_value(prop_name: &str, substituted: &str) -> Option<CssValue> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Paren,
        Bracket,
        Brace,
    }
    let tokens = tokenize(substituted).ok()?;
    let mut stack: Vec<Delim> = Vec::new();
    for tok in &tokens {
        match tok.token {
            CssToken::Function(_) | CssToken::LeftParen => stack.push(Delim::Paren),
            CssToken::LeftBracket => stack.push(Delim::Bracket),
            CssToken::LeftBrace => stack.push(Delim::Brace),
            CssToken::RightParen if stack.last() == Some(&Delim::Paren) => {
                stack.pop();
            }
            CssToken::RightBracket if stack.last() == Some(&Delim::Bracket) => {
                stack.pop();
            }
            CssToken::RightBrace if stack.last() == Some(&Delim::Brace) => {
                stack.pop();
            }
            CssToken::Semicolon if stack.is_empty() => return None,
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

/// 标准属性 `var()`/`attr()` 替换后的文本与 `attr()` 污点字节区间。
pub(crate) struct SubstitutedText {
    pub(crate) text: String,
    pub(crate) tainted_spans: Vec<(usize, usize)>,
}

/// 按真实已产出记号流执行边界保护的写入器：防止相邻 `var()`、空代换 `var(--e)` 或字面记号
/// 在文本拼接后发生词法黏连（如 `/` + `*` -> `/*`、`-` + `10px` -> `-10px`、`10` + `px` -> `10px`），
/// 并精确记录所有 `attr()`-tainted 字节区间供下游 `<url>` 安全校验使用。
pub(crate) struct TokenSafeWriter {
    out: String,
    last_emitted: Option<CssToken>,
    tainted_spans: Vec<(usize, usize)>,
    overflowed: bool,
    last_was_subst: bool,
}

/// 按 CSS Syntax Level 3 预处理将 NUL（`\0`）替换为 U+FFFD；无 `\0` 时零分配借用原切片。
pub(crate) fn sanitize_css_nul(input: &str) -> Cow<'_, str> {
    if input.contains('\0') {
        Cow::Owned(input.replace('\0', "\u{FFFD}"))
    } else {
        Cow::Borrowed(input)
    }
}

/// 计算 `\0 -> \u{FFFD}` 替换后的 UTF-8 字节长度（不分配堆内存，用于在分配前校验展开预算）。
pub(crate) fn sanitized_css_nul_len(input: &str) -> usize {
    if !input.as_bytes().contains(&0) {
        return input.len();
    }
    let nul_count = input.as_bytes().iter().filter(|&&b| b == 0).count();
    input.len().saturating_add(nul_count.saturating_mul(2))
}

impl TokenSafeWriter {
    pub(crate) fn with_capacity(cap: usize) -> Self {
        Self {
            out: String::with_capacity(cap.min(MAX_VAR_EXPANDED_BYTES)),
            last_emitted: None,
            tainted_spans: Vec::new(),
            overflowed: false,
            last_was_subst: false,
        }
    }

    pub(crate) fn len(&self) -> usize {
        if self.overflowed {
            MAX_VAR_EXPANDED_BYTES + 1
        } else {
            self.out.len()
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.out
    }

    pub(crate) fn into_string(self) -> String {
        self.out
    }

    pub(crate) fn into_substituted(self) -> SubstitutedText {
        SubstitutedText {
            text: self.out,
            tainted_spans: self.tainted_spans,
        }
    }

    pub(crate) fn push_literal_with_gap(&mut self, tok: &CssToken, gap: &str, slice: &str) {
        if self.overflowed {
            return;
        }
        // 字面量间原本存在源注释间隙 `gap` 时已天然分隔，无需重复插入 `/**/`；
        // 紧接 `var()`/`attr()` 代换之后若首尾记号会黏连，则按 Blink 语义先插 `/**/` 再保留源注释 `gap`。
        let need_sep = (self.last_was_subst || gap.is_empty())
            && self
                .last_emitted
                .as_ref()
                .is_some_and(|prev| needs_css_comment_separator(prev, tok));
        let norm_eof_bs = matches!(
            tok,
            CssToken::Ident(_)
                | CssToken::Hash { .. }
                | CssToken::AtKeyword(_)
                | CssToken::Dimension { .. }
        ) && slice.ends_with('\\')
            && slice.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1;
        let sep_len = usize::from(need_sep) * 4;
        let gap_len = sanitized_css_nul_len(gap);
        let clean_len = sanitized_css_nul_len(slice).saturating_add(usize::from(norm_eof_bs) * 2);
        if self
            .out
            .len()
            .saturating_add(sep_len)
            .saturating_add(gap_len)
            .saturating_add(clean_len)
            > MAX_VAR_EXPANDED_BYTES
        {
            self.overflowed = true;
            return;
        }
        if need_sep {
            self.out.push_str("/**/");
        }
        if !gap.is_empty() {
            self.out.push_str(&sanitize_css_nul(gap));
        }
        let clean = sanitize_css_nul(slice);
        if norm_eof_bs && clean.ends_with('\\') {
            self.out.push_str(&clean[..clean.len() - 1]);
            self.out.push('\u{FFFD}');
        } else {
            self.out.push_str(&clean);
        }
        self.last_emitted = Some(tok.clone());
        self.last_was_subst = false;
    }

    pub(crate) fn push_substituted(&mut self, replacement: &str) {
        self.push_substituted_inner(replacement, false);
    }

    pub(crate) fn push_substituted_tainted(&mut self, replacement: &str) {
        self.push_substituted_inner(replacement, true);
    }

    pub(crate) fn push_substituted_with_spans(&mut self, sub: &SubstitutedText) {
        if self.overflowed || self.out.len().saturating_add(sub.text.len()) > MAX_VAR_EXPANDED_BYTES
        {
            self.overflowed = true;
            return;
        }
        let Ok(ts) = tokenize(&sub.text) else {
            let shift = self.out.len();
            self.out.push_str(&sub.text);
            for &(s, e) in &sub.tainted_spans {
                self.tainted_spans.push((s + shift, e + shift));
            }
            self.last_emitted = None;
            self.last_was_subst = true;
            return;
        };
        if ts.is_empty() {
            self.last_was_subst = true;
            return;
        }
        let needs_sep = self
            .last_emitted
            .as_ref()
            .is_some_and(|prev| needs_css_comment_separator(prev, &ts[0].token));
        let norm_eof_bs = ts.last().is_some_and(|l| {
            l.span.offset + l.span.len == sub.text.len()
                && token_ends_with_eof_backslash_escape(&sub.text, l)
        }) && sub.text.ends_with('\\');
        let extra_bytes = usize::from(needs_sep) * 4 + usize::from(norm_eof_bs) * 2;
        if self
            .out
            .len()
            .saturating_add(extra_bytes)
            .saturating_add(sub.text.len())
            > MAX_VAR_EXPANDED_BYTES
        {
            self.overflowed = true;
            return;
        }
        if needs_sep {
            self.out.push_str("/**/");
        }
        let shift = self.out.len();
        if norm_eof_bs {
            self.out.push_str(&sub.text[..sub.text.len() - 1]);
            self.out.push('\u{FFFD}');
        } else {
            self.out.push_str(&sub.text);
        }
        for &(s, e) in &sub.tainted_spans {
            let adj_e = if norm_eof_bs && e == sub.text.len() {
                e + 2
            } else {
                e
            };
            self.tainted_spans.push((s + shift, adj_e + shift));
        }
        self.last_emitted = Some(ts[ts.len() - 1].token.clone());
        self.last_was_subst = true;
    }

    fn push_substituted_inner(&mut self, replacement: &str, tainted: bool) {
        let clean_len = sanitized_css_nul_len(replacement);
        if self.overflowed || self.out.len().saturating_add(clean_len) > MAX_VAR_EXPANDED_BYTES {
            self.overflowed = true;
            return;
        }
        let clean = sanitize_css_nul(replacement);
        let text = clean.as_ref();
        let Ok(ts) = tokenize(text) else {
            let start = self.out.len();
            self.out.push_str(text);
            if tainted && self.out.len() > start {
                self.tainted_spans.push((start, self.out.len()));
            }
            self.last_emitted = None;
            self.last_was_subst = true;
            return;
        };
        if ts.is_empty() {
            // 空代换（如 `--e: ;`）绝不清空 `last_emitted`，确保两侧记号仍接受黏连检查。
            self.last_was_subst = true;
            return;
        }
        let needs_sep = self
            .last_emitted
            .as_ref()
            .is_some_and(|prev| needs_css_comment_separator(prev, &ts[0].token));
        let norm_eof_bs = ts.last().is_some_and(|l| {
            l.span.offset + l.span.len == text.len()
                && token_ends_with_eof_backslash_escape(text, l)
        }) && text.ends_with('\\');
        let extra_bytes = usize::from(needs_sep) * 4 + usize::from(norm_eof_bs) * 2;
        if self
            .out
            .len()
            .saturating_add(extra_bytes)
            .saturating_add(text.len())
            > MAX_VAR_EXPANDED_BYTES
        {
            self.overflowed = true;
            return;
        }
        if needs_sep {
            self.out.push_str("/**/");
        }
        let start = self.out.len();
        if norm_eof_bs {
            self.out.push_str(&text[..text.len() - 1]);
            self.out.push('\u{FFFD}');
        } else {
            self.out.push_str(text);
        }
        if tainted && self.out.len() > start {
            self.tainted_spans.push((start, self.out.len()));
        }
        self.last_emitted = Some(ts[ts.len() - 1].token.clone());
        self.last_was_subst = true;
    }

    pub(crate) fn push_raw_tokens(&mut self, slice: &str) {
        self.push_substituted(slice);
    }
}

/// 判定两个紧邻 CSS 记号直接文本拼接时是否会发生记号黏连（复用 `zenui_css` CSS Syntax Level 3 序列化分隔表）。
pub(crate) fn needs_css_comment_separator(left: &CssToken, right: &CssToken) -> bool {
    needs_token_comment_separator(left, right)
}

/// 将已含系统 `text_scale` 的自定义属性代换文本中的 `px` 维度除回 `text_scale`，
/// 避免 `font-size` 求值阶段对其施加二次缩放。
pub(crate) fn unscale_px_tokens(input: &str, text_scale: f64) -> String {
    let clean = sanitize_css_nul(input);
    let src = clean.as_ref();
    if !text_scale.is_finite() || (text_scale - 1.0).abs() < 1e-9 || text_scale <= 0.0 {
        return src.to_owned();
    }
    let Ok(tokens) = tokenize(src) else {
        return src.to_owned();
    };
    let mut out = String::with_capacity(src.len());
    for tok in &tokens {
        if let CssToken::Dimension { value, unit, .. } = &tok.token
            && unit.eq_ignore_ascii_case("px")
        {
            out.push_str(&format_css_px(*value / text_scale));
        } else {
            out.push_str(&src[tok.span.offset..tok.span.offset + tok.span.len]);
        }
    }
    out
}

/// 在字节预算内将文本转义为 CSS 双引号字符串字面量；超限时在分配前/分配中立即返回 `None`，
/// 防止超大属性值或控制字符 6× 膨胀在触发 `MAX_VAR_EXPANDED_BYTES` 之前造成堆内存放大。
pub(crate) fn try_escape_css_string_literal_bounded(s: &str, max_bytes: usize) -> Option<String> {
    use std::fmt::Write as _;
    if s.len().saturating_add(2) > max_bytes {
        return None;
    }
    let mut out = String::with_capacity(s.len().saturating_add(2).min(max_bytes));
    out.push('"');
    let mut scratch = String::with_capacity(8);
    for ch in s.chars() {
        let needed = match ch {
            '\\' | '"' => 2,
            '\0' => 6,
            '\x01'..='\x1F' | '\x7F' => {
                scratch.clear();
                let _ = write!(scratch, "\\{:x} ", ch as u32);
                scratch.len()
            }
            other => other.len_utf8(),
        };
        if out.len().saturating_add(needed).saturating_add(1) > max_bytes {
            return None;
        }
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\fffd "),
            '\x01'..='\x1F' | '\x7F' => out.push_str(&scratch),
            other => out.push(other),
        }
    }
    out.push('"');
    Some(out)
}

/// 转义任意文本为合法 CSS 双引号字符串字面量（按 CSSOM 字符串序列化转义全部 ASCII 控制字符、`\`、`"` 与 `\0`）。
pub(crate) fn escape_css_string_literal(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\fffd "),
            '\x01'..='\x1F' | '\x7F' => {
                let _ = write!(out, "\\{:x} ", ch as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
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
    // 跳过逗号后前导空白与闭合括号前尾部空白，同时保留 `Delim('\\')` 后的换行边界：
    // 仅含空白或注释的回退视作空串，非空回退起止于安全记号边界。
    let fb_slice = zenui_css::lexer::slice_trimmed_tokens(src, &inner[i + 1..]);
    Some((name.clone(), Some(fb_slice)))
}

/// 判断该 `(origin, importance)` 位置上的 `revert-layer` 是否会回滚 `Origin::Utilities`（及同级旧类声明）：
/// `Utilities(Normal)`、`Utilities(Important)`、`Components(Important)`、`Base(Important)` 均满足；
/// `Inline(Normal)` / `Inline(Important)` 仅回滚 `Inline` 层，回落保留 `Utilities` 层。
pub(crate) const fn reverts_utilities_layer(origin_importance: u8) -> bool {
    let util_normal = super::Origin::Utilities.precedence(super::Importance::Normal);
    let util_imp = super::Origin::Utilities.precedence(super::Importance::Important);
    let inline_imp = super::Origin::Inline.precedence(super::Importance::Important);
    origin_importance == util_normal
        || (origin_importance >= util_imp && origin_importance < inline_imp)
}

/// 优先求值 `direction` 并同时返回追踪记录（支持 `var()` 展开为 `revert`/`revert-layer`、
/// `NodeFacts.direction` / `dir` 属性提示与 `strict_theme_tokens`）。
pub(crate) fn resolve_direction(
    cands: &[RawCandidate],
    custom: &CustomResolver<'_>,
    facts: &Facts,
    inherited: &Inherited,
    has_parent: bool,
    env: &Environment,
    record_trace: bool,
) -> Result<(CascadeDirection, bool, bool, bool, Option<PropertyTrace>), ResolveError> {
    let fallback_dir =
        resolve_facts_direction_hint(facts, !has_parent).unwrap_or(inherited.direction);
    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| cands[i].key);

    let util_normal = super::Origin::Utilities.precedence(super::Importance::Normal);
    let mut chosen: Option<(usize, CssValue, bool)> = None;
    let mut reverted_past_author = false;
    let mut reverted_legacy = false;
    let mut max_ll: Option<u32> = None;
    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if max_ll.is_some_and(|lim| cand.logical_layer >= lim) {
            continue;
        }
        if let Value::Wide(kw) = cand.decl.value {
            match kw.to_css() {
                CssWideKeyword::RevertLayer => {
                    if reverts_utilities_layer(cand.key.origin_importance) {
                        reverted_legacy = true;
                    }
                    max_ll = Some(cand.logical_layer);
                    continue;
                }
                CssWideKeyword::Revert => {
                    // 四档 Origin 均属 Author 原点，且 HTML `dir` 属 Author 表现提示；
                    // `revert` 回滚全部 Author 候选与 `dir` 提示至继承方向。
                    if cand.key.origin_importance >= util_normal {
                        reverted_legacy = true;
                    }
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
            match substitute_resolved_vars_checked(
                &raw,
                custom,
                facts,
                StrictMissing::from_env(env),
                0,
            )? {
                Some(sub) => match reparse_substituted_value("direction", &sub.text) {
                    Some(parsed_val)
                        if env
                            .capability
                            .check_substituted_property_value(
                                StandardProperty::Direction,
                                &parsed_val,
                                &sub.text,
                            )
                            .is_ok() =>
                    {
                        match parsed_val {
                            CssValue::Wide(CssWideKeyword::RevertLayer) => {
                                if reverts_utilities_layer(cand.key.origin_importance) {
                                    reverted_legacy = true;
                                }
                                max_ll = Some(cand.logical_layer);
                                continue;
                            }
                            CssValue::Wide(CssWideKeyword::Revert) => {
                                if cand.key.origin_importance >= util_normal {
                                    reverted_legacy = true;
                                }
                                reverted_past_author = true;
                                break;
                            }
                            other => (other, false),
                        }
                    }
                    _ => (CssValue::Wide(CssWideKeyword::Inherit), true),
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
        return Ok((dir, false, false, reverted_legacy, trace));
    };
    let winner = &cands[idx];
    let utilities_or_above = winner.key.origin_importance >= util_normal || reverted_legacy;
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
    Ok((dir, true, utilities_or_above, reverted_legacy, trace))
}

/// 在标准属性或简写中执行记号级 `var()` / `attr()` 互递归代换（含记号邻接安全、
/// `strict_theme_tokens` 严格检查与 `attr()` 污点字节区间追踪）。
pub(crate) fn substitute_resolved_vars_checked(
    input: &str,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: StrictMissing<'_>,
    depth: usize,
) -> Result<Option<SubstitutedText>, ResolveError> {
    let mut active_attrs = Vec::new();
    let mut remaining_steps = MAX_SUBST_STEPS;
    match substitute_resolved_vars_with_attrs(
        input,
        custom,
        facts,
        strict_missing,
        false,
        &mut active_attrs,
        depth,
        &mut remaining_steps,
    )? {
        StandardSubOutcome::Value(sub) => Ok(Some(sub)),
        StandardSubOutcome::Invalid | StandardSubOutcome::Cycle(_) => Ok(None),
    }
}

/// 供 `font-size` 专用的 `var()` / `attr()` 代换入口：优先读取自定义属性的精确去缩放字体轨道串，
/// 确保混合 `calc(1rem + 1px)` 及多跳 `@property` / 未注册链在 `text_scale != 1.0` 下代数精确。
pub(crate) fn substitute_resolved_vars_for_font_size(
    input: &str,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: StrictMissing<'_>,
    depth: usize,
) -> Result<Option<SubstitutedText>, ResolveError> {
    let mut active_attrs = Vec::new();
    let mut remaining_steps = MAX_SUBST_STEPS;
    match substitute_resolved_vars_with_attrs(
        input,
        custom,
        facts,
        strict_missing,
        true,
        &mut active_attrs,
        depth,
        &mut remaining_steps,
    )? {
        StandardSubOutcome::Value(sub) => Ok(Some(sub)),
        StandardSubOutcome::Invalid | StandardSubOutcome::Cycle(_) => Ok(None),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn substitute_resolved_vars_with_attrs(
    input: &str,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: StrictMissing<'_>,
    for_font_size: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> Result<StandardSubOutcome, ResolveError> {
    if depth > MAX_VAR_DEPTH {
        return Err(ResolveError::EvalDepthExceeded {
            property: input.chars().take(64).collect(),
        });
    }
    if input.len() > MAX_VAR_EXPANDED_BYTES {
        return Err(ResolveError::EvalDepthExceeded {
            property: input.chars().take(64).collect(),
        });
    }
    if !has_real_var_or_attr_token(input) {
        if sanitized_css_nul_len(input) > MAX_VAR_EXPANDED_BYTES {
            return Err(ResolveError::EvalDepthExceeded {
                property: input.chars().take(64).collect(),
            });
        }
        return Ok(StandardSubOutcome::Value(SubstitutedText {
            text: sanitize_css_nul(input).into_owned(),
            tainted_spans: Vec::new(),
        }));
    }
    if depth == 0
        && let Err(err) = validate_declaration_value_str(input, false, true)
    {
        if err.message().contains("maximum depth") {
            return Err(ResolveError::EvalDepthExceeded {
                property: input.chars().take(64).collect(),
            });
        }
        return Ok(StandardSubOutcome::Invalid);
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(StandardSubOutcome::Invalid);
    };
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut prev_end = tokens.first().map_or(0, |t| t.span.offset);
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            consume_subst_step(remaining_steps, input)?;
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(StandardSubOutcome::Invalid);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(input, inner) else {
                return Ok(StandardSubOutcome::Invalid);
            };
            match custom.lookup_for_var(&var_name) {
                VarLookup::Valid {
                    value,
                    attr_tainted,
                } => {
                    let rep = if for_font_size
                        && let Some(unscaled) = custom.lookup_font_size_unscaled(&var_name)
                    {
                        unscaled
                    } else {
                        value.as_str()
                    };
                    if attr_tainted {
                        writer.push_substituted_tainted(rep);
                    } else {
                        writer.push_substituted(rep);
                    }
                }
                VarLookup::GuaranteedInvalid => {
                    if let Some(fb_raw) = fb {
                        match substitute_resolved_vars_with_attrs(
                            fb_raw,
                            custom,
                            facts,
                            strict_missing,
                            for_font_size,
                            active_attrs,
                            depth + 1,
                            remaining_steps,
                        )? {
                            StandardSubOutcome::Value(sub) => {
                                writer.push_substituted_with_spans(&sub);
                            }
                            other => return Ok(other),
                        }
                    } else {
                        return Ok(StandardSubOutcome::Invalid);
                    }
                }
                VarLookup::Missing(missing_name) => {
                    if let Some(fb_raw) = fb {
                        match substitute_resolved_vars_with_attrs(
                            fb_raw,
                            custom,
                            facts,
                            strict_missing,
                            for_font_size,
                            active_attrs,
                            depth + 1,
                            remaining_steps,
                        )? {
                            StandardSubOutcome::Value(sub) => {
                                writer.push_substituted_with_spans(&sub);
                            }
                            other => return Ok(other),
                        }
                    } else {
                        if strict_missing.is_strict(&missing_name) {
                            return Err(ResolveError::MissingThemeToken { name: missing_name });
                        }
                        return Ok(StandardSubOutcome::Invalid);
                    }
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(StandardSubOutcome::Invalid);
            };
            let inner = &tokens[i + 1..close_idx];
            match eval_attr_in_standard_prop(
                input,
                inner,
                custom,
                facts,
                strict_missing,
                for_font_size,
                active_attrs,
                depth,
                remaining_steps,
            )? {
                StandardAttrOutcome::Present(rep) => writer.push_substituted_tainted(&rep),
                StandardAttrOutcome::EmptyString => writer.push_substituted_tainted("\"\""),
                StandardAttrOutcome::EmptyFallback => writer.push_substituted(""),
                StandardAttrOutcome::Fallback {
                    attr_name,
                    fallback: fb_raw,
                } => {
                    // W3C CSS Values 5：`attr()` 回退求值期间保持当前属性名在活跃栈上，
                    // 非空回退产出带有 `attr()` 污点，展开为空则不染污。
                    active_attrs.push(attr_name.to_owned());
                    let fb_res = substitute_resolved_vars_with_attrs(
                        fb_raw,
                        custom,
                        facts,
                        strict_missing,
                        for_font_size,
                        active_attrs,
                        depth + 1,
                        remaining_steps,
                    );
                    active_attrs.pop();
                    match fb_res? {
                        StandardSubOutcome::Value(sub_fb) => {
                            let trimmed = trim_end_css_ws(&sub_fb.text);
                            if !trimmed.trim_ascii().is_empty() {
                                writer.push_substituted_tainted(trimmed);
                            } else {
                                writer.push_substituted(trimmed);
                            }
                        }
                        StandardSubOutcome::Invalid => return Ok(StandardSubOutcome::Invalid),
                        StandardSubOutcome::Cycle(entry) => {
                            if entry == attr_name {
                                return Ok(StandardSubOutcome::Invalid);
                            }
                            return Ok(StandardSubOutcome::Cycle(entry));
                        }
                    }
                }
                StandardAttrOutcome::Invalid => return Ok(StandardSubOutcome::Invalid),
                StandardAttrOutcome::Cycle(entry) => {
                    return Ok(StandardSubOutcome::Cycle(entry));
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded {
                    property: "attr()".to_owned(),
                });
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        let gap = &input[prev_end..tok.span.offset];
        let tok_end = tok.span.offset + tok.span.len;
        writer.push_literal_with_gap(&tok.token, gap, &input[tok.span.offset..tok_end]);
        prev_end = tok_end;
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return Err(ResolveError::EvalDepthExceeded {
                property: input.chars().take(64).collect(),
            });
        }
        i += 1;
    }
    Ok(StandardSubOutcome::Value(writer.into_substituted()))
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

pub(super) type WinningVarRaw = (
    String,
    Vec<CustomPropId>,
    Option<CascadeKey>,
    CascadeKey,
    bool,
);

pub(super) fn winning_candidate_var_raw(
    cands: &[PhysicalCandidate],
    target_prop: StandardProperty,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    dir: CascadeDirection,
    env: &Environment,
) -> Result<Option<WinningVarRaw>, ResolveError> {
    let include_font_rel = target_prop == StandardProperty::FontSize;
    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| {
        (
            cands[i].key.origin_importance,
            !cands[i].from_legacy_utility,
            cands[i].key,
        )
    });
    let mut max_ll: Option<u32> = None;
    let mut reverted_legacy = false;

    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if max_ll.is_some_and(|lim| cand.logical_layer >= lim)
            || (cand.from_legacy_utility && reverted_legacy)
        {
            continue;
        }
        match &cand.expanded {
            ExpandedDecl::Direct {
                value: CssValue::Wide(CssWideKeyword::RevertLayer),
                ..
            } => {
                if reverts_utilities_layer(cand.key.origin_importance) {
                    reverted_legacy = true;
                }
                max_ll = Some(cand.logical_layer);
                continue;
            }
            ExpandedDecl::Direct {
                value: CssValue::Wide(CssWideKeyword::Revert),
                ..
            } => {
                return Ok(None);
            }
            ExpandedDecl::Direct {
                value,
                raw_var_text,
                ..
            } if css_value_contains_var(value) || css_value_contains_attr(value) => {
                let raw = raw_var_text
                    .clone()
                    .unwrap_or_else(|| serialize_css_value_raw(value));
                if custom.references_deferred_for(&raw, include_font_rel) {
                    return Ok(Some((raw, Vec::new(), None, cand.key, reverted_legacy)));
                }
                // 若 `var()` / `attr()` 展开为 `revert` / `revert-layer`，继续检查下层候选是否含字号/行高循环。
                if let Some(sub) = substitute_resolved_vars_checked(
                    &raw,
                    custom,
                    facts,
                    StrictMissing::DISABLED,
                    0,
                )? {
                    match reparse_substituted_value(target_prop.css_name(), &sub.text) {
                        Some(CssValue::Wide(CssWideKeyword::RevertLayer)) => {
                            if reverts_utilities_layer(cand.key.origin_importance) {
                                reverted_legacy = true;
                            }
                            max_ll = Some(cand.logical_layer);
                            continue;
                        }
                        Some(CssValue::Wide(CssWideKeyword::Revert)) => {
                            return Ok(None);
                        }
                        _ => {}
                    }
                }
                return Ok(Some((raw, Vec::new(), None, cand.key, reverted_legacy)));
            }
            ExpandedDecl::PendingShorthand {
                shorthand,
                raw_text,
                ..
            } => {
                let shorthand_key = (*shorthand == StandardProperty::Font).then_some(cand.key);
                let (slice, wrappers) = if *shorthand == StandardProperty::Font {
                    custom.font_shorthand_cycle_slice_and_wrappers(raw_text, target_prop)
                } else {
                    (raw_text.clone(), Vec::new())
                };
                if !slice.is_empty() && custom.references_deferred_for(&slice, include_font_rel) {
                    return Ok(Some((
                        slice,
                        wrappers,
                        shorthand_key,
                        cand.key,
                        reverted_legacy,
                    )));
                }
                if let Some(sub) = substitute_resolved_vars_checked(
                    raw_text,
                    custom,
                    facts,
                    StrictMissing::DISABLED,
                    0,
                )? && let Some(pairs) =
                    expand_shorthand_after_var(*shorthand, &sub.text, dir, env.capability)
                    && let Some((_, val)) = pairs.into_iter().find(|(p, _)| *p == target_prop)
                {
                    match val {
                        CssValue::Wide(CssWideKeyword::RevertLayer) => {
                            if reverts_utilities_layer(cand.key.origin_importance) {
                                reverted_legacy = true;
                            }
                            max_ll = Some(cand.logical_layer);
                            continue;
                        }
                        CssValue::Wide(CssWideKeyword::Revert) => {
                            return Ok(None);
                        }
                        _ => {}
                    }
                }
                return Ok((!slice.is_empty()).then_some((
                    slice,
                    wrappers,
                    shorthand_key,
                    cand.key,
                    reverted_legacy,
                )));
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}
