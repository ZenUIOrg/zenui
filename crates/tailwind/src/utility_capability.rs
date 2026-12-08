//! Tailwind 候选变体链与 AST 节点的能力矩阵校验与 `@supports` 静态裁剪。

use zenui_css::at_rule::{parse_container_query, parse_media_query_list, parse_supports_condition};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::parser::{ParsedDeclaration, RuleCondition, parse_inline_style};
use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass, PseudoElement,
    SelectorList, SelectorProfile, SimpleSelector, ZENUI_ELEMENTS, parse_selector_list,
};
use zenui_css::value::parse_value;
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus,
};

use crate::candidate::{CandidateValue, UtilityCandidate, parse_candidate_value};
use crate::order::{
    AstNode, Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind,
};

#[derive(Clone, Copy, Default)]
pub(crate) struct VariantCtx {
    pub(crate) in_has: bool,
    pub(crate) in_not: bool,
    pub(crate) in_selector_compound: bool,
}

/// 判断文本经 CSS 词法化后是否以 `@keyword` 开头（正确处理前导注释与 CSS 转义）。
fn starts_with_at_keyword(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.starts_with('@') {
        return true;
    }
    tokenize(trimmed).is_ok_and(|tokens| {
        matches!(
            tokens
                .iter()
                .find(|t| !matches!(t.token, CssToken::Whitespace))
                .map(|t| &t.token),
            Some(CssToken::AtKeyword(_))
        )
    })
}

/// 按 CSS 词法流提取单条 `@keyword ...` 前奏并拒绝 `{`/`}`/`;` 注入。
///
/// 词法化自动剥离注释并解码 CSS 转义，使 `[@supports/*x*/(...)]`、`[@sup\70_orts(...)]`
/// 与普通 `[@supports(...)]` 走完全一致的识别与校验路径。
fn extract_at_rule_prelude<'a>(
    raw: &'a str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
) -> Result<(String, &'a str), CapabilityError> {
    let tokens = tokenize(raw).map_err(|_| {
        CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
    })?;
    if has_forbidden_prelude_tokens(&tokens) {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "at-rule prelude must not contain `{`, `}`, or `;`",
                suggestion,
            },
        ));
    }
    let Some(first) = tokens
        .iter()
        .find(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    };
    let CssToken::AtKeyword(kw) = &first.token else {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    };
    let params = raw[first.span.offset + first.span.len..].trim();
    Ok((kw.to_ascii_lowercase(), params))
}

fn is_static_at_rule_variant_name(root: &str, registry: Option<&VariantRegistry>) -> bool {
    if matches!(
        root,
        "motion-safe"
            | "motion-reduce"
            | "contrast-more"
            | "contrast-less"
            | "portrait"
            | "landscape"
            | "dark"
            | "starting"
            | "print"
            | "forced-colors"
            | "inverted-colors"
            | "pointer-none"
            | "pointer-coarse"
            | "pointer-fine"
            | "any-pointer-none"
            | "any-pointer-coarse"
            | "any-pointer-fine"
            | "noscript"
            | "scripting"
    ) {
        return true;
    }
    match registry {
        Some(reg) => reg.breakpoint_value(root).is_some(),
        None => matches!(root, "sm" | "md" | "lg" | "xl" | "2xl"),
    }
}

/// 判断变体或其嵌套内层是否为 at-rule 条件（`@media`/`@container`/`@supports`/`@starting-style`、
/// 断点或媒体静态变体），用于阻止 `group-*`/`peer-*`/`has-*`/`in-*` 包裹非选择器条件。
pub(crate) fn variant_wraps_at_rule(v: &Variant, registry: Option<&VariantRegistry>) -> bool {
    match v {
        Variant::Functional { root, .. } => {
            matches!(
                root.as_str(),
                "supports" | "min" | "max" | "@" | "@min" | "@max"
            )
        }
        Variant::Arbitrary { selector, .. } => starts_with_at_keyword(selector),
        Variant::Static { root } => is_static_at_rule_variant_name(root, registry),
        Variant::Compound { variant, .. } => variant_wraps_at_rule(variant, registry),
    }
}

fn format_supports_variant_condition(val: &VariantValue) -> Option<String> {
    let trimmed = val.value.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(if val.kind == VariantValueKind::Named {
        format!("({trimmed}: var(--tw))")
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.starts_with('(')
            || lower.starts_with("not ")
            || lower.starts_with("not(")
            || lower.starts_with("selector(")
        {
            trimmed.to_owned()
        } else if trimmed.contains(':') {
            format!("({trimmed})")
        } else {
            format!("({trimmed}: var(--tw))")
        }
    })
}

