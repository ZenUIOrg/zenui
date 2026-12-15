//! Tailwind 下沉规则的 `@property` 提升收集与外层 at-rule 校验/层序保留辅助。
//!
//! 独立封装 `@root` `@property` 延迟收集与 `normalize_or_prune_at_rules`，使 `lower.rs`
//! 聚焦于自顶向下变体展开与 AST 扁平化，同时避免被 Tailwind 拒绝的候选提前污染样式表。

use std::borrow::Cow;
use std::collections::HashSet;

use zenui_css::at_rule::{
    ANON_LAYER_BUDGET_BYTES, MAX_LAYER_NAME_BYTES, MAX_PARSED_RULES_PER_SHEET, escape_css_ident,
    parse_container_query_list, parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize, trim_css_ascii_ws};
use zenui_css::parser::{
    MAX_BLOCK_DEPTH, is_hard_resource_limit_error, parse_property_descriptors_full_cascade,
    parse_single_layer_name, parse_single_lowered_declaration,
};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::value::{DeclInternError, MAX_INTERNED_VALUE_BYTES};
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, InternCapacityError,
    MAX_INTERNED_NAME_BYTES, PropertySyntax, SheetBuilder, SheetParseError,
};

use crate::lower::{LowerError, MAX_LOWER_AST_DEPTH, MAX_LOWERED_RULES_TOTAL};
use crate::lower_selector::prune_dead_selector_branches;
use crate::order::AstNode;
use crate::utility::CompiledEmission;
use crate::utility_capability::{check_extracted_at_rule_prelude, decode_single_property_ident};
use crate::utility_capability_slots::has_unbalanced_or_top_level_semi;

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
    if at_rules.len() > MAX_BLOCK_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
        )));
    }
    let prefix = match normalize_or_prune_at_rules(at_rules)? {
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

pub(crate) fn normalize_or_prune_at_rules(
    at_rules: Vec<(String, String)>,
) -> Result<NormalizedAtRules, SheetParseError> {
    let mut out = Vec::with_capacity(at_rules.len());
    for (raw_name, raw_params) in at_rules {
        let Some((lower, trimmed_owned)) = parse_at_rule_header(&raw_name, &raw_params) else {
            return Ok(NormalizedAtRules::Pruned(out));
        };
        let trimmed = trimmed_owned.as_str();
        // `@media` 直接委托 `zenui-css` 的 `FullCascade` 容错前奏解析器（先于严格词法切分），
        // 确保含 `<bad-url>`/`<bad-string>` 的混合列表仅降级坏分支为 `not all`，
        // 同时拒绝未闭合分隔符、未闭合词法单元以及顶层 `;`/`{`/`}`，硬资源上限错误向上传播。
        if lower == "media" {
            match parse_media_query_list_full_cascade(trimmed) {
                Ok(Some(list)) => {
                    if !list.queries.is_empty() {
                        out.push(("@media".to_owned(), trimmed_owned));
                    }
                    continue;
                }
                Err(err) if is_hard_resource_limit_error(&err) => {
                    return Err(SheetParseError::Parse(err.to_string()));
                }
                Ok(None) | Err(_) => return Ok(NormalizedAtRules::Pruned(out)),
            }
        }
        let param_tokens = match tokenize(trimmed) {
            Ok(toks) => toks,
            Err(err) if is_hard_resource_limit_error(&err) => {
                return Err(SheetParseError::Parse(err.to_string()));
            }
            Err(_) => return Ok(NormalizedAtRules::Pruned(out)),
        };
        let has_non_ws_params = param_tokens
            .iter()
            .any(|t| !matches!(t.token, CssToken::Whitespace));
        match lower.as_str() {
            "supports" => {
                if !has_non_ws_params || !prelude_tokens_safe_and_balanced(&param_tokens) {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                if let Err(err) = parse_supports_condition(trimmed, SelectorProfile::FullCascade) {
                    if is_hard_resource_limit_error(&err) {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@supports".to_owned(), trimmed_owned));
            }
            "container" => {
                if !has_non_ws_params || !prelude_tokens_safe_and_balanced(&param_tokens) {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                if let Err(err) = parse_container_query_list(trimmed, SelectorProfile::FullCascade)
                {
                    if is_hard_resource_limit_error(&err) {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@container".to_owned(), trimmed_owned));
            }
            "starting-style" => {
                if has_non_ws_params {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@starting-style".to_owned(), String::new()));
            }
            "layer" => {
                if !prelude_tokens_safe_and_balanced(&param_tokens)
                    || (has_non_ws_params && !is_valid_single_layer_name(&param_tokens))
                {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@layer".to_owned(), trimmed_owned));
            }
            _ => return Ok(NormalizedAtRules::Pruned(out)),
        }
    }
    Ok(NormalizedAtRules::Live(out))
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

pub(crate) fn flat_ast_within_full_cascade_fast_budget(nodes: &[AstNode]) -> bool {
    nodes.iter().all(|node| match node {
        AstNode::Declaration {
            property,
            value: Some(val),
            ..
        } => {
            property.len() <= MAX_INTERNED_NAME_BYTES
                && !property.bytes().any(|b| b == b'\\' || b == 0)
                && val.len() <= 512
                && !val
                    .bytes()
                    .any(|b| matches!(b, b'(' | b'[' | b'{' | b'\\' | 0))
        }
        AstNode::Declaration { value: None, .. } => true,
        AstNode::Rule { .. } | AstNode::AtRule { .. } | AstNode::AtRoot { .. } => false,
    })
}

pub(crate) fn convert_ast_nodes(
    nodes: &[AstNode],
    strip_injected_content: &mut bool,
    pending_props: &mut Vec<HoistedProperty>,
    prune_inactive_supports: Option<CapabilityMatrix>,
    depth: usize,
    allow_bare_property: bool,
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
                    false,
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
                    if allow_bare_property {
                        collect_hoisted_at_root(node, pending_props, depth)?;
                    }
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
                    false,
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

/// 校验单个 `@property` `AstNode::AtRule` 节点的名称、描述符与边界，再经 Tier-1 样式表门禁完成完整校验。
pub(crate) fn check_at_property_ast_node(
    name: &str,
    params: &str,
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let target = format!("{name} {params}");
    let params_trimmed = trim_css_ascii_ws(params);
    let decoded_name = decode_single_property_ident(params_trimmed)?;
    let params_boundary_ok = tokenize(&format!("{params_trimmed}  {{")).is_ok_and(|toks| {
        matches!(
            toks.iter().map(|t| &t.token).collect::<Vec<_>>().as_slice(),
            [
                CssToken::Ident(id),
                CssToken::Whitespace,
                CssToken::LeftBrace
            ] if id == &decoded_name
        )
    });
    if !decoded_name.starts_with("--") || !params_boundary_ok {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: "`@property` name must be a single valid custom property identifier starting with `--`",
                suggestion: "use a custom property name such as `--my-token`",
            },
        ));
    }
    let mut body = String::new();
    for child in nodes {
        match child {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if *important {
                    return Err(CapabilityError::new(
                        target,
                        CapabilityStatus::Unsupported {
                            reason: "`@property` descriptors must not use `!important`",
                            suggestion: "remove `!important` from `@property` descriptors",
                        },
                    ));
                }
                let prop_trimmed = trim_css_ascii_ws(property);
                let decoded_prop = decode_single_property_ident(prop_trimmed)?;
                let prop_boundary_ok = tokenize(&format!("{prop_trimmed}:")).is_ok_and(|toks| {
                    matches!(
                        toks.iter().map(|t| &t.token).collect::<Vec<_>>().as_slice(),
                        [CssToken::Ident(id), CssToken::Colon] if id == &decoded_prop
                    )
                });
                let val_tokens = tokenize(val).map_err(|_| {
                    CapabilityError::new(
                        target.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "malformed `@property` descriptor value",
                            suggestion: "provide a valid CSS value for each `@property` descriptor",
                        },
                    )
                })?;
                let val_boundary_ok = tokenize(&format!("{val};")).is_ok_and(|toks| {
                    toks.len() == val_tokens.len() + 1
                        && matches!(toks.last().map(|t| &t.token), Some(CssToken::Semicolon))
                });
                if !prop_boundary_ok
                    || !val_boundary_ok
                    || has_unbalanced_or_top_level_semi(&val_tokens)
                {
                    return Err(CapabilityError::new(
                        target,
                        CapabilityStatus::Unsupported {
                            reason: "`@property` descriptor must be a single balanced declaration without top-level `;` or unclosed tokens",
                            suggestion: "declare each `@property` descriptor as a clean single declaration",
                        },
                    ));
                }
                body.push_str(prop_trimmed);
                body.push_str(": ");
                body.push_str(val);
                body.push_str("; ");
            }
            _ => {
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: "`@property` rule may only contain descriptor declarations",
                        suggestion: "declare `syntax`, `inherits`, and optional `initial-value` inside `@property`",
                    },
                ));
            }
        }
    }
    let css = format!("@property {params_trimmed}  {{ {body}}}");
    matrix.check_stylesheet_css(&css)
}

/// 在 `CURRENT` 下严格校验 `AstNode::AtRoot` 子节点：仅允许提升 `@property` 规则与非空嵌套 `AtRoot`，
/// 对 `@keyframes` 保留 `S06` 延后诊断，拒绝其余会在下沉阶段被丢弃的规则/声明/条件块。
pub(crate) fn check_at_root_nodes_capability(
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if nodes.is_empty() {
        return Err(CapabilityError::new(
            "@root",
            CapabilityStatus::Unsupported {
                reason: "`AstNode::AtRoot` must contain at least one `@property` rule under `CapabilityMatrix::CURRENT`",
                suggestion: "remove empty `AstNode::AtRoot` containers or emit `@property` rules inside them",
            },
        ));
    }
    for child in nodes {
        match child {
            AstNode::AtRule {
                name,
                params,
                nodes,
            } if name.eq_ignore_ascii_case("@property") => {
                check_at_property_ast_node(name, params, nodes, matrix)?;
            }
            AstNode::AtRule { name, .. } if name.eq_ignore_ascii_case("@keyframes") => {
                return Err(CapabilityError::new(
                    "@keyframes",
                    CapabilityStatus::Deferred {
                        step: "S06",
                        reason: "`@keyframes` animations land in step S06",
                        suggestion: Some(
                            "use `animate-none`, `animate-spin`, or `animate-pulse` in S01",
                        ),
                    },
                ));
            }
            AstNode::AtRoot { nodes: inner } => {
                check_at_root_nodes_capability(inner, matrix)?;
            }
            _ => {
                return Err(CapabilityError::new(
                    "@root",
                    CapabilityStatus::Unsupported {
                        reason: "`AstNode::AtRoot` only supports hoisted `@property` rules under `CapabilityMatrix::CURRENT`",
                        suggestion: "place style rules, declarations, and conditional at-rules outside `AstNode::AtRoot`",
                    },
                ));
            }
        }
    }
    Ok(())
}

/// 在 `CURRENT` 下严格校验下沉规则的全部外层 at-rule，拒绝静默裁剪、空 `@media` 省略、非法前奏与超深嵌套。
pub(crate) fn validate_lowered_at_rules_for_current(
    at_rules: &[(String, String)],
    current: CapabilityMatrix,
) -> Result<Vec<(String, String)>, LowerError> {
    if at_rules.len() > zenui_css::parser::MAX_BLOCK_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "CSS at-rule nesting exceeds maximum depth ({})",
            zenui_css::parser::MAX_BLOCK_DEPTH
        ))
        .into());
    }
    for (raw_name, raw_params) in at_rules {
        let Some((lower, trimmed)) = parse_at_rule_header(raw_name, raw_params) else {
            return Err(CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS at-rule emitted by Tailwind candidate",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            )
            .into());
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
            )
            .into());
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
    match normalize_or_prune_at_rules(at_rules.to_vec())? {
        NormalizedAtRules::Live(live) if live.len() == at_rules.len() => Ok(live),
        NormalizedAtRules::Live(_) | NormalizedAtRules::Pruned(_) => Err(CapabilityError::new(
            "@rule",
            CapabilityStatus::Unsupported {
                reason: "malformed or pruned CSS at-rule is not allowed under `CapabilityMatrix::CURRENT`",
                suggestion: "use supported `@media`, `@container`, or `@supports` variants",
            },
        )
        .into()),
    }
}

