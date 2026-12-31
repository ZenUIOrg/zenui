//! `@media` 查询列表解析器（严格 `Restricted` 与 W3C Media Queries 4 `FullCascade` 容错双入口）。
//!
//! - [`parse_media_query_list`] 保持严格语法校验，拒绝空列表或任意非法分支；
//! - [`parse_media_query_list_full_cascade`] / [`parse_media_query_tokens_full_cascade`] 对齐
//!   Media Queries Level 4：空前奏 `@media { … }` 产出空列表（恒真 `all`），非空逗号列表中每条
//!   非法或空分支各自降级为 `not all` 而不拖垮同行合法分支，全部分支均非法时返回 `Ok(None)` 跳过整块。

use crate::at_rule::{
    MAX_CONDITION_OPS, MAX_MEDIA_QUERIES_PER_LIST, MAX_QUERY_DEPTH, MediaCondition, MediaFeature,
    MediaQuery, MediaQueryList, MediaType, RangeOp, expect_ident_value,
};
use crate::at_rule_tokens::{
    find_top_level_colon, has_top_level_range_op, parse_range_feature, skip_ws, split_commas,
    split_commas_tolerant, take_paren, trim_ws, validate_general_enclosed_tokens,
};
use crate::lexer::{
    CssToken, DelimKind, ParseError, SpannedToken, tokenize, tokenize_tolerant_checked,
};
use crate::selector::SelectorProfile;
use crate::value::{CssValue, MAX_VALUE_DEPTH, parse_value_tokens};
use zenui_css_value_parse::decls::is_hard_budget_error;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoolCombinator {
    And,
    Or,
}

/// 严格解析 `@media` 前奏。
///
/// # Errors
///
/// 媒体类型或特性语法非法、或受限档位遇到不支持的特性时返回 [`ParseError`]。
pub fn parse_media_query_list(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<MediaQueryList, ParseError> {
    let tokens = tokenize(prelude)?;
    let groups = split_commas(&tokens)?;
    if groups.len() > MAX_MEDIA_QUERIES_PER_LIST {
        return Err(ParseError::new(
            format!(
                "`@media` query list exceeds maximum item count ({MAX_MEDIA_QUERIES_PER_LIST})"
            ),
            0,
        ));
    }
    let mut queries = Vec::with_capacity(groups.len());
    for group in groups {
        queries.push(parse_single_media_query(group, profile, false)?);
    }
    Ok(MediaQueryList { queries })
}

/// 按 W3C Media Queries Level 4 `FullCascade` 语义解析原始 `@media` 前奏文本。
///
/// 返回 `Ok(Some(empty))` 表示空前奏（恒为真），返回 `Ok(None)` 表示非空列表中全部分支均降级为
/// `not all`（整块不可达且不触发内部 `@layer` 注册）；硬资源/深度/运算符预算超限仍返回 `Err`。
///
/// # Errors
///
/// 逗号分支数、嵌套深度或运算符总数超过硬上限时返回 [`ParseError`]。
pub fn parse_media_query_list_full_cascade(
    prelude: &str,
) -> Result<Option<MediaQueryList>, ParseError> {
    let (tokens, eof_unclosed) = tokenize_tolerant_checked(prelude);
    if eof_unclosed {
        return Ok(None);
    }
    let mut stack: Vec<DelimKind> = Vec::new();
    for tok in &tokens {
        if stack.is_empty()
            && matches!(
                tok.token,
                CssToken::Semicolon | CssToken::LeftBrace | CssToken::RightBrace
            )
        {
            return Ok(None);
        }
        match &tok.token {
            CssToken::LeftParen | CssToken::Function(_) => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        format!("`@media` query exceeds maximum nesting depth ({MAX_VALUE_DEPTH})"),
                        tok.span.offset,
                    ));
                }
                stack.push(DelimKind::Paren);
            }
            CssToken::LeftBracket => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        format!("`@media` query exceeds maximum nesting depth ({MAX_VALUE_DEPTH})"),
                        tok.span.offset,
                    ));
                }
                stack.push(DelimKind::Bracket);
            }
            CssToken::LeftBrace => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        format!("`@media` query exceeds maximum nesting depth ({MAX_VALUE_DEPTH})"),
                        tok.span.offset,
                    ));
                }
                stack.push(DelimKind::Brace);
            }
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
    if !stack.is_empty() {
        return Ok(None);
    }
    parse_media_query_tokens_full_cascade(&tokens)
}