/// 统一校验并静态求值变体链上的 `@supports` 条件。
///
/// - 返回 `Ok(None)`：非 `@supports` 变体；
/// - 返回 `Ok(Some(active))`：合法 `@supports` 变体（已在 `not-*` 外层正确取反）；
/// - 返回 `Err(_)`：语法非法或被 `group`/`peer`/`has`/`in` 包裹的非法 `@supports` 变体。
pub(crate) fn eval_variant_supports(
    variant: &Variant,
    matrix: CapabilityMatrix,
) -> Result<Option<bool>, CapabilityError> {
    match variant {
        Variant::Functional { root, value, .. } if root == "supports" => {
            let Some(val) = value else {
                return Err(CapabilityError::new(
                    "supports:",
                    CapabilityStatus::Unsupported {
                        reason: "functional variant requires a value",
                        suggestion: "provide a CSS declaration or `@supports` query such as `supports-[display:flex]`",
                    },
                ));
            };
            let label = match val.kind {
                VariantValueKind::Named => format!("supports-{}", val.value),
                VariantValueKind::Arbitrary => format!("supports-[{}]", val.value),
            };
            let Some(cond_str) = format_supports_variant_condition(val) else {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "empty `@supports` condition",
                        suggestion: "provide a CSS declaration or `@supports` query such as `supports-[display:flex]`",
                    },
                ));
            };
            let cond_tokens = tokenize(&cond_str).map_err(|_| {
                CapabilityError::new(
                    label.clone(),
                    CapabilityStatus::Unsupported {
                        reason: "invalid `@supports` condition in `supports-*` variant",
                        suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                    },
                )
            })?;
            if has_forbidden_prelude_tokens(&cond_tokens) {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "`supports-*` condition must not contain `{`, `}`, or `;`",
                        suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                    },
                ));
            }
            let cond =
                parse_supports_condition(&cond_str, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported {
                            reason: "invalid `@supports` condition in `supports-*` variant",
                            suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                        },
                    )
                })?;
            Ok(Some(matrix.evaluate_supports(&cond)))
        }
        Variant::Arbitrary { selector, .. } => {
            let trimmed = selector.trim();
            if !starts_with_at_keyword(trimmed) {
                return Ok(None);
            }
            let label = format!("[{selector}]");
            let (kw, params) = extract_at_rule_prelude(
                trimmed,
                &label,
                "invalid at-rule condition in arbitrary variant",
                "provide a valid `@media`, `@container`, or `@supports` query",
            )?;
            if kw != "supports" {
                return Ok(None);
            }
            let cond =
                parse_supports_condition(params, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported {
                            reason: "invalid `@supports` condition in arbitrary variant",
                            suggestion: "provide a valid `@supports (...)` query",
                        },
                    )
                })?;
            Ok(Some(matrix.evaluate_supports(&cond)))
        }
        Variant::Compound { root, variant, .. } => {
            let Some(inner) = eval_variant_supports(variant, matrix)? else {
                return Ok(None);
            };
            if root == "not" {
                Ok(Some(!inner))
            } else {
                Err(CapabilityError::new(
                    format!("{root}-supports"),
                    CapabilityStatus::Unsupported {
                        reason: "selector compound variants (`group`, `peer`, `has`, `in`) cannot wrap `@supports` queries",
                        suggestion: "write `supports-[…]:group-hover:…` or `not-supports-[…]:…` instead",
                    },
                ))
            }
        }
        _ => Ok(None),
    }
}

pub(crate) fn variant_supports_active(variant: &Variant, matrix: CapabilityMatrix) -> bool {
    eval_variant_supports(variant, matrix).is_ok_and(|opt| opt.unwrap_or(true))
}

pub(crate) fn prune_inactive_supports_ast(nodes: &mut Vec<AstNode>, matrix: CapabilityMatrix) {
    nodes.retain_mut(|node| match node {
        AstNode::AtRule {
            name,
            params,
            nodes: children,
        } => {
            if name.eq_ignore_ascii_case("@supports") {
                let active = parse_supports_condition(params.trim(), SelectorProfile::Restricted)
                    .is_ok_and(|cond| matrix.evaluate_supports(&cond));
                if !active {
                    return false;
                }
            }
            prune_inactive_supports_ast(children, matrix);
            true
        }
        AstNode::Rule {
            nodes: children, ..
        }
        | AstNode::AtRoot { nodes: children } => {
            prune_inactive_supports_ast(children, matrix);
            true
        }
        AstNode::Declaration { .. } => true,
    });
}

