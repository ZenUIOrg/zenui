//! 记号级 `var()` / `attr()` 词法扫描、安全代换、复解析与 `direction` 优先求值辅助。

use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::parser::parse_inline_style;
use zenui_css::value::{CssValue, CssWideKeyword};

use super::Origin;
use super::computed::Inherited;
use super::facts::{Environment, Facts, ResolveError};
use super::matcher::resolve_facts_direction_hint;
use super::property::{CustomPropId, PropertyId};
use super::resolve::{MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace, RawCandidate};
use super::resolve_custom::{CustomResolver, VarLookup};
use super::shorthand::serialize_css_value_raw;
use super::types::CascadeDirection;
use super::value::{Value, css_value_contains_var};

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

/// 词法级判定字符串中是否真正包含 `var(...)` 函数记号（排除字符串字面量与 `myvar(` 假阳性）。
pub(crate) fn has_real_var_token(s: &str) -> bool {
    if !contains_var_call_ascii(s) {
        return false;
    }
    let Ok(tokens) = tokenize(s) else {
        return false;
    };
    tokens
        .iter()
        .any(|t| matches!(&t.token, CssToken::Function(n) if n.eq_ignore_ascii_case("var")))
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
    if !contains_var_call_ascii(raw) {
        return Vec::new();
    }
    let Ok(tokens) = tokenize(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, _)) = split_var_args(raw, inner)
                && let Ok(PropertyId::Custom(cid)) = PropertyId::try_from_css_name(&var_name)
                && !out.contains(&cid)
            {
                out.push(cid);
            }
        }
        i += 1;
    }
    out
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

/// 在保留 CSS 记号边界的前提下拼接代换文本：若相邻非空白记号直接拼接会被词法器合并为
/// 单一新记号（例如 `10` + `px` -> `10px`），插入空注释 `/**/` 保持记号独立。
pub(crate) fn push_token_safe(
    out: &mut String,
    prev_tok: Option<&CssToken>,
    replacement: &str,
    next_tok: Option<&CssToken>,
) {
    let rep_tokens = tokenize(replacement).ok();
    let rep_first = rep_tokens
        .as_ref()
        .and_then(|ts| ts.first())
        .map(|t| &t.token);
    let rep_last = rep_tokens
        .as_ref()
        .and_then(|ts| ts.last())
        .map(|t| &t.token);

    if let (Some(prev), Some(first)) = (prev_tok, rep_first)
        && needs_css_comment_separator(prev, first)
    {
        out.push_str("/**/");
    }
    out.push_str(replacement);
    if let (Some(last), Some(next)) = (rep_last, next_tok)
        && needs_css_comment_separator(last, next)
    {
        out.push_str("/**/");
    }
}

/// 判定两个紧邻 CSS 记号直接文本拼接时是否会发生记号黏连（CSS Syntax 3 序列化分隔表）。
fn needs_css_comment_separator(left: &CssToken, right: &CssToken) -> bool {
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
                | CssToken::Number { .. }
                | CssToken::Dimension { .. }
                | CssToken::Delim('-'),
        ) | (CssToken::Delim('@'), CssToken::Ident(_))
            | (CssToken::Delim('/'), CssToken::Delim('*'))
            | (CssToken::Delim('<'), CssToken::Delim('!'))
            | (CssToken::Delim('-'), CssToken::Delim('-'))
            | (
                CssToken::Delim('-'),
                CssToken::Ident(_) | CssToken::Number { .. } | CssToken::Dimension { .. }
            )
            | (
                CssToken::Delim('+'),
                CssToken::Number { .. } | CssToken::Dimension { .. }
            )
            | (
                CssToken::Delim('.'),
                CssToken::Number { .. } | CssToken::Dimension { .. }
            )
            | (CssToken::Delim('!'), CssToken::Ident(_))
    )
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

/// 解析 `attr(<name> [string]? [, <fallback>]?)` 并产出对应的 CSS 字符串文本。
pub(crate) fn eval_attr_tokens_to_css_string(
    src: &str,
    inner: &[SpannedToken],
    facts: &Facts,
) -> Option<String> {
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
    if let Some(SpannedToken {
        token: CssToken::Ident(ty),
        ..
    }) = inner.get(i)
        && ty.eq_ignore_ascii_case("string")
    {
        i += 1;
        while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
            i += 1;
        }
    }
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

    if let Some(attr_val) = facts.subject().and_then(|n| n.attr(attr_name)) {
        return Some(escape_css_string_literal(attr_val));
    }
    if let Some(fb) = fallback_raw {
        if fb.is_empty() {
            return Some("\"\"".to_owned());
        }
        return Some(fb.to_owned());
    }
    Some("\"\"".to_owned())
}

