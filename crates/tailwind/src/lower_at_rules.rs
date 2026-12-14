//! Tailwind 下沉规则的 `@property` 提升收集与外层 at-rule 校验/层序保留辅助。
//!
//! 独立封装 `@root` `@property` 延迟收集与 `normalize_or_prune_at_rules`，使 `lower.rs`
//! 聚焦于自顶向下变体展开与 AST 扁平化，同时避免被 Tailwind 拒绝的候选提前污染样式表。

use zenui_css::at_rule::{
    parse_container_query_list, parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize, trim_css_ascii_ws};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{SheetBuilder, SheetParseError};

use crate::lower::MAX_LOWER_AST_DEPTH;
use crate::order::AstNode;

/// 待提交到 [`SheetBuilder::push_lowered_property`] 的提升 `@property` 记录。
pub(crate) type HoistedProperty = (String, Vec<(String, String)>);

/// 收集 `AstNode::AtRoot` 内的 `@property` 定义至暂存列表，待候选确认未被变体阶段拒绝后再写入样式表。
pub(crate) fn collect_hoisted_at_root(
    node: &AstNode,
    out: &mut Vec<HoistedProperty>,
    depth: usize,
) -> Result<(), SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "hoisted `@property` AST exceeds maximum nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    match node {
        AstNode::AtRule {
            name,
            params,
            nodes,
        } if name.eq_ignore_ascii_case("@property") => {
            let prop_name = trim_css_ascii_ws(params).to_owned();
            let mut descriptors: Vec<(String, String)> = Vec::new();
            for decl in nodes {
                if let AstNode::Declaration {
                    property,
                    value: Some(val),
                    important: false,
                } = decl
                {
                    descriptors.push((property.clone(), val.clone()));
                }
            }
            out.push((prop_name, descriptors));
        }
        AstNode::AtRoot { nodes } => {
            for child in nodes {
                collect_hoisted_at_root(child, out, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn has_layer_at_rule(at_rules: &[(String, String)]) -> bool {
    at_rules
        .iter()
        .any(|(name, _)| name.trim_ascii().eq_ignore_ascii_case("@layer"))
}

pub(crate) fn record_outer_layers(
    builder: &mut SheetBuilder,
    at_rules: &[(String, String)],
) -> Result<(), SheetParseError> {
    if has_layer_at_rule(at_rules) {
        let _ = builder.push_lowered_rule(0, "*", at_rules, &[], None)?;
    }
    Ok(())
}

pub(crate) fn record_pruned_outer_layers(
    builder: &mut SheetBuilder,
    at_rules: Vec<(String, String)>,
) -> Result<(), SheetParseError> {
    let prefix = match normalize_or_prune_at_rules(at_rules) {
        NormalizedAtRules::Live(v) | NormalizedAtRules::Pruned(v) => v,
    };
    record_outer_layers(builder, &prefix)
}

fn is_valid_single_layer_name(tokens: &[SpannedToken]) -> bool {
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    let trimmed = &tokens[start..end];
    if trimmed.is_empty() {
        return false;
    }
    let mut expect_ident = true;
    for tok in trimmed {
        match &tok.token {
            CssToken::Ident(_) if expect_ident => expect_ident = false,
            CssToken::Delim('.') if !expect_ident => expect_ident = true,
            _ => return false,
        }
    }
    !expect_ident
}

fn prelude_tokens_safe_and_balanced(tokens: &[SpannedToken]) -> bool {
    let mut stack: Vec<u8> = Vec::new();
    for tok in tokens {
        if stack.is_empty()
            && matches!(
                tok.token,
                CssToken::Semicolon | CssToken::LeftBrace | CssToken::RightBrace
            )
        {
            return false;
        }
        match &tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(b')'),
            CssToken::LeftBracket => stack.push(b']'),
            CssToken::LeftBrace => stack.push(b'}'),
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                let expected = match &tok.token {
                    CssToken::RightParen => b')',
                    CssToken::RightBracket => b']',
                    CssToken::RightBrace => b'}',
                    _ => unreachable!(),
                };
                if stack.pop() != Some(expected) {
                    return false;
                }
            }
            _ => {}
        }
    }
    stack.is_empty()
}

/// 校验并规范化下沉规则的 at-rule 包装栈：
/// 匹配浏览器容错语义，将非法/未知 at-rule（如 `not-[@media_only_screen]:`、`[@unknown_foo]:`）
/// 裁剪为死分支并返回其外层已合法前缀以保留 `@layer` 声明顺序，省略空 `@media` 无条件包装，
/// 并直接复用 `zenui-css` 的 `FullCascade` 解析器处理 `@media` 容错逗号列表、`<general-enclosed>`
/// 与 `@container` 逗号查询列表。
pub(crate) enum NormalizedAtRules {
    Live(Vec<(String, String)>),
    Pruned(Vec<(String, String)>),
}

pub(crate) fn normalize_or_prune_at_rules(at_rules: Vec<(String, String)>) -> NormalizedAtRules {
    let mut out = Vec::with_capacity(at_rules.len());
    for (raw_name, raw_params) in at_rules {
        let Ok(tokens) = tokenize(&raw_name) else {
            return NormalizedAtRules::Pruned(out);
        };
        let mut non_ws = tokens
            .iter()
            .filter(|t| !matches!(t.token, CssToken::Whitespace));
        let Some(SpannedToken {
            token: CssToken::AtKeyword(kw),
            ..
        }) = non_ws.next()
        else {
            return NormalizedAtRules::Pruned(out);
        };
        if non_ws.next().is_some() {
            return NormalizedAtRules::Pruned(out);
        }
        let lower = kw.to_ascii_lowercase();
        let trimmed = trim_css_ascii_ws(&raw_params);
        // `@media` 直接委托 `zenui-css` 的 `FullCascade` 容错前奏解析器（先于严格词法切分），
        // 确保含 `<bad-url>`/`<bad-string>` 的混合列表仅降级坏分支为 `not all`，
        // 同时拒绝未闭合分隔符、未闭合词法单元以及顶层 `;`/`{`/`}`。
        if lower == "media" {
            match parse_media_query_list_full_cascade(trimmed) {
                Ok(Some(list)) => {
                    if !list.queries.is_empty() {
                        out.push(("@media".to_owned(), trimmed.to_owned()));
                    }
                    continue;
                }
                Ok(None) | Err(_) => return NormalizedAtRules::Pruned(out),
            }
        }
        let Ok(param_tokens) = tokenize(trimmed) else {
            return NormalizedAtRules::Pruned(out);
        };
        let has_non_ws_params = param_tokens
            .iter()
            .any(|t| !matches!(t.token, CssToken::Whitespace));
        match lower.as_str() {
            "supports" => {
                if !has_non_ws_params
                    || !prelude_tokens_safe_and_balanced(&param_tokens)
                    || parse_supports_condition(trimmed, SelectorProfile::FullCascade).is_err()
                {
                    return NormalizedAtRules::Pruned(out);
                }
                out.push(("@supports".to_owned(), trimmed.to_owned()));
            }
            "container" => {
                if !has_non_ws_params
                    || !prelude_tokens_safe_and_balanced(&param_tokens)
                    || parse_container_query_list(trimmed, SelectorProfile::FullCascade).is_err()
                {
                    return NormalizedAtRules::Pruned(out);
                }
                out.push(("@container".to_owned(), trimmed.to_owned()));
            }
            "starting-style" => {
                if has_non_ws_params {
                    return NormalizedAtRules::Pruned(out);
                }
                out.push(("@starting-style".to_owned(), String::new()));
            }
            "layer" => {
                if !prelude_tokens_safe_and_balanced(&param_tokens)
                    || (has_non_ws_params && !is_valid_single_layer_name(&param_tokens))
                {
                    return NormalizedAtRules::Pruned(out);
                }
                out.push(("@layer".to_owned(), trimmed.to_owned()));
            }
            _ => return NormalizedAtRules::Pruned(out),
        }
    }
    NormalizedAtRules::Live(out)
}