pub(crate) fn check_variant_capability_ctx(
    variant: &Variant,
    matrix: CapabilityMatrix,
    ctx: VariantCtx,
) -> Result<(), CapabilityError> {
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Ok(());
    }
    match variant {
        Variant::Static { root } => match root.as_str() {
            "*" | "**" if ctx.in_has || ctx.in_not => Err(CapabilityError::new(
                format!("{root}:"),
                CapabilityStatus::Unsupported {
                    reason: "child/descendant `*`/`**` combinator variants are not allowed inside `has-*` or `not-*` in ZenUI",
                    suggestion: "move `*:` / `**:` outside `has-*` or `not-*`",
                },
            )),
            "before" => check_pe(matrix, &PseudoElement::Before, "::before"),
            "after" => check_pe(matrix, &PseudoElement::After, "::after"),
            "placeholder" => check_pe(matrix, &PseudoElement::Placeholder, "::placeholder"),
            "selection" => check_pe(matrix, &PseudoElement::Selection, "::selection"),
            "first-letter" | "first-line" | "marker" | "file" | "backdrop" | "details-content" => {
                check_pe(
                    matrix,
                    &PseudoElement::Other(root.clone()),
                    &format!("::{root}"),
                )
            }
            "visited" | "target" | "autofill" | "link" | "any-link" => Err(CapabilityError::new(
                format!("{root}:"),
                CapabilityStatus::Unsupported {
                    reason: "browser navigation/autofill variants do not apply in ZenUI",
                    suggestion: "use `data-*` attributes or supported state variants",
                },
            )),
            "starting" => Err(CapabilityError::new(
                "starting:",
                CapabilityStatus::Deferred {
                    step: "S06",
                    reason: "`@starting-style` entry transitions land in step S06",
                    suggestion: None,
                },
            )),
            "inverted-colors" | "noscript" | "scripting" => Err(CapabilityError::new(
                format!("{root}:"),
                CapabilityStatus::Unsupported {
                    reason: "unsupported `@media` feature in ZenUI",
                    suggestion: "use supported media variants such as `dark:`, `motion-reduce:`, `contrast-more:`, or breakpoints",
                },
            )),
            _ => Ok(()),
        },
        Variant::Compound { root, variant, .. } => {
            if matches!(root.as_str(), "group" | "peer" | "has" | "in")
                && variant_wraps_at_rule(variant, None)
            {
                return Err(CapabilityError::new(
                    format!("{root}-*"),
                    CapabilityStatus::Unsupported {
                        reason: "selector compound variants (`group`, `peer`, `has`, `in`) cannot wrap at-rule variants (`@media`, `@container`, `@supports`, breakpoints, `dark`, etc.)",
                        suggestion: "place at-rule variants outside `group-*`/`peer-*`/`has-*`/`in-*` (e.g. `md:group-hover:…`)",
                    },
                ));
            }
            if root == "has" && ctx.in_has {
                return Err(CapabilityError::new(
                    "has-has-*",
                    CapabilityStatus::Unsupported {
                        reason: "nested `:has()` variants are not supported in CSS or ZenUI",
                        suggestion: "flatten the `:has()` condition onto a single ancestor",
                    },
                ));
            }
            if matches!(root.as_str(), "group" | "peer" | "in") && (ctx.in_has || ctx.in_not) {
                return Err(CapabilityError::new(
                    format!("{root}-*"),
                    CapabilityStatus::Unsupported {
                        reason: "combinator variants (`group-*`/`peer-*`/`in-*`) cannot appear inside `has-*` or `not-*` in ZenUI's restricted selector profile",
                        suggestion: "place `group-*`/`peer-*`/`in-*` outside `has-*` or `not-*`",
                    },
                ));
            }
            if root == "has"
                && let Variant::Arbitrary { selector, .. } = variant.as_ref()
            {
                return check_single_pseudo_selector(
                    &format!(":has({selector})"),
                    &format!("has-[{selector}]"),
                    "arbitrary `:has()` variant uses an unsupported selector or combinator in ZenUI",
                    "use supported state pseudo-classes, ZenUI element names, or child/next-sibling combinators",
                    matrix,
                    false,
                );
            }
            if root == "not"
                && let Variant::Arbitrary { selector, .. } = variant.as_ref()
            {
                if starts_with_at_keyword(selector) {
                    if ctx.in_selector_compound {
                        return Err(CapabilityError::new(
                            format!("not-[{selector}]"),
                            CapabilityStatus::Unsupported {
                                reason: "at-rule variants cannot appear inside selector compound variants (`group`, `peer`, `has`, `in`)",
                                suggestion: "place at-rule variants outside `group-*`/`peer-*`/`has-*`/`in-*`",
                            },
                        ));
                    }
                    return check_arbitrary_variant(selector, matrix, ctx.in_has);
                }
                return check_single_pseudo_selector(
                    &format!(":not({selector})"),
                    &format!("not-[{selector}]"),
                    "arbitrary `:not()` variant uses an unsupported selector or combinator in ZenUI",
                    "use compound selectors without combinators inside `not-[…]`",
                    matrix,
                    ctx.in_has,
                );
            }
            let next_ctx = VariantCtx {
                in_has: ctx.in_has || root == "has",
                in_not: ctx.in_not || root == "not",
                in_selector_compound: ctx.in_selector_compound
                    || matches!(root.as_str(), "group" | "peer" | "has" | "in"),
            };
            check_variant_capability_ctx(variant, matrix, next_ctx)
        }
        Variant::Arbitrary { selector, .. } => {
            check_arbitrary_variant(selector, matrix, ctx.in_has)
        }
        Variant::Functional {
            root,
            value,
            modifier,
        } => check_functional_variant(root, value.as_ref(), modifier.as_ref(), matrix),
    }
}

fn check_single_pseudo_selector(
    wrapped: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
    in_has: bool,
) -> Result<(), CapabilityError> {
    let list = parse_selector_list(wrapped, SelectorProfile::Restricted).map_err(|_| {
        CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
    })?;
    let single_pseudo = list.selectors.len() == 1
        && list.selectors[0].tail.is_empty()
        && list.selectors[0].head.element.is_none()
        && list.selectors[0].head.pseudo_element.is_none()
        && list.selectors[0].head.simples.len() == 1
        && matches!(
            list.selectors[0].head.simples[0],
            SimpleSelector::PseudoClass(_)
        );
    if !single_pseudo {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    }
    matrix.check_selector_list(&list)?;
    if in_has {
        check_restricted_selector_list(&list, label, true)?;
    }
    Ok(())
}

