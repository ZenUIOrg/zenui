//! CSS at-rule 查询与规则块解析器。

pub use crate::at_rule_media::{parse_media_query_list, parse_media_query_list_full_cascade};
pub use crate::lexer::{escape_css_ident, render_tokens_raw};
pub use zenui_css_ir::at_rule::*;

use crate::at_rule_container_style::{StyleParseErr, parse_style_query_condition};
use crate::at_rule_supports::parse_supports_root;
pub(crate) use crate::at_rule_tokens::{
    find_top_level_colon, has_top_level_range_op, parse_range_feature, skip_ws, split_commas,
    take_paren, trim_ws, validate_general_enclosed_tokens,
};
use crate::lexer::{CssToken, ParseError, SpannedToken, tokenize};
use crate::selector::SelectorProfile;
use crate::value::{CssValue, ListSeparator, Unit, parse_value_tokens};
use zenui_css_value_parse::decls::is_hard_budget_error;

/// 解析 `@keyframes` 规则体并施加停点数、单停点偏移数与总声明数上限，防止多偏移声明放大 OOM。
pub(crate) fn parse_keyframes_block(
    src: &str,
    name: &str,
    block: &[SpannedToken],
    at_offset: usize,
    profile: SelectorProfile,
    parse_stop_decls: &impl Fn(&[SpannedToken]) -> Result<Vec<(String, String, CssValue)>, ParseError>,
) -> Result<KeyframesRule, ParseError> {
    let tolerant = profile == SelectorProfile::FullCascade;
    let mut stops = Vec::new();
    let mut seen_stops = 0usize;
    let mut total_decls = 0usize;
    let mut pos = 0;
    while pos < block.len() {
        skip_ws(block, &mut pos);
        if pos >= block.len() {
            break;
        }
        if seen_stops >= MAX_KEYFRAME_STOPS {
            return Err(ParseError::new(
                format!("`@keyframes` exceeds maximum stop count ({MAX_KEYFRAME_STOPS})"),
                block[pos].span.offset,
            ));
        }
        seen_stops += 1;
        let stop_offset = block[pos].span.offset;
        if matches!(block[pos].token, CssToken::AtKeyword(_)) {
            if !tolerant {
                return Err(ParseError::new(
                    "at-rules are not allowed inside `@keyframes`",
                    stop_offset,
                ));
            }
            pos += 1;
            match crate::parser::take_prelude_and_block(
                src,
                block,
                &mut pos,
                stop_offset,
                true,
                crate::parser::PreludeMode::AtRule,
            ) {
                Ok(_) => continue,
                Err(err) if !zenui_css_value_parse::decls::is_hard_parse_limit_error(&err) => break,
                Err(err) => return Err(err),
            }
        }
        let (stop_tokens, _sel_text, stop_block) = match crate::parser::take_prelude_and_block(
            src,
            block,
            &mut pos,
            stop_offset,
            tolerant,
            crate::parser::PreludeMode::QualifiedRule,
        ) {
            Ok(parsed) => parsed,
            Err(err)
                if tolerant && !zenui_css_value_parse::decls::is_hard_parse_limit_error(&err) =>
            {
                break;
            }
            Err(err) => return Err(err),
        };
        let Some(stop_block) = stop_block else {
            if tolerant {
                continue;
            }
            return Err(ParseError::new(
                "expected `{ … }` block after keyframe stop selector",
                stop_offset,
            ));
        };
        let offsets = match parse_keyframe_offsets(stop_tokens, stop_offset) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => {
                if tolerant {
                    continue;
                }
                return Err(ParseError::new("empty keyframe stop", at_offset));
            }
            Err(err)
                if tolerant && !zenui_css_value_parse::decls::is_hard_parse_limit_error(&err) =>
            {
                continue;
            }
            Err(err) => return Err(err),
        };
        let declarations = parse_stop_decls(stop_block)?;
        total_decls = total_decls.saturating_add(declarations.len());
        if total_decls > MAX_KEYFRAME_DECLS_PER_RULE {
            return Err(ParseError::new(
                format!(
                    "`@keyframes` exceeds maximum total declaration count ({MAX_KEYFRAME_DECLS_PER_RULE})"
                ),
                stop_offset,
            ));
        }
        stops.push(KeyframeStop {
            offsets,
            declarations,
        });
    }
    Ok(KeyframesRule {
        name: name.to_owned(),
        stops,
    })
}