/// 将下沉阶段错误统一映射为面向 `check_capability` / `compile_checked` 的 [`CapabilityError`]。
pub(crate) fn map_lower_err_to_capability(raw: &str, err: LowerError) -> CapabilityError {
    match err {
        LowerError::Capability(cap) => cap,
        LowerError::Parse(_) => CapabilityError::new(
            raw,
            CapabilityStatus::Unsupported {
                reason: "lowered candidate exceeds selector, at-rule nesting, or branch resource budget",
                suggestion: "simplify chained or recursive variants",
            },
        ),
    }
}

/// 构造自定义工具 AST 超过深度/节点预算时的闭默认 [`CapabilityError`]。
pub(crate) fn over_budget_ast_capability_error(raw: &str) -> CapabilityError {
    CapabilityError::new(
        raw,
        CapabilityStatus::Unsupported {
            reason: "custom utility exceeds AST depth or node resource budget",
            suggestion: "simplify the custom utility AST within ZenUI's depth and node limits",
        },
    )
}

/// `compile_candidates_checked` 批级资源预算追踪器（规则总数、`@layer` 声明总数与 `@property` 总数）。
#[derive(Default)]
pub(crate) struct BatchBudgetTracker {
    confirmed_live_rules: usize,
    unverified_rules: Vec<Vec<(String, String, bool)>>,
    layer_decls: usize,
    unconditional_layers: HashSet<String>,
    registered_props: HashSet<String>,
}