fn has_forbidden_prelude_tokens(tokens: &[SpannedToken]) -> bool {
    tokens.iter().any(|t| {
        matches!(
            t.token,
            CssToken::LeftBrace | CssToken::RightBrace | CssToken::Semicolon
        )
    })
}

/// 直接按词法流校验单条 at-rule 前奏，拒绝 `{`/`}`/`;` 注入，不经字符串拼接合成样式表。
fn check_single_at_rule_prelude(
    raw: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let (kw, params) = extract_at_rule_prelude(raw, label, reason, suggestion)?;
    match kw.as_str() {
        "starting-style" => {
            if !params.is_empty() {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "`@starting-style` does not accept a prelude",
                        suggestion: "write `[@starting-style]` without trailing tokens",
                    },
                ));
            }
            Err(CapabilityError::new(
                label,
                CapabilityStatus::Deferred {
                    step: "S06",
                    reason: "`@starting-style` entry transitions land in step S06",
                    suggestion: None,
                },
            ))
        }
        "media" => {
            let list =
                parse_media_query_list(params, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                })?;
            matrix.check_rule_condition(&RuleCondition::Media(list))
        }
        "container" => {
            let cq = parse_container_query(params, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
            })?;
            matrix.check_rule_condition(&RuleCondition::Container(cq))
        }
        "supports" => {
            let _ =
                parse_supports_condition(params, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                })?;
            Ok(())
        }
        _ => Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        )),
    }
}

fn check_single_length_condition(
    raw: &str,
    at_keyword: &str,
    op: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    // 先直接词法与单值解析，彻底阻止 `{` / `}` / `;` / `)` / `,` / `and (...)` 注入。
    let raw_tokens = tokenize(raw).map_err(|_| {
        CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
    })?;
    if has_forbidden_prelude_tokens(&raw_tokens) {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    }
    let parsed_val = parse_value(raw).map_err(|_| {
        CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
    })?;
    if matches!(
        parsed_val,
        zenui_css::value::CssValue::Empty | zenui_css::value::CssValue::List { .. }
    ) {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    }
    let expr = format!("(width {op} {raw})");
    let cond = match at_keyword {
        "@media" => {
            let mq = parse_media_query_list(&expr, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
            })?;
            if mq.queries.len() != 1 || mq.queries[0].features.len() != 1 {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported { reason, suggestion },
                ));
            }
            RuleCondition::Media(mq)
        }
        "@container" => {
            let cq = parse_container_query(&expr, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
            })?;
            if cq.name.is_some() || cq.features.len() != 1 {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported { reason, suggestion },
                ));
            }
            RuleCondition::Container(cq)
        }
        _ => {
            return Err(CapabilityError::new(
                label,
                CapabilityStatus::Unsupported { reason, suggestion },
            ));
        }
    };
    matrix.check_rule_condition(&cond)
}

fn check_single_container_name(raw: &str, label: &str) -> Result<(), CapabilityError> {
    let tokens = tokenize(raw).map_err(|_| {
        CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "invalid container query name",
                suggestion: "use a single valid CSS identifier after `/` such as `@md/card`",
            },
        )
    })?;
    let non_ws: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    if let [CssToken::Ident(name)] = non_ws.as_slice()
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "and"
                | "or"
                | "not"
                | "none"
                | "default"
                | "initial"
                | "inherit"
                | "unset"
                | "revert"
                | "revert-layer"
        )
    {
        return Ok(());
    }
    Err(CapabilityError::new(
        label,
        CapabilityStatus::Unsupported {
            reason: "invalid container query name",
            suggestion: "use a single valid CSS identifier after `/` such as `@md/card`",
        },
    ))
}

