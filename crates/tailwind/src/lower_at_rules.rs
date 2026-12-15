//! Tailwind 下沉规则的 `@property` 提升收集与外层 at-rule 校验/层序保留辅助。
//!
//! 独立封装 `@root` `@property` 延迟收集与 `normalize_or_prune_at_rules`，使 `lower.rs`
//! 聚焦于自顶向下变体展开与 AST 扁平化，同时避免被 Tailwind 拒绝的候选提前污染样式表。

use std::borrow::Cow;

use zenui_css::at_rule::{
    parse_container_query_list, parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize, trim_css_ascii_ws};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, SheetBuilder, SheetParseError,
};

use crate::lower::MAX_LOWER_AST_DEPTH;
use crate::order::AstNode;
use crate::utility_capability::check_extracted_at_rule_prelude;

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

fn parse_at_rule_header(raw_name: &str, raw_params: &str) -> Option<(String, String)> {
    if let Ok(tokens) = tokenize(raw_name) {
        let mut non_ws = tokens
            .iter()
            .filter(|t| !matches!(t.token, CssToken::Whitespace));
        if let Some(SpannedToken {
            token: CssToken::AtKeyword(kw),
            ..
        }) = non_ws.next()
            && non_ws.next().is_none()
        {
            let lower = kw.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "media" | "supports" | "container" | "starting-style" | "layer"
            ) {
                return Some((lower, trim_css_ascii_ws(raw_params).to_owned()));
            }
        }
    }
    let full: Cow<'_, str> = if raw_params.is_empty() {
        Cow::Borrowed(raw_name)
    } else {
        Cow::Owned(format!("{raw_name} {raw_params}"))
    };
    let tokens = tokenize(&full).ok()?;
    let first = tokens
        .iter()
        .find(|t| !matches!(t.token, CssToken::Whitespace))?;
    let CssToken::AtKeyword(kw) = &first.token else {
        return None;
    };
    let params = trim_css_ascii_ws(&full[first.span.offset + first.span.len..]).to_owned();
    Some((kw.to_ascii_lowercase(), params))
}

pub(crate) fn normalize_or_prune_at_rules(at_rules: Vec<(String, String)>) -> NormalizedAtRules {
    let mut out = Vec::with_capacity(at_rules.len());
    for (raw_name, raw_params) in at_rules {
        let Some((lower, trimmed_owned)) = parse_at_rule_header(&raw_name, &raw_params) else {
            return NormalizedAtRules::Pruned(out);
        };
        let trimmed = trimmed_owned.as_str();
        // `@media` 直接委托 `zenui-css` 的 `FullCascade` 容错前奏解析器（先于严格词法切分），
        // 确保含 `<bad-url>`/`<bad-string>` 的混合列表仅降级坏分支为 `not all`，
        // 同时拒绝未闭合分隔符、未闭合词法单元以及顶层 `;`/`{`/`}`。
        if lower == "media" {
            match parse_media_query_list_full_cascade(trimmed) {
                Ok(Some(list)) => {
                    if !list.queries.is_empty() {
                        out.push(("@media".to_owned(), trimmed_owned));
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
                out.push(("@supports".to_owned(), trimmed_owned));
            }
            "container" => {
                if !has_non_ws_params
                    || !prelude_tokens_safe_and_balanced(&param_tokens)
                    || parse_container_query_list(trimmed, SelectorProfile::FullCascade).is_err()
                {
                    return NormalizedAtRules::Pruned(out);
                }
                out.push(("@container".to_owned(), trimmed_owned));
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
                out.push(("@layer".to_owned(), trimmed_owned));
            }
            _ => return NormalizedAtRules::Pruned(out),
        }
    }
    NormalizedAtRules::Live(out)
}

/// 扁平化前的下沉 AST 节点（迭代析构，避免深嵌套触发栈溢出）。
#[derive(Clone, Debug)]
pub(crate) enum LowerNode {
    Decl {
        property: String,
        value: String,
        important: bool,
    },
    Rule {
        selector: String,
        children: Vec<LowerNode>,
    },
    AtRule {
        name: String,
        params: String,
        children: Vec<LowerNode>,
    },
}

impl Drop for LowerNode {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Rule { children, .. } | Self::AtRule { children, .. } => {
                stack.append(children);
            }
            Self::Decl { .. } => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Rule { children, .. } | Self::AtRule { children, .. } => {
                    stack.append(children);
                }
                Self::Decl { .. } => {}
            }
        }
    }
}

