//! `@supports` 条件解析器（含 `FullCascade` 下的 `<general-enclosed>`）。

use crate::at_rule::{MAX_QUERY_DEPTH, SupportsCondition};
use crate::at_rule_tokens::{
    find_top_level_colon, render_tokens, render_tokens_raw, skip_ws, take_paren, trim_ws,
    validate_general_enclosed_tokens,
};
use crate::lexer::{CssToken, ParseError, SpannedToken, step_delim};
use crate::selector::SelectorProfile;

const MAX_SUPPORTS_OPS: usize = 64;

pub(crate) fn parse_supports_root(
    src: &str,
    tokens: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
) -> Result<SupportsCondition, ParseError> {
    let mut ops = 0usize;
    parse_supports_condition_depth(src, tokens, pos, profile, 0, &mut ops)
}

fn is_budget_limit_error(err: &ParseError) -> bool {
    let msg = err.message();
    msg.contains("maximum depth") || msg.contains("maximum operator count")
}

/// 按 CSS Conditional Rules Level 3 解析 `<supports-condition>`：
/// 要么是单个 `not <supports-in-parens>`，要么是同质 `and` 链或同质 `or` 链；
/// 混用 `and`/`or` 或在 `and`/`or` 后直接写未加括号的 `not` 必须显式加括号。
fn parse_supports_condition_depth(
    src: &str,
    tokens: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    depth: usize,
    ops: &mut usize,
) -> Result<SupportsCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@supports` condition nesting exceeds maximum depth",
            tokens.get(*pos).map_or(0, |t| t.span.offset),
        ));
    }
    skip_ws(tokens, pos);
    let Some(tok) = tokens.get(*pos) else {
        return Err(ParseError::new("expected `@supports` condition", 0));
    };
    if let CssToken::Ident(kw) = &tok.token
        && kw.eq_ignore_ascii_case("not")
    {
        *ops += 1;
        if *ops > MAX_SUPPORTS_OPS {
            return Err(ParseError::new(
                "`@supports` condition exceeds maximum operator count",
                tok.span.offset,
            ));
        }
        *pos += 1;
        let inner = parse_supports_in_parens_depth(src, tokens, pos, profile, depth + 1, ops)?;
        return Ok(SupportsCondition::Not(Box::new(inner)));
    }
    let mut lhs = parse_supports_in_parens_depth(src, tokens, pos, profile, depth, ops)?;
    let mut chain_is_and: Option<bool> = None;
    loop {
        skip_ws(tokens, pos);
        let Some(SpannedToken {
            token: CssToken::Ident(kw),
            span,
        }) = tokens.get(*pos)
        else {
            break;
        };
        let is_and = if kw.eq_ignore_ascii_case("and") {
            true
        } else if kw.eq_ignore_ascii_case("or") {
            false
        } else {
            break;
        };
        if let Some(prev_is_and) = chain_is_and
            && prev_is_and != is_and
        {
            return Err(ParseError::new(
                "mixed `and`/`or` in `@supports` requires parentheses",
                span.offset,
            ));
        }
        chain_is_and = Some(is_and);
        *ops += 1;
        if *ops > MAX_SUPPORTS_OPS {
            return Err(ParseError::new(
                "`@supports` condition exceeds maximum operator count",
                span.offset,
            ));
        }
        *pos += 1;
        let rhs = parse_supports_in_parens_depth(src, tokens, pos, profile, depth, ops)?;
        lhs = if is_and {
            SupportsCondition::And(Box::new(lhs), Box::new(rhs))
        } else {
            SupportsCondition::Or(Box::new(lhs), Box::new(rhs))
        };
    }
    Ok(lhs)
}

fn parse_supports_in_parens_depth(
    src: &str,
    tokens: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    depth: usize,
    ops: &mut usize,
) -> Result<SupportsCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@supports` condition nesting exceeds maximum depth",
            tokens.get(*pos).map_or(0, |t| t.span.offset),
        ));
    }
    skip_ws(tokens, pos);
    let Some(tok) = tokens.get(*pos) else {
        return Err(ParseError::new("expected `@supports` condition", 0));
    };
    let offset = tok.span.offset;
    match &tok.token {
        CssToken::Function(name) if name.eq_ignore_ascii_case("selector") => {
            *pos += 1;
            let inner = take_paren(tokens, pos, offset)?;
            let text = render_tokens(inner);
            // 按 CSS Conditional Rules Level 4，未知选择器在 `selector(...)` 内不报错，
            // 仅在静态求值阶段返回 false。
            Ok(SupportsCondition::Selector(text))
        }
        CssToken::Function(name)
            if profile == SelectorProfile::FullCascade
                && (name.eq_ignore_ascii_case("font-tech")
                    || name.eq_ignore_ascii_case("font-format")) =>
        {
            let is_tech = name.eq_ignore_ascii_case("font-tech");
            *pos += 1;
            let inner = take_paren(tokens, pos, offset)?;
            let trimmed = trim_ws(inner);
            // CSS Conditional Rules Level 5：`font-tech(<font-tech>)` 与 `font-format(<font-format>)`
            // 仅接受单个未加引号的 `<ident>`（引号串/空参/多记号回退 `<general-enclosed>` 求值为 `false`）。
            if let [
                SpannedToken {
                    token: CssToken::Ident(arg),
                    ..
                },
            ] = trimmed
            {
                let lower = arg.to_ascii_lowercase();
                if is_tech {
                    Ok(SupportsCondition::FontTech(lower))
                } else {
                    Ok(SupportsCondition::FontFormat(lower))
                }
            } else {
                validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                Ok(SupportsCondition::GeneralEnclosed)
            }
        }
        CssToken::Function(_) if profile == SelectorProfile::FullCascade => {
            *pos += 1;
            let inner = take_paren(tokens, pos, offset)?;
            validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
            Ok(SupportsCondition::GeneralEnclosed)
        }
        CssToken::LeftParen => {
            *pos += 1;
            let inner = take_paren(tokens, pos, offset)?;
            match parse_supports_paren_inner(src, inner, offset, profile, depth, ops) {
                Ok(cond) => Ok(cond),
                Err(err)
                    if profile == SelectorProfile::FullCascade && !is_budget_limit_error(&err) =>
                {
                    validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                    Ok(SupportsCondition::GeneralEnclosed)
                }
                Err(err) => Err(err),
            }
        }
        _ => Err(ParseError::new(
            "expected `(...)`, `not (...)`, or `selector(...)` in `@supports`",
            offset,
        )),
    }
}