fn check_functional_variant(
    root: &str,
    value: Option<&VariantValue>,
    modifier: Option<&VariantModifier>,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let Some(val) = value else {
        return Err(CapabilityError::new(
            format!("{root}:"),
            CapabilityStatus::Unsupported {
                reason: "functional variant requires a value",
                suggestion: "provide a valid named or arbitrary value",
            },
        ));
    };
    let label = match val.kind {
        VariantValueKind::Named => format!("{root}-{}", val.value),
        VariantValueKind::Arbitrary => format!("{root}-[{}]", val.value),
    };
    match root {
        "nth" | "nth-last" | "nth-of-type" | "nth-last-of-type" => {
            let pseudo = match root {
                "nth" => "nth-child",
                "nth-last" => "nth-last-child",
                "nth-of-type" => "nth-of-type",
                "nth-last-of-type" => "nth-last-of-type",
                _ => unreachable!(),
            };
            check_single_pseudo_selector(
                &format!(":{pseudo}({})", val.value),
                &label,
                "invalid `An+B` syntax in `nth-*` variant",
                "use `odd`, `even`, an integer, or `An+B` syntax such as `nth-[2n+1]`",
                matrix,
                false,
            )
        }
        "min" | "max" => {
            if val.value.trim().is_empty() {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "empty breakpoint value",
                        suggestion: "provide a named breakpoint or CSS length such as `min-[40rem]`",
                    },
                ));
            }
            if val.kind == VariantValueKind::Arbitrary {
                let op = if root == "min" { ">=" } else { "<" };
                check_single_length_condition(
                    &val.value,
                    "@media",
                    op,
                    &label,
                    "invalid breakpoint length in `min-*`/`max-*` variant",
                    "provide a single static CSS length such as `min-[40rem]` or `max-[640px]`",
                    matrix,
                )?;
            }
            Ok(())
        }
        "@" | "@min" | "@max" => {
            if val.value.trim().is_empty() {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "empty container query value",
                        suggestion: "provide a named container size or CSS length such as `@[30rem]`",
                    },
                ));
            }
            if let Some(m) = modifier {
                check_single_container_name(&m.value, &label)?;
            }
            if val.kind == VariantValueKind::Arbitrary {
                let op = if root == "@max" { "<" } else { ">=" };
                check_single_length_condition(
                    &val.value,
                    "@container",
                    op,
                    &label,
                    "invalid container query length",
                    "provide a single static CSS length such as `@[30rem]`",
                    matrix,
                )?;
            }
            Ok(())
        }
        "supports" => {
            let Some(cond_str) = format_supports_variant_condition(val) else {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "empty `@supports` condition",
                        suggestion: "provide a CSS declaration or `@supports` query such as `supports-[display:flex]`",
                    },
                ));
            };
            let cond_tokens = tokenize(&cond_str).map_err(|_| {
                CapabilityError::new(
                    label.clone(),
                    CapabilityStatus::Unsupported {
                        reason: "invalid `@supports` condition in `supports-*` variant",
                        suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                    },
                )
            })?;
            if has_forbidden_prelude_tokens(&cond_tokens) {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "`supports-*` condition must not contain `{`, `}`, or `;`",
                        suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                    },
                ));
            }
            parse_supports_condition(&cond_str, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "invalid `@supports` condition in `supports-*` variant",
                        suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                    },
                )
            })?;
            Ok(())
        }
        "data" | "aria" => {
            let wrapped = format!("[{root}-{}]", val.value);
            let list = parse_selector_list(&wrapped, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(
                    label.clone(),
                    CapabilityStatus::Unsupported {
                        reason: "unsupported attribute selector in `data-*`/`aria-*` variant",
                        suggestion: "use presence `[data-open]` or `=`, `~=`, `^=`, `$=`, `*=` matchers",
                    },
                )
            })?;
            let single_attr = list.selectors.len() == 1
                && list.selectors[0].tail.is_empty()
                && list.selectors[0].head.element.is_none()
                && list.selectors[0].head.pseudo_element.is_none()
                && list.selectors[0].head.simples.len() == 1
                && matches!(
                    list.selectors[0].head.simples[0],
                    SimpleSelector::Attribute(_)
                );
            if !single_attr {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "unsupported attribute selector in `data-*`/`aria-*` variant",
                        suggestion: "provide a single attribute name or `name=value` condition",
                    },
                ));
            }
            matrix.check_selector_list(&list)
        }
        _ => Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "unsupported functional variant in ZenUI",
                suggestion: "use supported state, data/aria, nth, supports, breakpoint, or container variants",
            },
        )),
    }
}

fn check_arbitrary_variant(
    selector: &str,
    matrix: CapabilityMatrix,
    in_has: bool,
) -> Result<(), CapabilityError> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return Err(CapabilityError::new(
            format!("[{selector}]"),
            CapabilityStatus::Unsupported {
                reason: "empty arbitrary variant selector",
                suggestion: "provide a non-empty selector or at-rule condition",
            },
        ));
    }
    if starts_with_at_keyword(trimmed) {
        return check_single_at_rule_prelude(
            trimmed,
            &format!("[{selector}]"),
            "arbitrary at-rule variant is not supported in ZenUI",
            "use supported `@media`, `@container`, or `@supports` queries",
            matrix,
        );
    }

    let list = parse_selector_list(trimmed, SelectorProfile::FullCascade).map_err(|_| {
        CapabilityError::new(
            format!("[{selector}]"),
            CapabilityStatus::Unsupported {
                reason: "arbitrary variant selector is not supported in ZenUI",
                suggestion: "use supported pseudo-classes, ZenUI element names, or data/aria attributes",
            },
        )
    })?;
    matrix.check_selector_list(&list)?;
    check_restricted_selector_list(&list, selector, in_has)
}

fn check_restricted_selector_list(
    list: &SelectorList,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    for sel in &list.selectors {
        check_restricted_complex(sel, raw_label, in_has)?;
    }
    Ok(())
}

fn check_restricted_complex(
    sel: &ComplexSelector,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    check_restricted_compound(&sel.head, raw_label, in_has)?;
    for (_, compound) in &sel.tail {
        check_restricted_compound(compound, raw_label, in_has)?;
    }
    Ok(())
}