/// 按 CSS Animations 1 校验并解析 `@keyframes` 前导令牌中的单一关键帧名称（支持普通标识符或引号字符串，拒绝保留未引号关键字）。
///
/// # Errors
///
/// 前导不是单个合法标识符/字符串，或未引号使用了 `none`/`initial`/`inherit`/`unset`/`revert`/`revert-layer`/`default` 时返回 [`ParseError`]。
pub fn parse_keyframe_name_tokens(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<String, ParseError> {
    match crate::parser::trim_ws(tokens) {
        [
            SpannedToken {
                token: CssToken::Ident(n),
                span,
            },
        ] if !n.is_empty() => {
            if matches!(
                n.to_ascii_lowercase().as_str(),
                "none" | "default" | "initial" | "inherit" | "unset" | "revert" | "revert-layer"
            ) {
                return Err(ParseError::new(
                    format!(
                        "reserved keyword `{n}` cannot be used as an unquoted `@keyframes` name"
                    ),
                    span.offset,
                ));
            }
            Ok(n.clone())
        }
        [
            SpannedToken {
                token: CssToken::String(n),
                ..
            },
        ] if !n.is_empty() => Ok(n.clone()),
        _ => Err(ParseError::new(
            "`@keyframes` requires a single identifier or string name",
            offset,
        )),
    }
}

/// 在独立词法边界内解析原始 `@keyframes` 名称字符串（防前端 AST 文本拼接逃逸）。
///
/// # Errors
///
/// 词法失败或名称不符合 CSS Animations 1 规则时返回 [`ParseError`]。
pub fn parse_keyframe_name(raw: &str) -> Result<String, ParseError> {
    let tokens = tokenize(raw)?;
    parse_keyframe_name_tokens(&tokens, 0)
}

/// 在独立词法边界内解析关键帧停点选择器（`from`/`to`/`0%..=100%` 逗号列表）为万分之一百分点偏移（`0..=1_000_000`）。
///
/// # Errors
///
/// 词法失败、停点越界或包含非停点令牌时返回 [`ParseError`]。
pub fn parse_keyframe_selector_offsets_bp(raw: &str) -> Result<Vec<u32>, ParseError> {
    let tokens = tokenize(raw)?;
    let offsets = parse_keyframe_offsets(&tokens, 0)?;
    Ok(offsets
        .into_iter()
        .map(|p| (p * 10_000.0).round().clamp(0.0, 1_000_000.0) as u32)
        .collect())
}

fn parse_keyframe_offsets(tokens: &[SpannedToken], offset: usize) -> Result<Vec<f64>, ParseError> {
    let mut offsets = Vec::new();
    for segment in tokens.split(|t| matches!(t.token, CssToken::Comma)) {
        if offsets.len() >= MAX_KEYFRAME_OFFSETS_PER_STOP {
            return Err(ParseError::new(
                format!(
                    "keyframe stop exceeds maximum offset count ({MAX_KEYFRAME_OFFSETS_PER_STOP})"
                ),
                offset,
            ));
        }
        let trimmed = crate::parser::trim_ws(segment);
        match trimmed {
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
            ] if kw.eq_ignore_ascii_case("from") => offsets.push(0.0),
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
            ] if kw.eq_ignore_ascii_case("to") => offsets.push(100.0),
            [
                SpannedToken {
                    token: CssToken::Percentage { value, .. },
                    span,
                },
            ] => {
                if !value.is_finite() || !(0.0..=100.0).contains(value) {
                    return Err(ParseError::new(
                        format!("keyframe stop `{value}%` must be within `0%..=100%`"),
                        span.offset,
                    ));
                }
                offsets.push(*value);
            }
            _ => {
                return Err(ParseError::new(
                    "invalid keyframe stop: expected `from`, `to`, or a `0%..=100%` percentage",
                    trimmed.first().map_or(offset, |t| t.span.offset),
                ));
            }
        }
    }
    Ok(offsets)
}

