//! `@media`、`@container` 与 `@supports` 前奏记号流解析辅助。

use crate::at_rule::RangeOp;
use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, step_delim};
use crate::value::{CssValue, parse_value_tokens};

pub(crate) fn render_tokens(tokens: &[SpannedToken]) -> String {
    crate::lexer::render_tokens_raw(trim_ws(tokens))
}

pub(crate) fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
    crate::lexer::trim_ws_tokens(tokens)
}

pub(crate) fn skip_ws(tokens: &[SpannedToken], pos: &mut usize) {
    while matches!(
        tokens.get(*pos),
        Some(SpannedToken {
            token: CssToken::Whitespace,
            ..
        })
    ) {
        *pos += 1;
    }
}

pub(crate) fn take_paren<'a>(
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    open_offset: usize,
) -> Result<&'a [SpannedToken], ParseError> {
    let start = *pos;
    let mut stack = vec![DelimKind::Paren];
    while *pos < tokens.len() {
        step_delim(&mut stack, &tokens[*pos].token)
            .map_err(|msg| ParseError::new(msg, tokens[*pos].span.offset))?;
        if stack.is_empty() {
            let slice = &tokens[start..*pos];
            *pos += 1;
            return Ok(slice);
        }
        *pos += 1;
    }
    Err(ParseError::new(
        "unterminated `(` in at-rule prelude",
        open_offset,
    ))
}

pub(crate) fn split_commas(tokens: &[SpannedToken]) -> Result<Vec<&[SpannedToken]>, ParseError> {
    let mut parts = Vec::new();
    let mut stack = Vec::new();
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if matches!(tok.token, CssToken::Comma) && stack.is_empty() {
            parts.push(&tokens[start..idx]);
            start = idx + 1;
            continue;
        }
        step_delim(&mut stack, &tok.token).map_err(|msg| ParseError::new(msg, tok.span.offset))?;
    }
    if !stack.is_empty() {
        return Err(ParseError::new("unterminated delimiter in at-rule", 0));
    }
    parts.push(&tokens[start..]);
    Ok(parts)
}