fn check_restricted_compound(
    compound: &CompoundSelector,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    if let Some(ElementSelector::Tag(tag)) = &compound.element
        && !ZENUI_ELEMENTS.contains(&tag.as_str())
    {
        return Err(CapabilityError::new(
            format!("[{raw_label}]"),
            CapabilityStatus::Unsupported {
                reason: "arbitrary variant references an HTML tag outside ZenUI's element vocabulary",
                suggestion: "use a ZenUI element (`view`, `text`, `button`, `checkbox`, `text-input`, `icon`, `image`, `overlay`, `form`) or a class/data selector",
            },
        ));
    }
    for simple in &compound.simples {
        if let SimpleSelector::PseudoClass(pc) = simple {
            match pc {
                PseudoClass::Not(items) | PseudoClass::Is(items) | PseudoClass::Where(items) => {
                    for item in items {
                        if !item.tail.is_empty() {
                            return Err(CapabilityError::new(
                                format!("[{raw_label}]"),
                                CapabilityStatus::Unsupported {
                                    reason: "combinators inside `:not()`/`:is()`/`:where()` are not allowed in ZenUI's restricted selector profile",
                                    suggestion: "move combinators outside the functional pseudo-class",
                                },
                            ));
                        }
                        check_restricted_complex(item, raw_label, in_has)?;
                    }
                }
                PseudoClass::Has(rels) => {
                    if in_has {
                        return Err(CapabilityError::new(
                            format!("[{raw_label}]"),
                            CapabilityStatus::Unsupported {
                                reason: "nested `:has()` selectors are not supported",
                                suggestion: "flatten the `:has()` condition onto a single ancestor",
                            },
                        ));
                    }
                    for rel in rels {
                        if matches!(rel.leading, Some(Combinator::SubsequentSibling)) {
                            return Err(CapabilityError::new(
                                format!("[{raw_label}]"),
                                CapabilityStatus::Unsupported {
                                    reason: "general sibling `~` inside `:has()` is not supported",
                                    suggestion: "use descendant, child `>`, or next-sibling `+` inside `:has()`",
                                },
                            ));
                        }
                        if !rel.selector.tail.is_empty() {
                            return Err(CapabilityError::new(
                                format!("[{raw_label}]"),
                                CapabilityStatus::Unsupported {
                                    reason: "`:has()` only accepts a single compound selector, `> compound`, or `+ compound` in ZenUI",
                                    suggestion: "simplify the `:has()` argument to one compound selector",
                                },
                            ));
                        }
                        check_restricted_complex(&rel.selector, raw_label, true)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn check_pe(
    matrix: CapabilityMatrix,
    pe: &PseudoElement,
    label: &str,
) -> Result<(), CapabilityError> {
    let status = matrix.pseudo_element_status(pe);
    if status.is_supported() {
        Ok(())
    } else {
        Err(CapabilityError::new(label, status))
    }
}

pub(crate) fn check_ast_nodes_capability(
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
    forbid_container_type: bool,
) -> Result<(), CapabilityError> {
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Ok(());
    }
    for node in nodes {
        match node {
            AstNode::Declaration {
                property, value, ..
            } => {
                let Some(val) = value else {
                    continue;
                };
                if property == "--tw-sort" {
                    continue;
                }
                if forbid_container_type
                    && (property.eq_ignore_ascii_case("container-type")
                        || property.eq_ignore_ascii_case("container"))
                {
                    return Err(CapabilityError::new(
                        property.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "`container-type` cannot be declared conditionally because container queries require a static containment graph",
                            suggestion: "declare `@container` unconditionally on the element; only `container-name` or descendant styles may vary under variants",
                        },
                    ));
                }
                if check_tailwind_internal_prop(property, val, matrix)? {
                    continue;
                }
                // 先按名称无驻留检查属性准入状态，避免被拒的未知属性污染全局属性驻留表。
                let status = matrix.property_name_status(property);
                if !status.is_supported() {
                    return Err(CapabilityError::new(property.clone(), status));
                }

                let text = format!("{property}: {val}");
                let parsed = parse_inline_style(&text).map_err(|_| {
                    CapabilityError::new(
                        text.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "malformed CSS declaration in utility",
                            suggestion: "check the arbitrary CSS property and value syntax",
                        },
                    )
                })?;
                if parsed.len() != 1
                    || !parsed[0].property.eq_ignore_ascii_case(property)
                    || (!property.starts_with("--")
                        && matches!(parsed[0].value, zenui_css::value::CssValue::Empty))
                {
                    return Err(CapabilityError::new(
                        text,
                        CapabilityStatus::Unsupported {
                            reason: "utility declaration must contain exactly one valid CSS property value",
                            suggestion: "provide a single valid CSS value without embedded `;`",
                        },
                    ));
                }
                matrix.check_declaration(&parsed[0])?;
            }
            AstNode::Rule { selector, nodes } => {
                let list =
                    parse_selector_list(selector, SelectorProfile::FullCascade).map_err(|_| {
                        CapabilityError::new(
                            selector.clone(),
                            CapabilityStatus::Unsupported {
                                reason: "malformed nested rule selector in utility",
                                suggestion: "use a supported utility or selector syntax",
                            },
                        )
                    })?;
                matrix.check_selector_list(&list)?;
                check_restricted_selector_list(&list, selector, false)?;
                check_ast_nodes_capability(nodes, matrix, true)?;
            }
            AstNode::AtRule {
                name,
                params,
                nodes,
            } => {
                let lower = name.to_ascii_lowercase();
                if lower == "@keyframes" {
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
                if lower == "@starting-style" {
                    return Err(CapabilityError::new(
                        "@starting-style",
                        CapabilityStatus::Deferred {
                            step: "S06",
                            reason: "`@starting-style` entry transitions land in step S06",
                            suggestion: None,
                        },
                    ));
                }
                let child_forbid = if lower == "@supports" {
                    let cond = parse_supports_condition(params.trim(), SelectorProfile::Restricted)
                        .map_err(|_| {
                            CapabilityError::new(
                                format!("{name} {params}"),
                                CapabilityStatus::Unsupported {
                                    reason: "unsupported `@supports` condition emitted by utility",
                                    suggestion: "use a valid `@supports` query",
                                },
                            )
                        })?;
                    if !matrix.evaluate_supports(&cond) {
                        continue;
                    }
                    forbid_container_type
                } else if matches!(lower.as_str(), "@media" | "@container") {
                    let prelude = format!("{name} {params}");
                    check_single_at_rule_prelude(
                        &prelude,
                        &prelude,
                        "unsupported at-rule condition emitted by utility",
                        "use supported `@media`, `@container`, or `@supports` queries",
                        matrix,
                    )?;
                    true
                } else if lower == "@property" {
                    forbid_container_type
                } else {
                    return Err(CapabilityError::new(
                        name.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "unsupported at-rule emitted by utility",
                            suggestion: "use supported `@media`, `@container`, `@supports`, or `@property`",
                        },
                    ));
                };
                check_ast_nodes_capability(nodes, matrix, child_forbid)?;
            }
            AstNode::AtRoot { nodes } => {
                for child in nodes {
                    if let AstNode::AtRule { name, .. } = child
                        && name.eq_ignore_ascii_case("@property")
                    {
                        continue;
                    }
                    check_ast_nodes_capability(
                        std::slice::from_ref(child),
                        matrix,
                        forbid_container_type,
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// 校验 Tailwind 内部 `--tw-*` 组合槽，防止非法任意轴值或延后步骤配套工具借自定义属性绕过 S01 门禁。
fn check_tailwind_internal_prop(
    property: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<bool, CapabilityError> {
    match property {
        "--tw-translate-x" | "--tw-translate-y" => {
            check_single_axis_tw_value(property, "translate", val, matrix)?;
            Ok(true)
        }
        "--tw-scale-x" | "--tw-scale-y" | "--tw-scale-z" => {
            check_single_axis_tw_value(property, "scale", val, matrix)?;
            Ok(true)
        }
        "--tw-space-x-reverse" | "--tw-space-y-reverse" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S02",
                reason: "`space-x-*`/`space-y-*` margin spacing utilities land with margins in step S02",
                suggestion: Some("use `gap` on the parent container in S01"),
            },
        )),
        "--tw-skew-x" | "--tw-skew-y" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "skew transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                suggestion: Some("use 2D `translate-*`, `scale-*`, or `rotate-*` in S01"),
            },
        )),
        "--tw-gradient-from"
        | "--tw-gradient-via"
        | "--tw-gradient-to"
        | "--tw-gradient-stops"
        | "--tw-gradient-via-stops"
        | "--tw-gradient-position"
        | "--tw-gradient-from-position"
        | "--tw-gradient-via-position"
        | "--tw-gradient-to-position" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "gradient stops and paint layers land in step S03",
                suggestion: None,
            },
        )),
        "--tw-shadow"
        | "--tw-shadow-color"
        | "--tw-shadow-alpha"
        | "--tw-inset-shadow"
        | "--tw-inset-shadow-color"
        | "--tw-inset-shadow-alpha"
        | "--tw-text-shadow-color"
        | "--tw-text-shadow-alpha" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "Tailwind multi-layer, colored, inset, and text shadow tokens land in step S03",
                suggestion: Some(
                    "use `[box-shadow:0_2px_4px_#000]` for a single outer shadow in S01",
                ),
            },
        )),
        "--tw-ring-inset"
        | "--tw-ring-offset-width"
        | "--tw-ring-offset-color"
        | "--tw-ring-offset-shadow"
        | "--tw-ring-color"
        | "--tw-ring-shadow"
        | "--tw-inset-ring-color"
        | "--tw-inset-ring-shadow" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "ring box-shadow composition lands in step S03",
                suggestion: Some("use `outline-*` or `border-*` in S01"),
            },
        )),
        "--tw-divide-x-reverse" | "--tw-divide-y-reverse" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "per-side divider borders land in step S03",
                suggestion: None,
            },
        )),
        "--tw-scroll-snap-strictness" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "scroll-snap behaviors land in step S06",
                suggestion: None,
            },
        )),
        _ => Ok(false),
    }
}

