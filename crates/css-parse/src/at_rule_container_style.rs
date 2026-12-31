//! `@container style(...)` 样式查询解析器。

use crate::at_rule::{MAX_CONDITION_OPS, MAX_QUERY_DEPTH};
use crate::at_rule_tokens::{
    find_top_level_colon, skip_ws, take_paren, trim_ws, validate_general_enclosed_tokens,
};
use crate::lexer::{CssToken, ParseError, SpannedToken};
pub use zenui_css_ir::at_rule::{StyleCondition, StyleFeature};

/// `@container style(...)` 内部解析错误分类：
/// - `Hard`：超深/超预算或非法定界符/坏记号，任何层级均直接失败；
/// - `TrailingTokens`：`style(...)` 顶层非法尾随记号或混用 `and`/`or`，在 `style(...)` 顶层拒绝整条查询，
///   但在内嵌括号组 `(...)` 内可按 `<general-enclosed>` 降级；
/// - `GeneralEnclosed`：空 `style()`、悬空 `not`/`and`/`or` 或 `not foo`，外层可按 `<general-enclosed>` 降级。
pub(crate) enum StyleParseErr {
    Hard(ParseError),
    TrailingTokens(ParseError),
    GeneralEnclosed(ParseError),
}

impl StyleParseErr {
    pub(crate) fn into_parse_error(self) -> ParseError {
        match self {
            Self::Hard(e) | Self::TrailingTokens(e) | Self::GeneralEnclosed(e) => e,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoolOp {
    And,
    Or,
}

/// 解析 `style(...)` 内部的 `<style-query>`。
pub(crate) fn parse_style_query_condition(
    src: &str,
    tokens: &[SpannedToken],
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, StyleParseErr> {
    if depth > MAX_QUERY_DEPTH {
        return Err(StyleParseErr::Hard(ParseError::new(
            "`@container style()` nesting exceeds maximum depth",
            tokens.first().map_or(0, |t| t.span.offset),
        )));
    }
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Err(StyleParseErr::GeneralEnclosed(ParseError::new(
            "empty `style()` container query",
            0,
        )));
    }
    // 含顶层冒号时按 `<style-feature>` 声明语法解析（如 `style(--x: 1)` / `style(color: red)`）。
    if find_top_level_colon(trimmed).is_some() {
        return Ok(StyleCondition::Feature(parse_style_feature(
            src, trimmed, depth,
        )?));
    }
    // 单个标识符：自定义属性布尔查询 `style(--x)` 或不支持的标准属性布尔查询 `style(color)`。
    if let [
        SpannedToken {
            token: CssToken::Ident(name),
            span,
        },
    ] = trimmed
    {
        if name.eq_ignore_ascii_case("not") {
            return Err(StyleParseErr::GeneralEnclosed(ParseError::new(
                "dangling `not` in `@container style()`",
                span.offset,
            )));
        }
        if name.starts_with("--") && name.len() >= 3 {
            return Ok(StyleCondition::Feature(StyleFeature::CustomProp {
                name: name.clone(),
                value: None,
            }));
        }
        return Ok(StyleCondition::Feature(StyleFeature::Unsupported));
    }
    // `not <style-in-parens>`
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.first()
        && kw.eq_ignore_ascii_case("not")
    {
        let mut pos = 1;
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            return Err(StyleParseErr::GeneralEnclosed(ParseError::new(
                "dangling `not` in `@container style()`",
                trimmed[0].span.offset,
            )));
        }
        let inner = parse_style_in_parens(src, trimmed, &mut pos, depth + 1, ops)?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(StyleParseErr::TrailingTokens(ParseError::new(
                "unexpected token after `not (...)` in `@container style()`",
                extra.span.offset,
            )));
        }
        return Ok(StyleCondition::Not(Box::new(inner)));
    }
    // 括号组或未知函数构成的 `and`/`or` 链。
    if matches!(
        trimmed[0].token,
        CssToken::LeftParen | CssToken::Function(_)
    ) {
        return parse_style_chain(src, trimmed, depth, ops);
    }
    validate_general_enclosed_tokens(trimmed, MAX_QUERY_DEPTH.saturating_sub(depth))
        .map_err(StyleParseErr::Hard)?;
    Ok(StyleCondition::Feature(StyleFeature::Unsupported))
}

fn parse_style_chain(
    src: &str,
    trimmed: &[SpannedToken],
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, StyleParseErr> {
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolOp> = None;

    while pos < trimmed.len() {
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            break;
        }
        if !items.is_empty() {
            let Some(SpannedToken {
                token: CssToken::Ident(kw),
                span,
            }) = trimmed.get(pos)
            else {
                return Err(StyleParseErr::TrailingTokens(ParseError::new(
                    "expected `and` or `or` in `@container style()`",
                    trimmed[pos].span.offset,
                )));
            };
            let next_op = if kw.eq_ignore_ascii_case("and") {
                BoolOp::And
            } else if kw.eq_ignore_ascii_case("or") {
                BoolOp::Or
            } else {
                return Err(StyleParseErr::TrailingTokens(ParseError::new(
                    "expected `and` or `or` in `@container style()`",
                    span.offset,
                )));
            };
            if let Some(prev) = combinator
                && prev != next_op
            {
                return Err(StyleParseErr::TrailingTokens(ParseError::new(
                    "cannot mix `and` and `or` in `@container style()` without parentheses",
                    span.offset,
                )));
            }
            combinator = Some(next_op);
            *ops += 1;
            if *ops > MAX_CONDITION_OPS {
                return Err(StyleParseErr::Hard(ParseError::new(
                    "`@container` condition exceeds maximum operator count",
                    span.offset,
                )));
            }
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(StyleParseErr::GeneralEnclosed(ParseError::new(
                    "trailing `and`/`or` in `@container style()`",
                    span.offset,
                )));
            }
        }
        items.push(parse_style_in_parens(
            src,
            trimmed,
            &mut pos,
            depth + 1,
            ops,
        )?);
    }