///
/// 按 CSS Conditional 5，容器查询列表是非容错文法：任一分支为空、含非法名称或非法顶层语法
/// 时整条 `@container` 规则均解析失败；单个合法分支内部可包含 `<general-enclosed>`（仅使该分支
/// 求值为不匹配而不破坏同行其余合法分支）。
///
/// # Errors
///
/// 查询列表为空、分支数超上限、语法非法或受限档位包含逗号列表时返回 [`ParseError`]。
pub fn parse_container_query_list(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<ContainerQueryList, ParseError> {
    let tokens = tokenize(prelude)?;
    let trimmed = trim_ws(&tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "`@container` requires a query condition",
            0,
        ));
    }
    let groups = split_commas(trimmed)?;
    if profile == SelectorProfile::Restricted && groups.len() > 1 {
        return Err(ParseError::new(
            "comma-separated `@container` query lists are not supported in restricted profile",
            trimmed[0].span.offset,
        ));
    }
    if groups.len() > MAX_CONTAINER_QUERIES_PER_LIST {
        return Err(ParseError::new(
            format!(
                "`@container` query list exceeds maximum item count ({MAX_CONTAINER_QUERIES_PER_LIST})"
            ),
            trimmed[0].span.offset,
        ));
    }
    let mut queries = Vec::with_capacity(groups.len());
    let mut ops = 0usize;
    for group in groups {
        queries.push(parse_single_container_query(
            prelude, group, profile, &mut ops,
        )?);
    }
    Ok(ContainerQueryList { queries })
}

/// 解析单条 `@container` 前奏（不允许顶层逗号分隔多分支）。
///
/// # Errors
///
/// 查询语法非法、包含多条逗号分支或缺少条件括号时返回 [`ParseError`]。
pub fn parse_container_query(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<ContainerQuery, ParseError> {
    let mut list = parse_container_query_list(prelude, profile)?;
    if list.queries.len() != 1 {
        return Err(ParseError::new(
            "expected a single `@container` query without `,`",
            0,
        ));
    }
    Ok(list.queries.pop().expect("checked length 1"))
}

fn parse_single_container_query(
    prelude: &str,
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    ops: &mut usize,
) -> Result<ContainerQuery, ParseError> {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "`@container` requires a query condition",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let mut pos = 0;
    let mut name = None;
    let mut negated = false;
    if let Some(SpannedToken {
        token: CssToken::Ident(ident),
        span,
    }) = trimmed.get(pos)
    {
        let lower = ident.to_ascii_lowercase();
        if lower == "not" {
            negated = true;
            pos += 1;
        } else if matches!(
            lower.as_str(),
            "none"
                | "and"
                | "or"
                | "default"
                | "initial"
                | "inherit"
                | "unset"
                | "revert"
                | "revert-layer"
        ) {
            return Err(ParseError::new(
                format!("reserved keyword `{ident}` cannot be used as an `@container` name"),
                span.offset,
            ));
        } else {
            name = Some(ident.clone());
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if let Some(SpannedToken {
                token: CssToken::Ident(kw),
                ..
            }) = trimmed.get(pos)
                && kw.eq_ignore_ascii_case("not")
            {
                negated = true;
                pos += 1;
            }
        }
    }
    let mut features = Vec::new();
    skip_ws(trimmed, &mut pos);
    let cond = if negated {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "`@container` must contain at least one size condition",
                0,
            ));
        }
        let inner_cond =
            parse_container_in_parens(prelude, trimmed, &mut pos, profile, &mut features, 0, ops)?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "`not (...)` in `@container` cannot be followed by `and`/`or` without outer parentheses",
                extra.span.offset,
            ));
        }
        Some(inner_cond)
    } else if pos >= trimmed.len() {
        if name.is_some() && profile == SelectorProfile::FullCascade {
            None
        } else {
            return Err(ParseError::new(
                "`@container` must contain at least one size condition",
                0,
            ));
        }
    } else {
        Some(parse_container_condition_chain(
            prelude,
            &trimmed[pos..],
            profile,
            &mut features,
            0,
            ops,
        )?)
    };
    if cond.is_some() && features.is_empty() {
        return Err(ParseError::new(
            "`@container` must contain at least one size condition",
            0,
        ));
    }
    Ok(ContainerQuery {
        name,
        negated,
        features,
        condition: cond,
    })
}