fn check_single_axis_tw_value(
    tw_prop: &str,
    target_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let parsed = parse_value(val).map_err(|_| {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "malformed value in 2D transform axis utility",
                suggestion: "use a valid single-axis CSS length/percentage or number/percentage",
            },
        )
    })?;
    if matches!(
        parsed,
        zenui_css::value::CssValue::Empty | zenui_css::value::CssValue::List { .. }
    ) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "single-axis 2D transform utility accepts exactly one scalar component",
                suggestion: "provide one length/percentage for `translate-*` or one number/percentage for `scale-*`",
            },
        ));
    }
    let probe = ParsedDeclaration {
        property: target_prop.to_owned(),
        value: parsed,
        raw_value: val.to_owned(),
        important: false,
    };
    matrix.check_declaration(&probe)
}

/// 校验任意值显式数据类型提示（如 `p-[color:var(--x)]`）是否与展开出的标准属性匹配。
pub(crate) fn check_utility_data_type_hints(
    utility: &UtilityCandidate,
    nodes: &[AstNode],
) -> Result<(), CapabilityError> {
    let UtilityCandidate::Utility { stem, .. } = utility else {
        return Ok(());
    };
    let Some(start) = stem.find('[') else {
        return Ok(());
    };
    if !stem.ends_with(']') {
        return Ok(());
    }
    let Some(CandidateValue::Arbitrary {
        data_type: Some(dt),
        ..
    }) = parse_candidate_value(&stem[start..])
    else {
        return Ok(());
    };
    let mut std_props = Vec::new();
    collect_standard_props(nodes, &mut std_props);
    if std_props.is_empty() {
        return Ok(());
    }
    if std_props
        .iter()
        .any(|prop| data_type_matches_property(&dt, prop))
    {
        return Ok(());
    }
    Err(CapabilityError::new(
        format!("{stem} (`{dt}:` hint)"),
        CapabilityStatus::Unsupported {
            reason: "arbitrary value data-type hint does not match the target CSS property",
            suggestion: "use a data-type hint compatible with the target property (e.g. `length:`, `percentage:`, `number:`, `angle:`, `time:`, `color:`) or omit the hint",
        },
    ))
}