    if items.len() == 1 {
        Ok(items.pop().expect("checked single item"))
    } else if combinator == Some(BoolOp::Or) {
        Ok(StyleCondition::Or(items))
    } else {
        Ok(StyleCondition::And(items))
    }
}

fn parse_style_in_parens(
    src: &str,
    trimmed: &[SpannedToken],
    pos: &mut usize,
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, StyleParseErr> {
    if matches!(trimmed[*pos].token, CssToken::LeftParen) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open).map_err(StyleParseErr::Hard)?;
        match parse_style_query_condition(src, inner, depth, ops) {
            Ok(cond) => Ok(cond),
            Err(StyleParseErr::Hard(err)) => Err(StyleParseErr::Hard(err)),
            Err(StyleParseErr::GeneralEnclosed(_) | StyleParseErr::TrailingTokens(_)) => {
                validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))
                    .map_err(StyleParseErr::Hard)?;
                Ok(StyleCondition::Feature(StyleFeature::Unsupported))
            }
        }
    } else if matches!(trimmed[*pos].token, CssToken::Function(_)) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open).map_err(StyleParseErr::Hard)?;
        if depth > MAX_QUERY_DEPTH {
            return Err(StyleParseErr::Hard(ParseError::new(
                "`@container style()` nesting exceeds maximum depth",
                open,
            )));
        }
        validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))
            .map_err(StyleParseErr::Hard)?;
        Ok(StyleCondition::Feature(StyleFeature::Unsupported))
    } else {
        Err(StyleParseErr::GeneralEnclosed(ParseError::new(
            "expected `(...)` in `@container style()`",
            trimmed[*pos].span.offset,
        )))
    }
}

fn parse_style_feature(
    src: &str,
    trimmed: &[SpannedToken],
    depth: usize,
) -> Result<StyleFeature, StyleParseErr> {
    let fallback_unsupported = || -> Result<StyleFeature, StyleParseErr> {
        validate_general_enclosed_tokens(trimmed, MAX_QUERY_DEPTH.saturating_sub(depth))
            .map_err(StyleParseErr::Hard)?;
        Ok(StyleFeature::Unsupported)
    };
    let Some(colon_idx) = find_top_level_colon(trimmed) else {
        return fallback_unsupported();
    };
    let left = trim_ws(&trimmed[..colon_idx]);
    let [
        SpannedToken {
            token: CssToken::Ident(prop_name),
            ..
        },
    ] = left
    else {
        return fallback_unsupported();
    };
    if !prop_name.starts_with("--") || prop_name.len() < 3 {
        return fallback_unsupported();
    }
    // CSS Conditional 5 `<style-feature>` 按声明文法解析：先剥离至多一个尾部 `!important`，
    // 再走统一 `<declaration-value>` 校验；语法非法项（如双 `!important`、`!foo`、顶层 `;` 或
    // 畸形 `var()`/`attr()`）退化为 `<general-enclosed>` (`Unsupported` / `Unknown`)，超深嵌套仍报硬错。
    let val_tokens = crate::value::strip_trailing_important_tokens(&trimmed[colon_idx + 1..]);
    if let Err(err) = crate::value::validate_declaration_value_tokens(val_tokens, 0, true) {
        if zenui_css_value_parse::decls::is_hard_resource_limit_error(&err) {
            return Err(StyleParseErr::Hard(err));
        }
        return fallback_unsupported();
    }
    let raw = preserve_style_value_raw(src, val_tokens);
    Ok(StyleFeature::CustomProp {
        name: prop_name.clone(),
        value: Some(raw),
    })
}

fn preserve_style_value_raw(src: &str, tokens: &[SpannedToken]) -> String {
    zenui_css_value_parse::decls::slice_source(src, trim_ws(tokens))
}