/// 对已由容错词法器切分好的 `@media` 前奏记号流执行 Media Queries Level 4 逐分支降级解析。
pub(crate) fn parse_media_query_tokens_full_cascade(
    tokens: &[SpannedToken],
) -> Result<Option<MediaQueryList>, ParseError> {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Ok(Some(MediaQueryList {
            queries: Vec::new(),
        }));
    }
    let groups = split_commas_tolerant(trimmed);
    if groups.len() > MAX_MEDIA_QUERIES_PER_LIST {
        return Err(ParseError::new(
            format!(
                "`@media` query list exceeds maximum item count ({MAX_MEDIA_QUERIES_PER_LIST})"
            ),
            trimmed[0].span.offset,
        ));
    }
    let mut queries = Vec::with_capacity(groups.len());
    let mut any_valid = false;
    let not_all = || MediaQuery {
        negated: true,
        media_type: Some(MediaType::All),
        features: Vec::new(),
        condition: None,
    };
    for group in groups {
        if group
            .iter()
            .any(|t| matches!(t.token, CssToken::BadString | CssToken::BadUrl))
        {
            queries.push(not_all());
            continue;
        }
        match parse_single_media_query(group, SelectorProfile::FullCascade, true) {
            Ok(q) => {
                any_valid = true;
                queries.push(q);
            }
            Err(err) if is_hard_budget_error(&err) => return Err(err),
            Err(_) => queries.push(not_all()),
        }
    }
    if !any_valid {
        return Ok(None);
    }
    Ok(Some(MediaQueryList { queries }))
}