/// 解析 `@supports` 条件前奏。
///
/// 按 CSS Conditional Rules Level 3/4：`selector(...)` 中的未知选择器不在解析期报错，
/// 而是留到静态求值阶段返回 `false`；`FullCascade` 档位下还接受 `<general-enclosed>`
/// （静态求值为 `false`），`Restricted` 档位继续严格报错。
///
/// # Errors
///
/// 语法非法、无括号混用 `and`/`or` 或括号不匹配时返回 [`ParseError`]。
pub fn parse_supports_condition(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<SupportsCondition, ParseError> {
    let tokens = tokenize(prelude)?;
    let mut pos = 0;
    let cond = parse_supports_root(prelude, &tokens, &mut pos, profile)?;
    skip_ws(&tokens, &mut pos);
    if let Some(tok) = tokens.get(pos) {
        return Err(ParseError::new(
            format!("unexpected token `{:?}` in `@supports`", tok.token),
            tok.span.offset,
        ));
    }
    Ok(cond)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoolCombinator {
    And,
    Or,
}

fn parse_container_in_parens(
    src: &str,
    trimmed: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    features: &mut Vec<ContainerFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerCondition, ParseError> {
    if matches!(trimmed[*pos].token, CssToken::LeftParen) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        let feat_len = features.len();
        match parse_container_paren_depth(src, inner, profile, features, depth, ops) {
            Ok(cond) => Ok(cond),
            Err(err) if is_hard_budget_error(&err) => Err(err),
            Err(_) if profile == SelectorProfile::FullCascade => {
                if depth > MAX_QUERY_DEPTH {
                    return Err(ParseError::new(
                        "`@container` condition nesting exceeds maximum depth",
                        open,
                    ));
                }
                validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                features.truncate(feat_len);
                let feat = ContainerFeature::Other("general-enclosed".to_owned());
                features.push(feat.clone());
                Ok(ContainerCondition::Feature(feat))
            }
            Err(err) => Err(err),
        }
    } else if let CssToken::Function(fn_name) = &trimmed[*pos].token {
        let open = trimmed[*pos].span.offset;
        let fn_name = fn_name.clone();
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        if profile == SelectorProfile::Restricted {
            return Err(ParseError::new(
                format!("unsupported `@container` function `{fn_name}(…)`"),
                open,
            )
            .with_suggestion("use inline-size range conditions such as `(width >= 30rem)`"));
        }
        if depth > MAX_QUERY_DEPTH {
            return Err(ParseError::new(
                "`@container` condition nesting exceeds maximum depth",
                open,
            ));
        }
        let feat = if fn_name.eq_ignore_ascii_case("style") {
            match parse_style_query_condition(src, inner, depth + 1, ops) {
                Ok(sc) => ContainerFeature::Style(sc),
                Err(StyleParseErr::GeneralEnclosed(_)) => {
                    validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                    ContainerFeature::Other("general-enclosed".to_owned())
                }
                Err(err @ (StyleParseErr::Hard(_) | StyleParseErr::TrailingTokens(_))) => {
                    return Err(err.into_parse_error());
                }
            }
        } else {
            validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
            ContainerFeature::Other(fn_name.to_ascii_lowercase())
        };
        features.push(feat.clone());
        Ok(ContainerCondition::Feature(feat))
    } else {
        Err(ParseError::new(
            "expected `(...)` condition in `@container`",
            trimmed[*pos].span.offset,
        ))
    }
}

fn parse_container_condition_chain(
    src: &str,
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    features: &mut Vec<ContainerFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerCondition, ParseError> {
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
                    "expected `and` or `or` between `@container` conditions",
                    trimmed[pos].span.offset,
                ));
            };
            let next_op = if kw.eq_ignore_ascii_case("and") {
                BoolCombinator::And
            } else if kw.eq_ignore_ascii_case("or") {
                BoolCombinator::Or
            } else {
                return Err(ParseError::new(
                    "expected `and` or `or` between `@container` conditions",
                    span.offset,
                ));
            };
            if let Some(prev) = combinator
                && prev != next_op
            {
                return Err(ParseError::new(
                    "cannot mix `and` and `or` in `@container` without parentheses",
                    span.offset,
                ));
            }
            combinator = Some(next_op);
            *ops += 1;
            if *ops > MAX_CONDITION_OPS {
                return Err(ParseError::new(
                    "`@container` condition exceeds maximum operator count",
                    span.offset,
                ));
            }
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and`/`or` without condition in `@container`",
                    span.offset,
                ));
            }
        }
        items.push(parse_container_in_parens(
            src, trimmed, &mut pos, profile, features, depth, ops,
        )?);
    }

    if items.is_empty() {
        return Err(ParseError::new(
            "`@container` must contain at least one size condition",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }
    if items.len() == 1 {
        Ok(items.pop().unwrap())
    } else if combinator == Some(BoolCombinator::Or) {
        Ok(ContainerCondition::Or(items))
    } else {
        Ok(ContainerCondition::And(items))
    }
}

fn parse_container_paren_depth(
    src: &str,
    inner: &[SpannedToken],
    profile: SelectorProfile,
    out: &mut Vec<ContainerFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@container` condition nesting exceeds maximum depth",
            inner.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(inner);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `()` in `@container`", 0));
    }
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.first()
        && kw.eq_ignore_ascii_case("not")
        && trimmed.len() > 1
    {
        let mut pos = 1;
        skip_ws(trimmed, &mut pos);
        if matches!(
            trimmed.get(pos).map(|t| &t.token),
            Some(CssToken::LeftParen | CssToken::Function(_))
        ) {
            let inner_cond =
                parse_container_in_parens(src, trimmed, &mut pos, profile, out, depth + 1, ops)?;
            skip_ws(trimmed, &mut pos);
            if let Some(extra) = trimmed.get(pos) {
                return Err(ParseError::new(
                    "unexpected token after `not (...)` inside `@container` group",
                    extra.span.offset,
                ));
            }
            return Ok(ContainerCondition::Not(Box::new(inner_cond)));
        }
    }
    if matches!(trimmed[0].token, CssToken::LeftParen)
        || (matches!(trimmed[0].token, CssToken::Function(_)) && !has_top_level_range_op(trimmed))
    {
        return parse_container_condition_chain(src, trimmed, profile, out, depth + 1, ops);
    }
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
                "expected single container feature name before `:`",
                0,
            ));
        };
        if right.is_empty() {
            return Err(ParseError::new(
                format!("missing value for `@container` feature `{name}`"),
                span.offset,
            ));
        }
        let val = parse_value_tokens(right)?;
        let feat = match name.to_ascii_lowercase().as_str() {
            "min-width" | "min-inline-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::InlineSize {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-width" | "max-inline-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::InlineSize {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "width" | "inline-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::InlineSize {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            "min-height" | "min-block-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::BlockSize {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-height" | "max-block-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::BlockSize {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "height" | "block-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::BlockSize {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            "orientation" if profile == SelectorProfile::FullCascade => {
                let orient = expect_ident_value(&val, span.offset)?;
                if !matches!(orient.as_str(), "portrait" | "landscape") {
                    return Err(ParseError::new(
                        format!("invalid `@container` orientation `{orient}`"),
                        span.offset,
                    ));
                }
                ContainerFeature::Orientation(orient)
            }
            "min-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&val, span.offset)?;
                ContainerFeature::AspectRatio {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&val, span.offset)?;
                ContainerFeature::AspectRatio {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&val, span.offset)?;
                ContainerFeature::AspectRatio {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@container` feature `{other}`"),
                    span.offset,
                ));
            }
        };
        out.push(feat.clone());
        return Ok(ContainerCondition::Feature(feat));
    }
    if profile == SelectorProfile::FullCascade
        && let [
            SpannedToken {
                token: CssToken::Ident(name),
                ..
            },
        ] = trimmed
    {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "width" | "inline-size" | "height" | "block-size" | "aspect-ratio" | "orientation"
        ) {
            let feat = ContainerFeature::Boolean(lower);
            out.push(feat.clone());
            return Ok(ContainerCondition::Feature(feat));
        }
    }
    let mut range_conds = Vec::new();
    parse_range_feature(trimmed, |axis, op, value, _raw_tokens, offset| {
        let feat = match axis {
            "width" | "inline-size" => {
                validate_container_length_value(&value, offset)?;
                ContainerFeature::InlineSize { op, value }
            }
            "height" | "block-size" => {
                validate_container_length_value(&value, offset)?;
                ContainerFeature::BlockSize { op, value }
            }
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&value, offset)?;
                ContainerFeature::AspectRatio { op, value }
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@container` range feature `{other}`"),
                    offset,
                ));
            }
        };
        out.push(feat.clone());
        range_conds.push(ContainerCondition::Feature(feat));
        Ok(())
    })?;
    if range_conds.len() == 1 {
        Ok(range_conds.pop().unwrap())
    } else {
        Ok(ContainerCondition::And(range_conds))
    }
}