impl BatchBudgetTracker {
    pub(crate) fn record_confirmed_rule(&mut self) -> Result<(), SheetParseError> {
        self.confirmed_live_rules = self.confirmed_live_rules.saturating_add(1);
        if self.confirmed_live_rules > MAX_LOWERED_RULES_TOTAL {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum rule count ({MAX_LOWERED_RULES_TOTAL})"
            )));
        }
        Ok(())
    }

    pub(crate) fn record_flat_current_emissions(
        &mut self,
        emissions: &[CompiledEmission],
    ) -> Result<(), SheetParseError> {
        for emission in emissions {
            let has_live_decl = emission.nodes.iter().any(|n| {
                matches!(
                    n,
                    AstNode::Declaration {
                        property,
                        value: Some(_),
                        ..
                    } if property != "--tw-sort"
                )
            });
            if has_live_decl {
                self.record_confirmed_rule()?;
            }
        }
        Ok(())
    }

    pub(crate) fn record_flat_full_cascade_emissions(
        &mut self,
        emissions: &[CompiledEmission],
    ) -> Result<(), SheetParseError> {
        for emission in emissions {
            let decls: Vec<(String, String, bool)> = emission
                .nodes
                .iter()
                .filter_map(|n| match n {
                    AstNode::Declaration {
                        property,
                        value: Some(val),
                        important,
                    } if property != "--tw-sort" => {
                        Some((property.clone(), val.clone(), *important))
                    }
                    _ => None,
                })
                .collect();
            if !decls.is_empty() {
                self.record_full_cascade_rule(decls)?;
            }
        }
        Ok(())
    }

    fn record_full_cascade_rule(
        &mut self,
        decls: Vec<(String, String, bool)>,
    ) -> Result<(), SheetParseError> {
        self.unverified_rules.push(decls);
        if self
            .confirmed_live_rules
            .saturating_add(self.unverified_rules.len())
            > MAX_LOWERED_RULES_TOTAL
        {
            self.flush_unverified_full_cascade_rules()?;
        }
        Ok(())
    }

    fn flush_unverified_full_cascade_rules(&mut self) -> Result<(), SheetParseError> {
        let pending = std::mem::take(&mut self.unverified_rules);
        for decls in pending {
            if rule_has_surviving_full_cascade_decl(&decls)? {
                self.record_confirmed_rule()?;
            }
        }
        Ok(())
    }

    fn record_layer_decl(
        &mut self,
        qualified: &str,
        is_anonymous: bool,
        has_doc_conds: bool,
    ) -> Result<(), SheetParseError> {
        let counts = if is_anonymous {
            true
        } else if !has_doc_conds {
            self.unconditional_layers.insert(qualified.to_owned())
        } else {
            !self.unconditional_layers.contains(qualified)
        };
        if counts {
            self.layer_decls = self.layer_decls.saturating_add(1);
            if self.layer_decls > MAX_PARSED_RULES_PER_SHEET {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({MAX_PARSED_RULES_PER_SHEET})"
                )));
            }
        }
        Ok(())
    }

    fn record_registered_property(&mut self, name: &str) -> Result<(), SheetParseError> {
        self.registered_props.insert(name.to_owned());
        if self.registered_props.len() > MAX_PARSED_RULES_PER_SHEET {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum `@property` count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        Ok(())
    }
}