fn parse_supports_paren_inner(
    src: &str,
    inner: &[SpannedToken],
    offset: usize,
    profile: SelectorProfile,
    depth: usize,
    ops: &mut usize,
) -> Result<SupportsCondition, ParseError> {
    let trimmed = trim_ws(inner);
    // 区分嵌套条件 `(not (...))` / `((...) and (...))` 与声明 `(prop: val)`；
    // `(not: value)` 中 `not` 后紧跟冒号，按声明查询解析。
    let second_non_ws = trimmed
        .iter()
        .skip(1)
        .find(|t| !matches!(t.token, CssToken::Whitespace))
        .map(|t| &t.token);
    let is_nested_cond = matches!(trimmed.first().map(|t| &t.token), Some(CssToken::LeftParen))
        || (matches!(
            trimmed.first().map(|t| &t.token),
            Some(CssToken::Ident(kw)) if kw.eq_ignore_ascii_case("not")
        ) && !matches!(second_non_ws, Some(CssToken::Colon)))
        || matches!(
            trimmed.first().map(|t| &t.token),
            Some(CssToken::Function(f))
                if f.eq_ignore_ascii_case("selector") || profile == SelectorProfile::FullCascade
        );
    if is_nested_cond {
        let mut sub_pos = 0;
        let cond =
            parse_supports_condition_depth(src, trimmed, &mut sub_pos, profile, depth + 1, ops)?;
        skip_ws(trimmed, &mut sub_pos);
        if let Some(extra) = trimmed.get(sub_pos) {
            return Err(ParseError::new(
                format!(
                    "unexpected trailing token `{:?}` in `@supports` group",
                    extra.token
                ),
                extra.span.offset,
            ));
        }
        return Ok(cond);
    }
    if let Some(colon) = find_top_level_colon(inner) {
        let left = trim_ws(&inner[..colon]);
        let raw_right = &inner[colon + 1..];
        let right = trim_ws(raw_right);
        let [
            SpannedToken {
                token: CssToken::Ident(prop),
                ..
            },
        ] = left
        else {
            return Err(ParseError::new(
                "expected single property name in `@supports (prop: val)`",
                offset,
            ));
        };
        if right.is_empty() && !prop.starts_with("--") {
            return Err(ParseError::new(
                format!("missing value for `{prop}` in `@supports`"),
                offset,
            ));
        }
        // `@supports (prop: val)` 只包含单条声明，不允许顶层分号（如 `(display: flex;)`）或错配分组。
        let mut stack = Vec::new();
        for tok in right {
            if matches!(tok.token, CssToken::Semicolon) && stack.is_empty() {
                return Err(ParseError::new(
                    "unexpected `;` inside `@supports (prop: val)`",
                    tok.span.offset,
                ));
            }
            step_delim(&mut stack, &tok.token)
                .map_err(|msg| ParseError::new(msg, tok.span.offset))?;
        }
        if !stack.is_empty() {
            return Err(ParseError::new(
                "unterminated delimiter inside `@supports (prop: val)`",
                offset,
            ));
        }
        let property = if prop.starts_with("--") {
            prop.clone()
        } else {
            prop.to_ascii_lowercase()
        };
        // 长值（含大量填充空白或长内部注释）保留原始源码跨度，避免词法重渲染折叠后绕过下游字节预算；
        // 短值继续走记号渲染以保持既有注释分隔与转义规范化行为不变。
        let raw_trimmed_len = crate::lexer::slice_trimmed_tokens(src, right).len();
        let value = if raw_trimmed_len > 512 {
            let slice_tokens = if property.starts_with("--") {
                raw_right
            } else {
                right
            };
            crate::lexer::normalize_token_slice(src, slice_tokens)
        } else if property.starts_with("--") {
            render_tokens_raw(raw_right)
        } else {
            render_tokens(right)
        };
        return Ok(SupportsCondition::Declaration { property, value });
    }
    Err(ParseError::new(
        "invalid `@supports` parenthesized condition",
        offset,
    ))
}