fn is_css_length_unit(unit: &Unit) -> bool {
    match unit {
        Unit::Px
        | Unit::Pt
        | Unit::Rem
        | Unit::Em
        | Unit::Vw
        | Unit::Vh
        | Unit::Dvw
        | Unit::Dvh
        | Unit::Svw
        | Unit::Svh
        | Unit::Lvw
        | Unit::Lvh
        | Unit::Ch
        | Unit::Ex
        | Unit::Cap
        | Unit::Ic
        | Unit::Lh
        | Unit::Rlh
        | Unit::Cqw
        | Unit::Cqh
        | Unit::Cqi
        | Unit::Cqb
        | Unit::Cqmin
        | Unit::Cqmax => true,
        Unit::Other(s) => matches!(
            s.as_str(),
            "cm" | "mm"
                | "q"
                | "in"
                | "pc"
                | "rex"
                | "rch"
                | "rcap"
                | "ric"
                | "vi"
                | "vb"
                | "vmin"
                | "vmax"
                | "svi"
                | "svb"
                | "svmin"
                | "svmax"
                | "lvi"
                | "lvb"
                | "lvmin"
                | "lvmax"
                | "dvi"
                | "dvb"
                | "dvmin"
                | "dvmax"
        ),
        _ => false,
    }
}