fn rule_has_surviving_full_cascade_decl(
    decls: &[(String, String, bool)],
) -> Result<bool, SheetParseError> {
    for (prop, val, important) in decls {
        let Some(parsed) = parse_single_lowered_declaration(prop, val, *important)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?
        else {
            continue;
        };
        if CapabilityMatrix::FULL_CASCADE
            .check_declaration_css(&escape_css_ident(&parsed.property), &parsed.raw_value)
            .is_ok()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Debug)]
pub(crate) struct FlattenedCssRule {
    pub(crate) selector: String,
    pub(crate) selector_pattern: String,
    pub(crate) at_rules: Vec<(String, String)>,
    pub(crate) decls: Vec<(String, String, bool)>,
}

pub(crate) enum LoweredEmissionItem {
    Rule(FlattenedCssRule),
    EmptyBranch {
        selector: String,
        at_rules: Vec<(String, String)>,
    },
    PrunedLayers(Vec<(String, String)>),
    DeadSelector {
        selector: String,
    },
}

pub(crate) enum CandidateLoweringOutcome {
    Rejected,
    Emitted(Vec<LoweredEmissionItem>),
}

/// 在 `CURRENT` 下校验单候选下沉产出的全部规则、空分支与死选择器标记（单一真值源）。
pub(crate) fn validate_lowered_items_for_current(
    raw_candidate: &str,
    pending_props: &[HoistedProperty],
    outcome: &CandidateLoweringOutcome,
    current: CapabilityMatrix,
    mut batch: Option<&mut BatchBudgetTracker>,
) -> Result<(), LowerError> {
    let CandidateLoweringOutcome::Emitted(items) = outcome else {
        return Err(dead_selector_capability_error(raw_candidate).into());
    };
    if let Some(tracker) = batch.as_deref_mut() {
        for (prop_name, _) in pending_props {
            if let Ok(decoded) = decode_single_property_ident(trim_css_ascii_ws(prop_name)) {
                tracker.record_registered_property(&decoded)?;
            }
        }
    }
    for item in items {
        match item {
            LoweredEmissionItem::DeadSelector { selector } => {
                let target = if selector.is_empty() {
                    raw_candidate
                } else {
                    selector.as_str()
                };
                return Err(dead_selector_capability_error(target).into());
            }
            LoweredEmissionItem::PrunedLayers(at_rules) => {
                if has_layer_at_rule(at_rules) {
                    return Err(CapabilityError::new(
                        "@layer",
                        CapabilityStatus::Unsupported {
                            reason: "`@layer` cascade layers require the full cascade profile",
                            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
                        },
                    )
                    .into());
                }
            }
            LoweredEmissionItem::Rule(FlattenedCssRule {
                selector,
                at_rules,
                decls,
                ..
            }) => {
                current.check_lowered_selector_css(selector)?;
                let _ = validate_lowered_at_rules_for_current(at_rules, current)?;
                if !decls.is_empty()
                    && let Some(tracker) = batch.as_deref_mut()
                {
                    tracker.record_confirmed_rule()?;
                }
            }
            LoweredEmissionItem::EmptyBranch { selector, at_rules } => {
                current.check_lowered_selector_css(selector)?;
                let _ = validate_lowered_at_rules_for_current(at_rules, current)?;
            }
        }
    }
    Ok(())
}