pub(crate) fn expand_attr_in_text(input: &str, facts: &Facts) -> Option<String> {
    if !input.to_ascii_lowercase().contains("attr(") {
        return Some(input.to_owned());
    }
    let tokens = tokenize(input).ok()?;
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let close_idx = find_matching_paren(&tokens, i)?;
            let inner = &tokens[i + 1..close_idx];
            if let Some(rep) = eval_attr_tokens_to_css_string(input, inner, facts) {
                out.push_str(&rep);
                i = close_idx + 1;
                continue;
            }
        }
        out.push_str(&input[tok.span.offset..tok.span.offset + tok.span.len]);
        i += 1;
    }
    Some(out)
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
    env: &Environment,
    record_trace: bool,
) -> Result<(CascadeDirection, Option<PropertyTrace>), ResolveError> {
    let fallback_dir = resolve_facts_direction_hint(facts).unwrap_or(inherited.direction);
    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| cands[i].key);

    let mut chosen: Option<(usize, CssValue, bool)> = None;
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
                    if cand.origin == Origin::Base {
                        break;
                    }
                    active.retain(|&i| cands[i].origin == Origin::Base);
                    continue;
                }
                other => {
                    chosen = Some((idx, CssValue::Wide(other), false));
                    break;
                }
            }
        }
        let val = cand.decl.value.to_css_value();
        let (effective, iacvt) = if css_value_contains_var(&val) {
            let raw = cand
                .decl
                .value
                .raw_var_text()
                .unwrap_or_else(|| serialize_css_value_raw(&val));
            match substitute_resolved_vars_checked(&raw, custom, env.strict_theme_tokens, 0)? {
                Some(sub) => match reparse_substituted_value("direction", &sub) {
                    Some(CssValue::Wide(CssWideKeyword::RevertLayer)) => {
                        let win_ll = cand.logical_layer;
                        active.retain(|&i| cands[i].logical_layer < win_ll);
                        continue;
                    }
                    Some(CssValue::Wide(CssWideKeyword::Revert)) => {
                        if cand.origin == Origin::Base {
                            break;
                        }
                        active.retain(|&i| cands[i].origin == Origin::Base);
                        continue;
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
        return Ok((fallback_dir, None));
    };
    let winner = &cands[idx];
    let dir = match effective {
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

/// 在标准属性或简写中执行记号级 `var()` 代换（含记号邻接安全与 `strict_theme_tokens` 严格检查）。
pub(crate) fn substitute_resolved_vars_checked(
    input: &str,
    custom: &CustomResolver<'_>,
    strict_missing: bool,
    depth: usize,
) -> Result<Option<String>, ResolveError> {
    if depth > MAX_VAR_DEPTH {
        return Err(ResolveError::EvalDepthExceeded {
            property: input.chars().take(64).collect(),
        });
    }
    if !has_real_var_token(input) {
        return Ok(Some(input.to_owned()));
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(None);
    };
    let mut out = String::with_capacity(input.len());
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
                VarLookup::Valid(val) => val,
                VarLookup::GuaranteedInvalid => {
                    if let Some(fb_raw) = fb {
                        match substitute_resolved_vars_checked(
                            fb_raw,
                            custom,
                            strict_missing,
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
                        match substitute_resolved_vars_checked(
                            fb_raw,
                            custom,
                            strict_missing,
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
            let prev_tok = i
                .checked_sub(1)
                .and_then(|p| tokens.get(p))
                .map(|t| &t.token);
            let next_tok = tokens.get(close_idx + 1).map(|t| &t.token);
            push_token_safe(&mut out, prev_tok, &rep, next_tok);
            if out.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            i = close_idx + 1;
            continue;
        }
        out.push_str(&input[tok.span.offset..tok.span.offset + tok.span.len]);
        i += 1;
    }
    Ok(Some(out))
}