fn is_css_math_function(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "calc"
            | "min"
            | "max"
            | "clamp"
            | "abs"
            | "round"
            | "mod"
            | "rem"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "sqrt"
            | "hypot"
            | "log"
            | "exp"
            | "sign"
    )
}

fn validate_container_length_value(val: &CssValue, offset: usize) -> Result<(), ParseError> {
    match val {
        CssValue::Dimension { unit, .. } if is_css_length_unit(unit) => Ok(()),
        CssValue::Number(n) if *n == 0.0 => Ok(()),
        CssValue::Calc(_) => Ok(()),
        CssValue::Function { name, .. } if is_css_math_function(name) => Ok(()),
        _ => Err(ParseError::new(
            "invalid length value in `@container` size feature",
            offset,
        )),
    }
}

fn is_container_ratio_term(val: &CssValue) -> bool {
    match val {
        CssValue::Number(n) => *n >= 0.0,
        CssValue::Calc(_) => true,
        CssValue::Function { name, .. } => is_css_math_function(name),
        _ => false,
    }
}

fn validate_container_ratio_value(val: &CssValue, offset: usize) -> Result<(), ParseError> {
    match val {
        CssValue::Ratio {
            numerator,
            denominator,
        } if *numerator >= 0.0 && *denominator >= 0.0 => Ok(()),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if matches!(
            items.as_slice(),
            [a, CssValue::Delim('/'), b]
                if is_container_ratio_term(a) && is_container_ratio_term(b)
        ) =>
        {
            Ok(())
        }
        other if is_container_ratio_term(other) => Ok(()),
        _ => Err(ParseError::new(
            "invalid ratio value in `@container` aspect-ratio feature",
            offset,
        )),
    }
}