fn check_outer_layer_name_budgets(
    at_rules: &[(String, String)],
    mut batch: Option<&mut BatchBudgetTracker>,
) -> Result<(), SheetParseError> {
    if at_rules.len() > MAX_BLOCK_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
        )));
    }
    let mut layer_path: Option<String> = None;
    let mut layer_budget = 0usize;
    let mut has_doc_conds = false;
    for (raw_name, raw_params) in at_rules {
        let lower = raw_name.trim_ascii().to_ascii_lowercase();
        if matches!(lower.as_str(), "@media" | "@supports") {
            has_doc_conds = true;
            continue;
        }
        if lower != "@layer" {
            continue;
        }
        let trimmed = trim_css_ascii_ws(raw_params);
        let (seg, seg_budget, is_anon) = match parse_single_layer_name(trimmed) {
            Ok(Some(name)) => {
                let len = name.len();
                (name, len, false)
            }
            Ok(None) => ("(anonymous)".to_owned(), ANON_LAYER_BUDGET_BYTES, true),
            Err(err) if is_hard_resource_limit_error(&err) => {
                return Err(SheetParseError::Parse(err.to_string()));
            }
            Err(_) => break,
        };
        let next_budget = if layer_path.is_some() {
            layer_budget.saturating_add(1).saturating_add(seg_budget)
        } else {
            seg_budget
        };
        if next_budget > MAX_LAYER_NAME_BYTES {
            return Err(SheetParseError::Parse(format!(
                "`@layer` qualified name exceeds maximum byte length ({MAX_LAYER_NAME_BYTES})"
            )));
        }
        let qualified = match &layer_path {
            Some(parent) => format!("{parent}.{seg}"),
            None => seg,
        };
        if let Some(tracker) = batch.as_deref_mut() {
            tracker.record_layer_decl(&qualified, is_anon, has_doc_conds)?;
        }
        layer_path = Some(qualified);
        layer_budget = next_budget;
    }
    Ok(())
}