fn parse_single_media_query(
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    allow_general_enclosed: bool,
) -> Result<MediaQuery, ParseError> {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `@media` query", 0));
    }
    let mut pos = 0;
    let mut negated = false;
    let mut media_type = None;
    let mut features = Vec::new();

    let mut has_only = false;
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.get(pos)
    {
        if kw.eq_ignore_ascii_case("not") {
            negated = true;
            pos += 1;
            skip_ws(trimmed, &mut pos);
        } else if kw.eq_ignore_ascii_case("only") {
            has_only = true;
            pos += 1;
            skip_ws(trimmed, &mut pos);
        }
    }

    if let Some(SpannedToken {
        token: CssToken::Ident(ident),
        span,
    }) = trimmed.get(pos)
    {
        match ident.to_ascii_lowercase().as_str() {
            "all" => {
                media_type = Some(MediaType::All);
                pos += 1;
            }
            "screen" => {
                media_type = Some(MediaType::Screen);
                pos += 1;
            }
            "print" if profile == SelectorProfile::FullCascade => {
                media_type = Some(MediaType::Print);
                pos += 1;
            }
            other
                if profile == SelectorProfile::FullCascade
                    && !matches!(other, "only" | "not" | "and" | "or" | "layer") =>
            {
                media_type = Some(MediaType::Other);
                pos += 1;
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@media` type `{other}`"),
                    span.offset,
                )
                .with_suggestion("use `screen`, `all`, or a parenthesized feature query"));
            }
        }
    } else if has_only {
        return Err(ParseError::new(
            "`only` in `@media` must be followed by a media type",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }

    skip_ws(trimmed, &mut pos);
    let condition = if media_type.is_some() {
        if pos >= trimmed.len() {
            None
        } else if let Some(SpannedToken {
            token: CssToken::Ident(kw),
            ..
        }) = trimmed.get(pos)
            && kw.eq_ignore_ascii_case("and")
        {
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and` without feature in `@media`",
                    trimmed.last().map_or(0, |t| t.span.offset),
                ));
            }
            // CSS Media Queries Level 4: `<media-type> and <media-condition-without-or>`，
            // 允许单个 `not <media-in-parens>` 或 `and` 链，禁止顶层无括号 `or`。
            if let Some(SpannedToken {
                token: CssToken::Ident(not_kw),
                ..
            }) = trimmed.get(pos)
                && not_kw.eq_ignore_ascii_case("not")
            {
                pos += 1;
                skip_ws(trimmed, &mut pos);
                if pos >= trimmed.len() {
                    return Err(ParseError::new(
                        "expected `(...)` feature after `not` in `@media`",
                        trimmed.last().map_or(0, |t| t.span.offset),
                    ));
                }
                let mut ops = 0usize;
                let inner_cond = parse_media_in_parens(
                    trimmed,
                    &mut pos,
                    profile,
                    allow_general_enclosed,
                    &mut features,
                    0,
                    &mut ops,
                )?;
                skip_ws(trimmed, &mut pos);
                if let Some(extra) = trimmed.get(pos) {
                    return Err(ParseError::new(
                        "`not (...)` in `@media` cannot be followed by `and`/`or` without outer parentheses",
                        extra.span.offset,
                    ));
                }
                Some(MediaCondition::Not(Box::new(inner_cond)))
            } else {
                let mut ops = 0usize;
                Some(parse_media_condition_chain(
                    &trimmed[pos..],
                    profile,
                    allow_general_enclosed,
                    &mut features,
                    false,
                    0,
                    &mut ops,
                )?)
            }
        } else {
            return Err(ParseError::new(
                "expected `and` before next `@media` feature",
                trimmed[pos].span.offset,
            ));
        }
    } else if negated {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "incomplete `@media` query: expected a media type or `(...)` condition",
                trimmed.first().map_or(0, |t| t.span.offset),
            ));
        }
        let mut ops = 0usize;
        let inner_cond = parse_media_in_parens(
            trimmed,
            &mut pos,
            profile,
            allow_general_enclosed,
            &mut features,
            0,
            &mut ops,
        )?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "`not (...)` in `@media` cannot be followed by `and`/`or` without outer parentheses",
                extra.span.offset,
            ));
        }
        Some(inner_cond)
    } else {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "incomplete `@media` query: expected a media type or `(...)` condition",
                trimmed.first().map_or(0, |t| t.span.offset),
            ));
        }
        let mut ops = 0usize;
        Some(parse_media_condition_chain(
            &trimmed[pos..],
            profile,
            allow_general_enclosed,
            &mut features,
            true,
            0,
            &mut ops,
        )?)
    };

    if media_type.is_none() && condition.is_none() {
        return Err(ParseError::new(
            "incomplete `@media` query: expected a media type or `(...)` condition",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }

    Ok(MediaQuery {
        negated,
        media_type,
        features,
        condition,
    })
}

fn parse_media_in_parens(
    trimmed: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    allow_general_enclosed: bool,
    features: &mut Vec<MediaFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<MediaCondition, ParseError> {
    if matches!(trimmed[*pos].token, CssToken::LeftParen) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        let feat_len = features.len();
        match parse_media_paren_depth(inner, profile, allow_general_enclosed, features, depth, ops)
        {
            Ok(cond) => Ok(cond),
            Err(err) if is_hard_budget_error(&err) => Err(err),
            Err(_) if allow_general_enclosed => {
                if depth > MAX_QUERY_DEPTH {
                    return Err(ParseError::new(
                        "`@media` condition nesting exceeds maximum depth",
                        open,
                    ));
                }
                validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                features.truncate(feat_len);
                Ok(MediaCondition::GeneralEnclosed)
            }
            Err(err) => Err(err),
        }
    } else if allow_general_enclosed && matches!(trimmed[*pos].token, CssToken::Function(_)) {
        if depth > MAX_QUERY_DEPTH {
            return Err(ParseError::new(
                "`@media` condition nesting exceeds maximum depth",
                trimmed[*pos].span.offset,
            ));
        }
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
        Ok(MediaCondition::GeneralEnclosed)
    } else {
        Err(ParseError::new(
            "expected `(...)` feature in `@media`",
            trimmed[*pos].span.offset,
        ))
    }
}

fn parse_media_condition_chain(
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    allow_general_enclosed: bool,
    features: &mut Vec<MediaFeature>,
    allow_or: bool,
    depth: usize,
    ops: &mut usize,
) -> Result<MediaCondition, ParseError> {
    let trimmed = trim_ws(tokens);
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolCombinator> = None;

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
                return Err(ParseError::new(
                    "expected `and` or `or` between `@media` conditions",
                    trimmed[pos].span.offset,
                ));
            };
            let next_op = if kw.eq_ignore_ascii_case("and") {
                BoolCombinator::And
            } else if kw.eq_ignore_ascii_case("or") {
                if !allow_or {
                    return Err(ParseError::new(
                        "`or` cannot follow a `@media` type without outer parentheses",
                        span.offset,
                    ));
                }
                BoolCombinator::Or
            } else {
                return Err(ParseError::new(
                    "expected `and` or `or` between `@media` conditions",
                    span.offset,
                ));
            };
            if let Some(prev) = combinator
                && prev != next_op
            {
                return Err(ParseError::new(
                    "cannot mix `and` and `or` in `@media` without parentheses",
                    span.offset,
                ));
            }
            combinator = Some(next_op);
            *ops += 1;
            if *ops > MAX_CONDITION_OPS {
                return Err(ParseError::new(
                    "`@media` condition exceeds maximum operator count",
                    span.offset,
                ));
            }
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and`/`or` without feature in `@media`",
                    span.offset,
                ));
            }
        }
        items.push(parse_media_in_parens(
            trimmed,
            &mut pos,
            profile,
            allow_general_enclosed,
            features,
            depth,
            ops,
        )?);
    }

    if items.is_empty() {
        return Err(ParseError::new(
            "expected `(...)` feature in `@media`",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }
    if items.len() == 1 {
        Ok(items.pop().unwrap())
    } else if combinator == Some(BoolCombinator::Or) {
        Ok(MediaCondition::Or(items))
    } else {
        Ok(MediaCondition::And(items))
    }
}

fn parse_media_paren_depth(
    inner: &[SpannedToken],
    profile: SelectorProfile,
    allow_general_enclosed: bool,
    out: &mut Vec<MediaFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<MediaCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@media` condition nesting exceeds maximum depth",
            inner.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(inner);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `()` in `@media`", 0));
    }
    // 支持括号内 `(not (...))` 与 `(not fn(...))` 取反条件。
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.first()
        && kw.eq_ignore_ascii_case("not")
        && trimmed.len() > 1
    {
        let mut pos = 1;
        skip_ws(trimmed, &mut pos);
        let starts_media_in_parens = matches!(
            trimmed.get(pos).map(|t| &t.token),
            Some(CssToken::LeftParen)
        ) || (allow_general_enclosed
            && matches!(
                trimmed.get(pos).map(|t| &t.token),
                Some(CssToken::Function(_))
            ));
        if starts_media_in_parens {
            let inner_cond = parse_media_in_parens(
                trimmed,
                &mut pos,
                profile,
                allow_general_enclosed,
                out,
                depth + 1,
                ops,
            )?;
            skip_ws(trimmed, &mut pos);
            if let Some(extra) = trimmed.get(pos) {
                return Err(ParseError::new(
                    "unexpected token after `not (...)` inside `@media` group",
                    extra.span.offset,
                ));
            }
            return Ok(MediaCondition::Not(Box::new(inner_cond)));
        }
    }
    // 支持嵌套 `((width >= 40rem) and (width < 64rem))` / `(unknown-fn(1) or (min-width: 1px))`
    if matches!(trimmed[0].token, CssToken::LeftParen)
        || (allow_general_enclosed
            && matches!(trimmed[0].token, CssToken::Function(_))
            && !has_top_level_range_op(trimmed))
    {
        return parse_media_condition_chain(
            trimmed,
            profile,
            allow_general_enclosed,
            out,
            true,
            depth + 1,
            ops,
        );
    }

    // 传统 `feature: value` 语法
    if let Some(colon_idx) = find_top_level_colon(trimmed) {
        let left = trim_ws(&trimmed[..colon_idx]);
        let right = trim_ws(&trimmed[colon_idx + 1..]);
        let [
            SpannedToken {
                token: CssToken::Ident(name),
                span,
            },
        ] = left
        else {
            return Err(ParseError::new(
                "expected single media feature name before `:`",
                0,
            ));
        };
        if right.is_empty() {
            return Err(ParseError::new(
                format!("missing value for `@media` feature `{name}`"),
                span.offset,
            ));
        }
        let lower = name.to_ascii_lowercase();
        let val = parse_value_tokens(right)?;
        let feat = match lower.as_str() {
            "min-width" => MediaFeature::Width {
                op: RangeOp::Ge,
                value: val,
            },
            "max-width" => MediaFeature::Width {
                op: RangeOp::Le,
                value: val,
            },
            "width" => MediaFeature::Width {
                op: RangeOp::Eq,
                value: val,
            },
            "min-height" => MediaFeature::Height {
                op: RangeOp::Ge,
                value: val,
            },
            "max-height" => MediaFeature::Height {
                op: RangeOp::Le,
                value: val,
            },
            "height" => MediaFeature::Height {
                op: RangeOp::Eq,
                value: val,
            },
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            "min-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "resolution" if profile == SelectorProfile::FullCascade => MediaFeature::Resolution {
                op: RangeOp::Eq,
                value: val,
            },
            "min-resolution" if profile == SelectorProfile::FullCascade => {
                MediaFeature::Resolution {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-resolution" if profile == SelectorProfile::FullCascade => {
                MediaFeature::Resolution {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "color" | "min-color" | "max-color" if profile == SelectorProfile::FullCascade => {
                if !is_strict_integer_media_value(right, &val) {
                    return Err(ParseError::new(
                        format!("`@media ({lower})` requires an integer value"),
                        span.offset,
                    ));
                }
                let op = match lower.as_str() {
                    "min-color" => RangeOp::Ge,
                    "max-color" => RangeOp::Le,
                    _ => RangeOp::Eq,
                };
                MediaFeature::Color { op, value: val }
            }
            "monochrome" | "min-monochrome" | "max-monochrome"
                if profile == SelectorProfile::FullCascade =>
            {
                if !is_strict_integer_media_value(right, &val) {
                    return Err(ParseError::new(
                        format!("`@media ({lower})` requires an integer value"),
                        span.offset,
                    ));
                }
                let op = match lower.as_str() {
                    "min-monochrome" => RangeOp::Ge,
                    "max-monochrome" => RangeOp::Le,
                    _ => RangeOp::Eq,
                };
                MediaFeature::Monochrome { op, value: val }
            }
            "color-index" | "min-color-index" | "max-color-index"
                if profile == SelectorProfile::FullCascade =>
            {
                if !is_strict_integer_media_value(right, &val) {
                    return Err(ParseError::new(
                        format!("`@media ({lower})` requires an integer value"),
                        span.offset,
                    ));
                }
                let op = match lower.as_str() {
                    "min-color-index" => RangeOp::Ge,
                    "max-color-index" => RangeOp::Le,
                    _ => RangeOp::Eq,
                };
                MediaFeature::ColorIndex { op, value: val }
            }
            "-webkit-device-pixel-ratio"
            | "-webkit-min-device-pixel-ratio"
            | "-webkit-max-device-pixel-ratio"
                if profile == SelectorProfile::FullCascade =>
            {
                let op = match lower.as_str() {
                    "-webkit-min-device-pixel-ratio" => RangeOp::Ge,
                    "-webkit-max-device-pixel-ratio" => RangeOp::Le,
                    _ => RangeOp::Eq,
                };
                MediaFeature::DevicePixelRatio { op, value: val }
            }
            "grid" if profile == SelectorProfile::FullCascade => {
                if !is_strict_integer_media_value(right, &val) {
                    return Err(ParseError::new(
                        "`@media (grid)` requires integer `0` or `1`",
                        span.offset,
                    ));
                }
                MediaFeature::Other {
                    name: "grid".to_owned(),
                    value: Some(val),
                }
            }
            "orientation" => MediaFeature::Orientation(expect_ident_value(&val, span.offset)?),
            "prefers-color-scheme" => {
                MediaFeature::PrefersColorScheme(expect_ident_value(&val, span.offset)?)
            }
            "prefers-reduced-motion" => {
                MediaFeature::PrefersReducedMotion(expect_ident_value(&val, span.offset)?)
            }
            "prefers-contrast" => {
                MediaFeature::PrefersContrast(expect_ident_value(&val, span.offset)?)
            }
            "forced-colors" => MediaFeature::ForcedColors(expect_ident_value(&val, span.offset)?),
            "pointer" => MediaFeature::Pointer(expect_ident_value(&val, span.offset)?),
            "any-pointer" => MediaFeature::AnyPointer(expect_ident_value(&val, span.offset)?),
            "hover" => MediaFeature::Hover(expect_ident_value(&val, span.offset)?),
            "any-hover" => MediaFeature::AnyHover(expect_ident_value(&val, span.offset)?),
            other => {
                if profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        format!("unsupported `@media` feature `{other}`"),
                        span.offset,
                    ));
                }
                MediaFeature::Other {
                    name: other.to_owned(),
                    value: Some(val),
                }
            }
        };
        out.push(feat.clone());
        return Ok(MediaCondition::Feature(feat));
    }

    // `FullCascade` 参考档位支持 CSS Media Queries 4 布尔媒体特性（如 `@media (hover)`、`@media (prefers-reduced-motion)`）。
    if profile == SelectorProfile::FullCascade
        && let [
            SpannedToken {
                token: CssToken::Ident(name),
                ..
            },
        ] = trimmed
        && !name.eq_ignore_ascii_case("not")
        && !name.eq_ignore_ascii_case("and")
        && !name.eq_ignore_ascii_case("or")
    {
        let feat = MediaFeature::Other {
            name: name.to_ascii_lowercase(),
            value: None,
        };
        out.push(feat.clone());
        return Ok(MediaCondition::Feature(feat));
    }

    // CSS Media Queries Level 4 范围语法：`width >= 48rem` 或 `40rem <= width < 64rem`
    let mut range_conds = Vec::new();
    parse_range_feature(trimmed, |axis, op, value, raw_tokens, offset| {
        let feat = match axis {
            "width" => MediaFeature::Width { op, value },
            "height" => MediaFeature::Height { op, value },
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio { op, value }
            }
            "resolution" if profile == SelectorProfile::FullCascade => {
                MediaFeature::Resolution { op, value }
            }
            "color" if profile == SelectorProfile::FullCascade => {
                if !is_strict_integer_media_value(raw_tokens, &value) {
                    return Err(ParseError::new(
                        "`@media (color)` range requires an integer value",
                        offset,
                    ));
                }
                MediaFeature::Color { op, value }
            }
            "monochrome" if profile == SelectorProfile::FullCascade => {
                if !is_strict_integer_media_value(raw_tokens, &value) {
                    return Err(ParseError::new(
                        "`@media (monochrome)` range requires an integer value",
                        offset,
                    ));
                }
                MediaFeature::Monochrome { op, value }
            }
            "color-index" if profile == SelectorProfile::FullCascade => {
                if !is_strict_integer_media_value(raw_tokens, &value) {
                    return Err(ParseError::new(
                        "`@media (color-index)` range requires an integer value",
                        offset,
                    ));
                }
                MediaFeature::ColorIndex { op, value }
            }
            "-webkit-device-pixel-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::DevicePixelRatio { op, value }
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@media` range feature `{other}`"),
                    offset,
                ));
            }
        };
        out.push(feat.clone());
        range_conds.push(MediaCondition::Feature(feat));
        Ok(())
    })?;
    if range_conds.len() == 1 {
        Ok(range_conds.pop().unwrap())
    } else {
        Ok(MediaCondition::And(range_conds))
    }
}

fn is_strict_integer_media_value(raw_tokens: &[SpannedToken], val: &CssValue) -> bool {
    matches!(val, CssValue::Calc(_))
        || matches!(
            raw_tokens,
            [SpannedToken {
                token: CssToken::Number { is_int: true, .. },
                ..
            }]
        )
}