pub(crate) fn expect_ident_value(val: &CssValue, offset: usize) -> Result<String, ParseError> {
    match val {
        CssValue::Ident(s) => Ok(s.to_ascii_lowercase()),
        _ => Err(ParseError::new(
            "expected keyword value in media feature",
            offset,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{ParsedRule, RuleCondition, parse_stylesheet};

    #[test]
    fn at_rule_descriptors_properties_and_container_functions_normalize_ascii_case() {
        let sheet = parse_stylesheet(
            r#"
            @PROPERTY --x { SYNTAX: "*"; INHERITS: TRUE; INITIAL-VALUE: 10px; }
            @MEDIA (MIN-WIDTH: 40rem) { .a { color: red; } }
            @SUPPORTS (DISPLAY: flex) { .b { display: flex; } }
            @CONTAINER STYLE(--a: 1) { .c { color: blue; } }
            "#,
            SelectorProfile::FullCascade,
        )
        .expect("uppercase CSS at-rules and descriptors must parse cleanly");

        assert_eq!(sheet.rules.len(), 4);
        assert!(matches!(
            &sheet.rules[0],
            ParsedRule::Property { rule: prop, .. }
                if prop.name == "--x"
                    && prop.syntax.as_deref() == Some("*")
                    && prop.inherits == Some(true)
                    && prop.initial_value.as_deref() == Some("10px")
        ));
        let ParsedRule::Style { conditions, .. } = &sheet.rules[2] else {
            panic!("expected style rule under @supports");
        };
        let [cond] = conditions.as_ref() else {
            panic!("expected single @supports condition");
        };
        let RuleCondition::Supports(condition) = cond.as_ref() else {
            panic!("expected single @supports condition");
        };
        assert_eq!(
            condition,
            &SupportsCondition::Declaration {
                property: "display".to_owned(),
                value: "flex".to_owned(),
            }
        );
        assert!(condition.evaluate(&|p, v| p == "display" && v == "flex", &|_| false));

        // 自定义属性名在 `@supports` 中保持大小写敏感。
        let custom_cond = parse_supports_condition("(--MyVar: 1)", SelectorProfile::Restricted)
            .expect("custom property in @supports");
        assert_eq!(
            custom_cond,
            SupportsCondition::Declaration {
                property: "--MyVar".to_owned(),
                value: " 1".to_owned(),
            }
        );

        let ParsedRule::Style { conditions, .. } = &sheet.rules[3] else {
            panic!("expected style rule under @container");
        };
        let [cond] = conditions.as_ref() else {
            panic!("expected single @container condition");
        };
        let RuleCondition::Container(list) = cond.as_ref() else {
            panic!("expected single @container condition");
        };
        assert_eq!(list.queries.len(), 1);
        assert_eq!(
            list.queries[0].condition,
            Some(ContainerCondition::Feature(ContainerFeature::Style(
                StyleCondition::Feature(StyleFeature::CustomProp {
                    name: "--a".to_owned(),
                    value: Some("1".to_owned()),
                })
            )))
        );
    }
}