/// 在 `FULL_CASCADE` 档位下零副作用校验单候选下沉的确定性资源预算（与 `lower_candidates` 严格同源）。
pub(crate) fn validate_lowered_items_for_full_cascade(
    pending_props: &[HoistedProperty],
    outcome: &CandidateLoweringOutcome,
    mut batch: Option<&mut BatchBudgetTracker>,
) -> Result<(), LowerError> {
    let CandidateLoweringOutcome::Emitted(items) = outcome else {
        return Ok(());
    };
    for (prop_name, descriptors) in pending_props {
        let parsed = parse_property_descriptors_full_cascade(prop_name, descriptors)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        if let Some(rule) = parsed {
            if rule.name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                    InternCapacityError,
                ))
                .into());
            }
            if rule
                .initial_value
                .as_deref()
                .is_some_and(|v| v.len() > MAX_INTERNED_VALUE_BYTES)
            {
                return Err(SheetParseError::Intern(DeclInternError::ValueCapacity).into());
            }
            if let Some(tracker) = batch.as_deref_mut()
                && rule
                    .syntax
                    .as_deref()
                    .and_then(PropertySyntax::parse)
                    .is_some()
            {
                tracker.record_registered_property(&rule.name)?;
            }
        }
    }
    for item in items {
        match item {
            LoweredEmissionItem::DeadSelector { .. } => {}
            LoweredEmissionItem::EmptyBranch { at_rules, .. }
            | LoweredEmissionItem::PrunedLayers(at_rules) => {
                if at_rules.len() > MAX_BLOCK_DEPTH {
                    return Err(SheetParseError::Parse(format!(
                        "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
                    ))
                    .into());
                }
                let prefix = match normalize_or_prune_at_rules(at_rules.clone())? {
                    NormalizedAtRules::Live(v) | NormalizedAtRules::Pruned(v) => v,
                };
                check_outer_layer_name_budgets(&prefix, batch.as_deref_mut())?;
            }
            LoweredEmissionItem::Rule(rule) => {
                if rule.at_rules.len() > MAX_BLOCK_DEPTH {
                    return Err(SheetParseError::Parse(format!(
                        "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
                    ))
                    .into());
                }
                if rule.decls.is_empty() || prune_dead_selector_branches(&rule.selector)?.is_none()
                {
                    let prefix = match normalize_or_prune_at_rules(rule.at_rules.clone())? {
                        NormalizedAtRules::Live(v) | NormalizedAtRules::Pruned(v) => v,
                    };
                    check_outer_layer_name_budgets(&prefix, batch.as_deref_mut())?;
                    continue;
                }
                let live_at_rules = match normalize_or_prune_at_rules(rule.at_rules.clone())? {
                    NormalizedAtRules::Live(v) => v,
                    NormalizedAtRules::Pruned(prefix) => {
                        check_outer_layer_name_budgets(&prefix, batch.as_deref_mut())?;
                        continue;
                    }
                };
                check_outer_layer_name_budgets(&live_at_rules, batch.as_deref_mut())?;
                let mut any_parsed_decl = false;
                for (prop, val, important) in &rule.decls {
                    let parsed = parse_single_lowered_declaration(prop, val, *important)
                        .map_err(|e| SheetParseError::Parse(e.to_string()))?;
                    let Some(decl) = parsed else {
                        continue;
                    };
                    any_parsed_decl = true;
                    if decl.property.len() <= MAX_INTERNED_NAME_BYTES && decl.raw_value.len() <= 512
                    {
                        continue;
                    }
                    let probe = format!(
                        "* {{ {}: {}; }}",
                        escape_css_ident(&decl.property),
                        decl.raw_value
                    );
                    if CapabilityMatrix::FULL_CASCADE
                        .check_stylesheet_css(&probe)
                        .is_err()
                    {
                        let intern_err = if decl.property.len() > MAX_INTERNED_NAME_BYTES {
                            DeclInternError::PropertyCapacity(InternCapacityError)
                        } else {
                            DeclInternError::ValueCapacity
                        };
                        return Err(SheetParseError::Intern(intern_err).into());
                    }
                }
                if any_parsed_decl && let Some(tracker) = batch.as_deref_mut() {
                    tracker.record_full_cascade_rule(rule.decls.clone())?;
                }
            }
        }
    }
    Ok(())
}