/// 按 CSS Media Queries 4 / Syntax 3 容错规则在顶层逗号处切分 `@media` 前奏：
/// 仅在栈顶配对时弹出 `()`/`[]`/`{}`，使孤立闭括号（如 `@media (min-width: 1px), )`）
/// 仅污染对应单条查询而不破坏同列表其余合法分支。
pub(crate) fn split_commas_tolerant(tokens: &[SpannedToken]) -> Vec<&[SpannedToken]> {
    let mut parts = Vec::new();
    let mut stack: Vec<DelimKind> = Vec::new();
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if matches!(tok.token, CssToken::Comma) && stack.is_empty() {
            parts.push(&tokens[start..idx]);
            start = idx + 1;
            continue;
        }
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(DelimKind::Paren),
            CssToken::LeftBracket => stack.push(DelimKind::Bracket),
            CssToken::LeftBrace => stack.push(DelimKind::Brace),
            CssToken::RightParen if stack.last() == Some(&DelimKind::Paren) => {
                stack.pop();
            }
            CssToken::RightBracket if stack.last() == Some(&DelimKind::Bracket) => {
                stack.pop();
            }
            CssToken::RightBrace if stack.last() == Some(&DelimKind::Brace) => {
                stack.pop();
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}

/// 校验 `<general-enclosed>` 内部记号流：括号/方括号/大括号须严格配对且不超嵌套深度，
/// 且不允许出现 `<bad-string>` 或 `<bad-url>`（允许 `;` 与平衡 `{}`/`[]`/`()`）。
pub(crate) fn validate_general_enclosed_tokens(
    tokens: &[SpannedToken],
    max_depth: usize,
) -> Result<(), ParseError> {
    let mut stack: Vec<DelimKind> = Vec::new();
    for tok in tokens {
        if matches!(tok.token, CssToken::BadString | CssToken::BadUrl) {
            return Err(ParseError::new(
                "invalid `<bad-string>` or `<bad-url>` inside `<general-enclosed>`",
                tok.span.offset,
            ));
        }
        step_delim(&mut stack, &tok.token).map_err(|msg| ParseError::new(msg, tok.span.offset))?;
        if stack.len() > max_depth {
            return Err(ParseError::new(
                format!("`<general-enclosed>` exceeds maximum nesting depth ({max_depth})"),
                tok.span.offset,
            ));
        }
    }
    if !stack.is_empty() {
        return Err(ParseError::new(
            "unterminated delimiter in `<general-enclosed>`",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    Ok(())
}

/// 检查记号流在顶层（括号深度为 0）是否包含范围比较符 `<` / `>` / `=`。
pub(crate) fn has_top_level_range_op(tokens: &[SpannedToken]) -> bool {
    let mut stack = Vec::new();
    for tok in tokens {
        if stack.is_empty() && matches!(tok.token, CssToken::Delim('<' | '>' | '=')) {
            return true;
        }
        if step_delim(&mut stack, &tok.token).is_err() {
            return false;
        }
    }
    false
}

/// 返回记号流在顶层（括号深度为 0）首个 `:` 的索引。
pub(crate) fn find_top_level_colon(tokens: &[SpannedToken]) -> Option<usize> {
    let mut stack = Vec::new();
    for (idx, tok) in tokens.iter().enumerate() {
        if stack.is_empty() && matches!(tok.token, CssToken::Colon) {
            return Some(idx);
        }
        if step_delim(&mut stack, &tok.token).is_err() {
            return None;
        }
    }
    None
}

pub(crate) fn parse_range_feature(
    tokens: &[SpannedToken],
    mut emit: impl FnMut(&str, RangeOp, CssValue, &[SpannedToken], usize) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    // 把区间按顶层比较符切片，支持 `width >= 48rem`、`calc(10rem + 2rem) <= width` 与 `40rem <= width < 64rem`。
    let mut ops: Vec<(usize, usize, RangeOp)> = Vec::new();
    let mut stack = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if stack.is_empty() {
            match tokens[i].token {
                CssToken::Delim('<') => {
                    if matches!(
                        tokens.get(i + 1).map(|t| &t.token),
                        Some(CssToken::Delim('='))
                    ) {
                        ops.push((i, i + 2, RangeOp::Le));
                        i += 2;
                    } else {
                        ops.push((i, i + 1, RangeOp::Lt));
                        i += 1;
                    }
                    continue;
                }
                CssToken::Delim('>') => {
                    if matches!(
                        tokens.get(i + 1).map(|t| &t.token),
                        Some(CssToken::Delim('='))
                    ) {
                        ops.push((i, i + 2, RangeOp::Ge));
                        i += 2;
                    } else {
                        ops.push((i, i + 1, RangeOp::Gt));
                        i += 1;
                    }
                    continue;
                }
                CssToken::Delim('=') => {
                    ops.push((i, i + 1, RangeOp::Eq));
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        step_delim(&mut stack, &tokens[i].token)
            .map_err(|msg| ParseError::new(msg, tokens[i].span.offset))?;
        i += 1;
    }
    if !stack.is_empty() {
        return Err(ParseError::new(
            "unterminated delimiter in range query",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let flip = |op: RangeOp| match op {
        RangeOp::Lt => RangeOp::Gt,
        RangeOp::Le => RangeOp::Ge,
        RangeOp::Gt => RangeOp::Lt,
        RangeOp::Ge => RangeOp::Le,
        RangeOp::Eq => RangeOp::Eq,
    };
    match ops.as_slice() {
        [(s, e, op)] => {
            let lhs = trim_ws(&tokens[..*s]);
            let rhs = trim_ws(&tokens[*e..]);
            if let [
                SpannedToken {
                    token: CssToken::Ident(axis),
                    span,
                },
            ] = lhs
            {
                if rhs.is_empty() {
                    return Err(ParseError::new(
                        format!("missing comparison value for `{axis}`"),
                        span.offset,
                    ));
                }
                let val = parse_value_tokens(rhs)?;
                emit(&axis.to_ascii_lowercase(), *op, val, rhs, span.offset)
            } else if let [
                SpannedToken {
                    token: CssToken::Ident(axis),
                    span,
                },
            ] = rhs
            {
                if lhs.is_empty() {
                    return Err(ParseError::new(
                        format!("missing comparison value for `{axis}`"),
                        span.offset,
                    ));
                }
                let val = parse_value_tokens(lhs)?;
                emit(&axis.to_ascii_lowercase(), flip(*op), val, lhs, span.offset)
            } else {
                Err(ParseError::new(
                    "invalid range query: expected feature name on one side of comparison",
                    tokens.first().map_or(0, |t| t.span.offset),
                ))
            }
        }
        [(s1, e1, op1), (s2, e2, op2)] => {
            let compatible = matches!(
                (op1, op2),
                (RangeOp::Lt | RangeOp::Le, RangeOp::Lt | RangeOp::Le)
                    | (RangeOp::Gt | RangeOp::Ge, RangeOp::Gt | RangeOp::Ge)
            );
            if !compatible {
                return Err(ParseError::new(
                    "contradictory comparison operators in double-ended range query",
                    tokens.first().map_or(0, |t| t.span.offset),
                ));
            }
            let left = trim_ws(&tokens[..*s1]);
            let mid = trim_ws(&tokens[*e1..*s2]);
            let right = trim_ws(&tokens[*e2..]);
            let [
                SpannedToken {
                    token: CssToken::Ident(axis),
                    span,
                },
            ] = mid
            else {
                return Err(ParseError::new(
                    "invalid double-ended range query: feature name must be in the middle",
                    tokens.first().map_or(0, |t| t.span.offset),
                ));
            };
            if left.is_empty() || right.is_empty() {
                return Err(ParseError::new(
                    format!("missing bound in double-ended range query for `{axis}`"),
                    span.offset,
                ));
            }
            let lower_axis = axis.to_ascii_lowercase();
            let v1 = parse_value_tokens(left)?;
            let v2 = parse_value_tokens(right)?;
            emit(&lower_axis, flip(*op1), v1, left, span.offset)?;
            emit(&lower_axis, *op2, v2, right, span.offset)
        }
        _ => Err(ParseError::new(
            "expected `feature: value` or range comparison in query",
            tokens.first().map_or(0, |t| t.span.offset),
        )),
    }
}

#[cfg(test)]
mod tests {
    use crate::at_rule::{
        ContainerCondition, MediaCondition, parse_container_query, parse_media_query_list,
    };
    use crate::selector::SelectorProfile;

    #[test]
    fn parses_media_and_container_boolean_or_and_rejects_unparenthesized_mixing() {
        let mq_or = parse_media_query_list(
            "(width > 100px) or (height > 200px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(mq_or.queries.len(), 1);
        assert_eq!(mq_or.queries[0].features.len(), 2);
        assert!(matches!(
            mq_or.queries[0].condition,
            Some(MediaCondition::Or(ref xs)) if xs.len() == 2
        ));

        let mq_nested = parse_media_query_list(
            "((width > 100px) and (height > 50px)) or (width > 800px)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            mq_nested.queries[0].condition,
            Some(MediaCondition::Or(ref xs))
                if matches!(xs.as_slice(), [MediaCondition::And(_), MediaCondition::Feature(_)])
        ));

        let mq_not_or = parse_media_query_list(
            "not ((width > 100px) or (height > 200px))",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        // 顶层 `not` 仅由 `negated` 表达，不再重复包裹 `MediaCondition::Not`，避免求值双重取反。
        assert!(mq_not_or.queries[0].negated);
        assert!(matches!(
            mq_not_or.queries[0].condition,
            Some(MediaCondition::Or(_))
        ));

        let mq_double_not =
            parse_media_query_list("not (not (width > 100px))", SelectorProfile::FullCascade)
                .unwrap();
        assert!(mq_double_not.queries[0].negated);
        assert!(matches!(
            mq_double_not.queries[0].condition,
            Some(MediaCondition::Not(ref inner)) if matches!(**inner, MediaCondition::Feature(_))
        ));

        // MQ4 `<media-type> and not <media-in-parens>`（受限档位仅开放桌面相关 `screen`/`all`）。
        for valid_type_not in [
            "screen and not (width >= 40rem)",
            "only screen and not (width >= 40rem)",
            "all and not (width >= 40rem)",
            "screen and not ((width >= 40rem) or (height >= 20rem))",
        ] {
            let mq = parse_media_query_list(valid_type_not, SelectorProfile::Restricted)
                .unwrap_or_else(|e| panic!("`@media {valid_type_not}` should parse: {e}"));
            assert!(!mq.queries[0].negated, "`{valid_type_not}`");
            assert!(mq.queries[0].media_type.is_some(), "`{valid_type_not}`");
            assert!(
                matches!(mq.queries[0].condition, Some(MediaCondition::Not(_))),
                "`{valid_type_not}`"
            );
        }
        assert!(
            parse_media_query_list("print", SelectorProfile::Restricted).is_err(),
            "restricted profile must reject print media type"
        );
        assert!(
            parse_media_query_list(
                "print and not (width >= 40rem)",
                SelectorProfile::Restricted
            )
            .is_err(),
            "restricted profile must reject compound print media query"
        );
        let mq_print_not = parse_media_query_list(
            "print and not (width >= 40rem)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(!mq_print_not.queries[0].negated);
        assert_eq!(
            mq_print_not.queries[0].media_type,
            Some(crate::at_rule::MediaType::Print)
        );
        assert!(matches!(
            mq_print_not.queries[0].condition,
            Some(MediaCondition::Not(_))
        ));
        let mq_not_screen_and_not = parse_media_query_list(
            "not screen and not (width > 100px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert!(mq_not_screen_and_not.queries[0].negated);
        assert!(matches!(
            mq_not_screen_and_not.queries[0].condition,
            Some(MediaCondition::Not(ref inner)) if matches!(**inner, MediaCondition::Feature(_))
        ));

        let mq_screen_paren_or = parse_media_query_list(
            "screen and ((width > 100px) or (height > 200px))",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            mq_screen_paren_or.queries[0].condition,
            Some(MediaCondition::Or(_))
        ));

        let mq_inner_not = parse_media_query_list(
            "(not (width > 100px)) or (height > 200px)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            mq_inner_not.queries[0].condition,
            Some(MediaCondition::Or(ref xs))
                if matches!(xs.as_slice(), [MediaCondition::Not(_), MediaCondition::Feature(_)])
        ));

        for bad_media in [
            "(width > 100px) and (height > 200px) or (width > 800px)",
            "screen and (width > 100px) or (height > 200px)",
            "screen and not (width > 100px) and (height > 50px)",
            "screen and not (width > 100px) or (height > 50px)",
            "not (width > 100px) or (height > 200px)",
            "(width > 100px) or",
        ] {
            assert!(
                parse_media_query_list(bad_media, SelectorProfile::FullCascade).is_err(),
                "`@media {bad_media}` must fail to parse"
            );
        }

        let cq_or = parse_container_query(
            "(width > 100px) or (height > 200px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(cq_or.features.len(), 2);
        assert!(matches!(
            cq_or.condition,
            Some(ContainerCondition::Or(ref xs)) if xs.len() == 2
        ));

        let cq_named_or = parse_container_query(
            "sidebar (width > 100px) or (height > 200px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(cq_named_or.name.as_deref(), Some("sidebar"));
        assert!(matches!(
            cq_named_or.condition,
            Some(ContainerCondition::Or(_))
        ));

        let cq_inner_not = parse_container_query(
            "(not (width > 100px)) or (height > 200px)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            cq_inner_not.condition,
            Some(ContainerCondition::Or(ref xs))
                if matches!(xs.as_slice(), [ContainerCondition::Not(_), ContainerCondition::Feature(_)])
        ));

        let cq_top_not = parse_container_query(
            "sidebar not ((width > 100px) or (height > 200px))",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert_eq!(cq_top_not.name.as_deref(), Some("sidebar"));
        assert!(cq_top_not.negated);
        assert!(matches!(
            cq_top_not.condition,
            Some(ContainerCondition::Or(_))
        ));

        let cq_double_not =
            parse_container_query("not (not (width > 100px))", SelectorProfile::FullCascade)
                .unwrap();
        assert!(cq_double_not.negated);
        assert!(matches!(
            cq_double_not.condition,
            Some(ContainerCondition::Not(ref inner)) if matches!(**inner, ContainerCondition::Feature(_))
        ));

        // `@container` 范围查询左操作数为 CSS 数学函数（`calc()`/`min()`/`max()`）。
        for math_range in [
            "(calc(10rem + 2rem) <= width)",
            "(min(30rem, 500px) <= width <= max(40rem, 800px))",
            "((calc(10px + 20px) <= width) or (height >= 10px))",
        ] {
            for profile in [SelectorProfile::Restricted, SelectorProfile::FullCascade] {
                let cq = parse_container_query(math_range, profile).unwrap_or_else(|e| {
                    panic!("`@container {math_range}` failed in {profile:?}: {e}")
                });
                assert!(!cq.features.is_empty(), "`{math_range}`");
            }
        }

        // CSS Conditional 5 仅具名容器查询在 FullCascade 放行，在 Restricted 保持拒绝。
        let cq_name_only = parse_container_query("sidebar", SelectorProfile::FullCascade).unwrap();
        assert_eq!(cq_name_only.name.as_deref(), Some("sidebar"));
        assert!(!cq_name_only.negated);
        assert!(cq_name_only.features.is_empty());
        assert!(cq_name_only.condition.is_none());
        assert!(parse_container_query("sidebar", SelectorProfile::Restricted).is_err());

        for bad_container in [
            "",
            "not",
            "sidebar not",
            "none",
            "(width > 100px) and (height > 200px) or (width > 800px)",
            "not (width > 100px) or (height > 200px)",
            "(width > 100px) or",
        ] {
            assert!(
                parse_container_query(bad_container, SelectorProfile::FullCascade).is_err(),
                "`@container {bad_container}` must fail to parse"
            );
        }

        // 无引号转义 `url(...)` 经 `@supports` 解析、渲染回写与二次词法化往返无损。
        for (cond_src, expected_url) in [
            (r"(background-image: url(foo\ bar))", "foo bar"),
            (r"(background-image: url(foo\)bar))", "foo)bar"),
            (r"(background-image: url(foo\a bar))", "foo\nbar"),
        ] {
            let parsed =
                crate::at_rule::parse_supports_condition(cond_src, SelectorProfile::FullCascade)
                    .unwrap_or_else(|e| panic!("`@supports {cond_src}` failed: {e}"));
            let crate::at_rule::SupportsCondition::Declaration { property, value } = &parsed else {
                panic!("expected declaration in `{cond_src}`");
            };
            assert_eq!(property, "background-image");
            let reparsed = crate::value::parse_value(value)
                .unwrap_or_else(|e| panic!("reparse `{value:?}` failed: {e}"));
            assert_eq!(
                reparsed,
                crate::value::CssValue::Function {
                    name: "url".to_owned(),
                    args: vec![crate::value::CssValue::String(expected_url.to_owned())],
                }
            );
        }
    }
}