pub(crate) fn ast_contains_rule_or_at_rule(nodes: &[AstNode]) -> bool {
    nodes.iter().any(|n| match n {
        AstNode::Rule { .. } | AstNode::AtRule { .. } => true,
        AstNode::AtRoot { nodes } => ast_contains_rule_or_at_rule(nodes),
        AstNode::Declaration { .. } => false,
    })
}

pub(crate) fn convert_ast_nodes(
    nodes: &[AstNode],
    strip_injected_content: &mut bool,
    pending_props: &mut Vec<HoistedProperty>,
    prune_inactive_supports: Option<CapabilityMatrix>,
    depth: usize,
) -> Result<Vec<LowerNode>, SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "lowered AST exceeds maximum nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if property == "--tw-sort" {
                    continue;
                }
                if *strip_injected_content
                    && !*important
                    && property == "content"
                    && val == "var(--tw-content)"
                {
                    *strip_injected_content = false;
                    continue;
                }
                out.push(LowerNode::Decl {
                    property: property.clone(),
                    value: val.clone(),
                    important: *important,
                });
            }
            AstNode::Declaration { value: None, .. } => {}
            AstNode::AtRoot { nodes: root_nodes } => {
                for rn in root_nodes {
                    collect_hoisted_at_root(rn, pending_props, depth + 1)?;
                }
            }
            AstNode::Rule {
                selector,
                nodes: nested_nodes,
            } => {
                let children = convert_ast_nodes(
                    nested_nodes,
                    strip_injected_content,
                    pending_props,
                    prune_inactive_supports,
                    depth + 1,
                )?;
                out.push(LowerNode::Rule {
                    selector: selector.clone(),
                    children,
                });
            }
            AstNode::AtRule {
                name,
                params,
                nodes: nested_nodes,
            } => {
                if name.eq_ignore_ascii_case("@property") {
                    collect_hoisted_at_root(node, pending_props, depth)?;
                    continue;
                }
                if let Some(matrix) = prune_inactive_supports
                    && name.eq_ignore_ascii_case("@supports")
                    && !matrix
                        .evaluate_supports_css(trim_css_ascii_ws(params))
                        .unwrap_or(false)
                {
                    continue;
                }
                let children = convert_ast_nodes(
                    nested_nodes,
                    strip_injected_content,
                    pending_props,
                    prune_inactive_supports,
                    depth + 1,
                )?;
                out.push(LowerNode::AtRule {
                    name: name.clone(),
                    params: params.clone(),
                    children,
                });
            }
        }
    }
    Ok(out)
}

/// 构造 `CURRENT` 下沉遇到非法或死选择器分支时的闭默认能力错误。
pub(crate) fn dead_selector_capability_error(target: &str) -> CapabilityError {
    CapabilityError::new(
        target,
        CapabilityStatus::Unsupported {
            reason: "lowered variant or nested rule selector is invalid under `CapabilityMatrix::CURRENT`",
            suggestion: "avoid incompatible variant chains or nested `:has()`/`:not()` combinator injections",
        },
    )
}

/// 在 `CURRENT` 下严格校验下沉规则的全部外层 at-rule，拒绝静默裁剪、空 `@media` 省略或非法前奏。
pub(crate) fn validate_lowered_at_rules_for_current(
    at_rules: &[(String, String)],
    current: CapabilityMatrix,
) -> Result<Vec<(String, String)>, CapabilityError> {
    for (raw_name, raw_params) in at_rules {
        let Some((lower, trimmed)) = parse_at_rule_header(raw_name, raw_params) else {
            return Err(CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS at-rule emitted by Tailwind candidate",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            ));
        };
        let param_tokens = tokenize(&trimmed).map_err(|_| {
            CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS at-rule prelude emitted by Tailwind candidate",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            )
        })?;
        if !prelude_tokens_safe_and_balanced(&param_tokens) {
            return Err(CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "at-rule prelude contains forbidden tokens or unbalanced delimiters",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            ));
        }
        check_extracted_at_rule_prelude(
            &lower,
            &trimmed,
            raw_name,
            "unsupported CSS at-rule emitted by Tailwind candidate",
            "use supported `@media`, `@container`, or `@supports` variants",
            current,
        )?;
    }
    match normalize_or_prune_at_rules(at_rules.to_vec()) {
        NormalizedAtRules::Live(live) if live.len() == at_rules.len() => Ok(live),
        NormalizedAtRules::Live(_) | NormalizedAtRules::Pruned(_) => Err(CapabilityError::new(
            "@rule",
            CapabilityStatus::Unsupported {
                reason: "malformed or pruned CSS at-rule is not allowed under `CapabilityMatrix::CURRENT`",
                suggestion: "use supported `@media`, `@container`, or `@supports` variants",
            },
        )),
    }
}