fn collect_standard_props<'a>(nodes: &'a [AstNode], out: &mut Vec<&'a str>) {
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(_),
                ..
            } if !property.starts_with("--") => out.push(property.as_str()),
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => collect_standard_props(nodes, out),
            AstNode::Declaration { .. } => {}
        }
    }
}

fn data_type_matches_property(data_type: &str, property: &str) -> bool {
    let dt = data_type.to_ascii_lowercase();
    let prop = property.to_ascii_lowercase();
    match prop.as_str() {
        "padding"
        | "padding-inline"
        | "padding-block"
        | "padding-inline-start"
        | "padding-inline-end"
        | "padding-block-start"
        | "padding-block-end"
        | "padding-top"
        | "padding-right"
        | "padding-bottom"
        | "padding-left"
        | "margin"
        | "margin-inline"
        | "margin-block"
        | "margin-inline-start"
        | "margin-inline-end"
        | "margin-block-start"
        | "margin-block-end"
        | "margin-top"
        | "margin-right"
        | "margin-bottom"
        | "margin-left"
        | "gap"
        | "column-gap"
        | "row-gap"
        | "width"
        | "min-width"
        | "max-width"
        | "height"
        | "min-height"
        | "max-height"
        | "inset"
        | "inset-inline"
        | "inset-block"
        | "inset-inline-start"
        | "inset-inline-end"
        | "inset-block-start"
        | "inset-block-end"
        | "top"
        | "right"
        | "bottom"
        | "left"
        | "border-radius"
        | "font-size"
        | "translate"
        | "flex-basis"
        | "text-indent"
        | "text-decoration-thickness" => matches!(dt.as_str(), "length" | "percentage"),
        "border-width"
        | "border-inline-width"
        | "border-block-width"
        | "border-inline-start-width"
        | "border-inline-end-width"
        | "border-block-start-width"
        | "border-block-end-width"
        | "border-top-width"
        | "border-right-width"
        | "border-bottom-width"
        | "border-left-width"
        | "outline-width" => matches!(dt.as_str(), "length" | "line-width" | "number"),
        "outline-offset" | "letter-spacing" | "text-underline-offset" => dt == "length",
        "line-height" | "stroke-width" | "flex" => {
            matches!(dt.as_str(), "length" | "percentage" | "number")
        }
        "transition-duration" | "transition-delay" => dt == "time",
        "transition-timing-function" => {
            matches!(dt.as_str(), "easing-function" | "timing-function")
        }
        "transition-property" => matches!(dt.as_str(), "custom-ident" | "ident"),
        "rotate" => dt == "angle",
        "opacity" | "scale" => matches!(dt.as_str(), "number" | "percentage"),
        "z-index" | "order" | "grid-column-start" | "grid-column-end" | "grid-row-start"
        | "grid-row-end" | "grid-column" | "grid-row" => {
            matches!(dt.as_str(), "integer" | "number" | "custom-ident")
        }
        "flex-grow" | "flex-shrink" | "font-weight" => matches!(dt.as_str(), "number" | "integer"),
        "aspect-ratio" => matches!(dt.as_str(), "ratio" | "number"),
        "grid-template-columns" | "grid-template-rows" | "grid-auto-columns" | "grid-auto-rows" => {
            matches!(dt.as_str(), "length" | "percentage" | "flex" | "track-list")
        }
        "color"
        | "background-color"
        | "border-color"
        | "outline-color"
        | "caret-color"
        | "accent-color"
        | "fill"
        | "stroke"
        | "text-decoration-color" => dt == "color",
        "background-image" => matches!(dt.as_str(), "image" | "url" | "gradient"),
        "box-shadow" | "text-shadow" => dt == "shadow",
        "object-position" | "background-position" => {
            matches!(dt.as_str(), "position" | "length" | "percentage")
        }
        "font-family" => matches!(dt.as_str(), "family-name" | "generic-name"),
        "container-type" | "container-name" => matches!(dt.as_str(), "ident" | "custom-ident"),
        "content" => matches!(dt.as_str(), "string" | "url" | "image"),
        "animation" => matches!(dt.as_str(), "custom-ident" | "ident" | "time"),
        _ => false,
    }
}
