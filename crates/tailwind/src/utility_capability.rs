//! Tailwind 候选变体链与 AST 节点的能力矩阵校验与 `@supports` 静态裁剪。

use zenui_css::at_rule::{parse_container_query, parse_media_query_list, parse_supports_condition};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SelectorProfile, SimpleSelector,
    parse_selector_list,
};
use zenui_css::value::parse_value;
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus,
};

use crate::order::{
    AstNode, Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind,
};
pub(crate) use crate::utility_capability_slots::check_utility_data_type_hints;
use crate::utility_capability_slots::{
    check_single_container_name, check_tailwind_internal_prop,
    normalize_supports_condition_operators, starts_with_supports_fn_or_paren,
    toggle_not_at_rule_prelude, unwrap_compound_arbitrary_selector,
};

#[derive(Clone, Copy, Default)]
pub(crate) struct VariantCtx {
    pub(crate) in_has: bool,
    pub(crate) in_not: bool,
    pub(crate) not_depth: usize,
    pub(crate) in_selector_compound: bool,
}

/// 候选编译期从 `VariantRegistry` 捕获的命名断点与容器查询阈值快照，
/// 使独立的 `CompiledCandidate::check_capability` 与 `DesignSystem::compile_checked`
/// 走同一套闭默认（fail-closed）校验路径。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResolvedVariantThresholds {
    breakpoints: Vec<(String, String)>,
    containers: Vec<(String, String)>,
}

impl ResolvedVariantThresholds {
    pub(crate) fn collect_from(variants: &[Variant], registry: &VariantRegistry) -> Self {
        let mut out = Self::default();
        for variant in variants {
            out.collect_variant(variant, registry);
        }
        out
    }

    fn collect_variant(&mut self, variant: &Variant, registry: &VariantRegistry) {
        match variant {
            Variant::Static { root } => {
                if let Some(val) = registry.breakpoint_value(root)
                    && !self.breakpoints.iter().any(|(k, _)| k == root)
                {
                    self.breakpoints.push((root.clone(), val.to_owned()));
                }
            }
            Variant::Functional {
                root,
                value: Some(val),
                ..
            } if (root == "min" || root == "max") && val.kind == VariantValueKind::Named => {
                if let Some(threshold) = registry.breakpoint_value(&val.value)
                    && !self.breakpoints.iter().any(|(k, _)| k == &val.value)
                {
                    self.breakpoints
                        .push((val.value.clone(), threshold.to_owned()));
                }
            }
            Variant::Functional {
                root,
                value: Some(val),
                ..
            } if matches!(root.as_str(), "@" | "@min" | "@max")
                && val.kind == VariantValueKind::Named =>
            {
                if let Some(threshold) = registry.container_value(&val.value)
                    && !self.containers.iter().any(|(k, _)| k == &val.value)
                {
                    self.containers
                        .push((val.value.clone(), threshold.to_owned()));
                }
            }
            Variant::Compound { variant, .. } => self.collect_variant(variant, registry),
            _ => {}
        }
    }

    pub(crate) fn breakpoint_value(&self, key: &str) -> Option<&str> {
        self.breakpoints
            .iter()
            .find_map(|(k, v)| (k == key).then_some(v.as_str()))
    }

    pub(crate) fn container_value(&self, key: &str) -> Option<&str> {
        self.containers
            .iter()
            .find_map(|(k, v)| (k == key).then_some(v.as_str()))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum VariantThresholdLookup<'a> {
    Registry(&'a VariantRegistry),
    Snapshot(&'a ResolvedVariantThresholds),
}

impl<'a> VariantThresholdLookup<'a> {
    fn breakpoint_value(self, key: &str) -> Option<&'a str> {
        match self {
            Self::Registry(reg) => reg.breakpoint_value(key),
            Self::Snapshot(snap) => snap.breakpoint_value(key),
        }
    }

    fn container_value(self, key: &str) -> Option<&'a str> {
        match self {
            Self::Registry(reg) => reg.container_value(key),
            Self::Snapshot(snap) => snap.container_value(key),
        }
    }
}

/// 判断文本经 CSS 词法化后是否以 `@keyword` 开头（正确处理前导注释与 CSS 转义）。
fn starts_with_at_keyword(raw: &str) -> bool {
    let trimmed = raw.trim_ascii();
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

/// 按 CSS 词法流提取单条 `@keyword ...` 前奏并拒绝顶层 `{`/`}`/`;` 或未配对分隔符注入。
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
                reason: "at-rule prelude must not contain top-level `{`, `}`, `;`, or unbalanced delimiters",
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
    let params = raw[first.span.offset + first.span.len..].trim_ascii();
    Ok((kw.to_ascii_lowercase(), params))
}

fn is_static_at_rule_variant_name(root: &str, lookup: VariantThresholdLookup<'_>) -> bool {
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
    lookup.breakpoint_value(root).is_some()
}

/// 判断变体或其嵌套内层是否为 at-rule 条件（`@media`/`@container`/`@supports`/`@starting-style`、
/// 断点或媒体静态变体），用于阻止 `group-*`/`peer-*`/`has-*`/`in-*` 包裹非选择器条件。
pub(crate) fn variant_wraps_at_rule(v: &Variant, lookup: VariantThresholdLookup<'_>) -> bool {
    match v {
        Variant::Functional { root, .. } => {
            matches!(
                root.as_str(),
                "supports" | "min" | "max" | "@" | "@min" | "@max"
            )
        }
        Variant::Arbitrary { selector, .. } => starts_with_at_keyword(selector),
        Variant::Static { root } => is_static_at_rule_variant_name(root, lookup),
        Variant::Compound { variant, .. } => variant_wraps_at_rule(variant, lookup),
    }
}

fn format_supports_variant_condition(val: &VariantValue) -> Option<String> {
    let trimmed = val.value.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }
    if val.kind == VariantValueKind::Named {
        return Some(format!("({trimmed}: var(--tw))"));
    }
    if starts_with_supports_fn_or_paren(trimmed) {
        return Some(normalize_supports_condition_operators(trimmed));
    }
    let with_val = if trimmed.contains(':') {
        trimmed.to_owned()
    } else {
        format!("{trimmed}: var(--tw)")
    };
    if with_val.starts_with('(') && with_val.ends_with(')') {
        Some(with_val)
    } else {
        Some(format!("({with_val})"))
    }
}

/// 检查原始 `supports-*` 值词法流是否存在未配对分隔符或顶层 `;`（允许合法自定义属性块如 `--x:{color:red;}`）。
fn has_unbalanced_or_top_level_semi(tokens: &[SpannedToken]) -> bool {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Paren,
        Bracket,
        Brace,
    }
    let mut stack: Vec<Delim> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(Delim::Paren),
            CssToken::LeftBracket => stack.push(Delim::Bracket),
            CssToken::LeftBrace => stack.push(Delim::Brace),
            CssToken::RightParen => {
                if stack.pop() != Some(Delim::Paren) {
                    return true;
                }
            }
            CssToken::RightBracket => {
                if stack.pop() != Some(Delim::Bracket) {
                    return true;
                }
            }
            CssToken::RightBrace => {
                if stack.pop() != Some(Delim::Brace) {
                    return true;
                }
            }
            CssToken::Semicolon if stack.is_empty() => return true,
            _ => {}
        }
    }
    !stack.is_empty()
}

/// 统一校验并解析 `supports-*` 变体值：在包裹 `(...)` 前先检查原始值的分隔符平衡，防止未配对 `)` 借包裹抵消。
fn parse_supports_variant_value(
    val: &VariantValue,
    label: &str,
) -> Result<String, CapabilityError> {
    let raw_trimmed = val.value.trim_ascii();
    if raw_trimmed.is_empty() {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "empty `@supports` condition",
                suggestion: "provide a CSS declaration or `@supports` query such as `supports-[display:flex]`",
            },
        ));
    }
    let raw_tokens = tokenize(raw_trimmed).map_err(|_| {
        CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "invalid `@supports` condition in `supports-*` variant",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        )
    })?;
    if has_unbalanced_or_top_level_semi(&raw_tokens) {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "`supports-*` condition must have balanced delimiters and no top-level `;`",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        ));
    }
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
            label,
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
                reason: "`supports-*` condition must not contain top-level `{`, `}`, `;`, or unbalanced delimiters",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        ));
    }
    let _ = parse_supports_condition(&cond_str, SelectorProfile::Restricted).map_err(|_| {
        CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "invalid `@supports` condition in `supports-*` variant",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        )
    })?;
    Ok(cond_str)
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
    eval_variant_supports_depth(variant, matrix, 0)
}

fn eval_variant_supports_depth(
    variant: &Variant,
    matrix: CapabilityMatrix,
    not_depth: usize,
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
            let cond_str = parse_supports_variant_value(val, &label)?;
            let effective = toggle_not_at_rule_prelude("supports", &cond_str, not_depth);
            let _ = parse_supports_condition(&effective, SelectorProfile::Restricted).map_err(
                |_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported {
                            reason: "invalid negated `@supports` condition in `not-supports-*` variant",
                            suggestion: "wrap compound conditions in parentheses such as `not-supports-[((display:flex)_and_(color:red))]`",
                        },
                    )
                },
            )?;
            Ok(Some(matrix.evaluate_supports_css(&effective)?))
        }
        Variant::Arbitrary { selector, .. } => {
            let trimmed = selector.trim_ascii();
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
            let effective = toggle_not_at_rule_prelude("supports", params, not_depth);
            let _ = parse_supports_condition(&effective, SelectorProfile::Restricted).map_err(
                |_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported {
                            reason: "invalid `@supports` condition in arbitrary variant",
                            suggestion: "provide a valid `@supports (...)` query",
                        },
                    )
                },
            )?;
            Ok(Some(matrix.evaluate_supports_css(&effective)?))
        }
        Variant::Compound { root, variant, .. } => {
            if root == "not" {
                eval_variant_supports_depth(variant, matrix, not_depth + 1)
            } else {
                let Some(_) = eval_variant_supports_depth(variant, matrix, 0)? else {
                    return Ok(None);
                };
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
                let active = matrix
                    .evaluate_supports_css(params.trim_ascii())
                    .unwrap_or(false);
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
    lookup: VariantThresholdLookup<'_>,
) -> Result<(), CapabilityError> {
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Ok(());
    }
    match variant {
        Variant::Static { root } => match root.as_str() {
            "*" | "**" if ctx.in_selector_compound || ctx.in_has || ctx.in_not => {
                Err(CapabilityError::new(
                    format!("{root}:"),
                    CapabilityStatus::Unsupported {
                        reason: "child/descendant `*`/`**` combinator variants cannot be wrapped inside compound variants in ZenUI",
                        suggestion: "place `*:` / `**:` at the outer level without `group-*`/`peer-*`/`in-*`/`has-*`/`not-*`",
                    },
                ))
            }
            "before" | "after" | "placeholder" | "selection" | "first-letter" | "first-line"
            | "marker" | "file" | "backdrop" | "details-content" => {
                check_pe(matrix, root, &format!("::{root}"))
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
            _ => {
                if let Some(threshold) = lookup.breakpoint_value(root) {
                    check_single_length_condition(
                        threshold,
                        "@media",
                        ">=",
                        &format!("{root}:"),
                        "invalid breakpoint length in theme breakpoint variant",
                        "define `--breakpoint-*` as a single static CSS length such as `48rem` or `768px`",
                        matrix,
                    )?;
                }
                Ok(())
            }
        },
        Variant::Compound {
            root,
            variant,
            modifier,
        } => {
            if let Some(m) = modifier {
                if !matches!(root.as_str(), "group" | "peer") {
                    return Err(CapabilityError::new(
                        format!("{root}-*/{}", m.value),
                        CapabilityStatus::Unsupported {
                            reason: "only `group-*` and `peer-*` compound variants accept a `/modifier`",
                            suggestion: "place `/modifier` on an inner `group-*`, `peer-*`, or `@*` variant instead",
                        },
                    ));
                }
                check_group_peer_modifier(root, &m.value)?;
            }
            if matches!(root.as_str(), "group" | "peer" | "has" | "in")
                && variant_wraps_at_rule(variant, lookup)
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
            if crate::utility::variant_cannot_compound(variant)
                || crate::utility::variant_has_not_over_hover(variant)
                || crate::utility::not_rejects_comma_at_rule(root, variant)
            {
                return Err(CapabilityError::new(
                    format!("{root}-*"),
                    CapabilityStatus::Unsupported {
                        reason: "variant cannot be wrapped by this compound variant",
                        suggestion: "place the variant at the outer level or split comma-separated queries",
                    },
                ));
            }
            if root == "has"
                && let Variant::Arbitrary { selector, .. } = variant.as_ref()
            {
                let inner = unwrap_compound_arbitrary_selector(selector);
                return check_single_pseudo_selector(
                    &format!(":has({inner})"),
                    &format!("has-[{inner}]"),
                    "arbitrary `:has()` variant uses an unsupported selector or combinator in ZenUI",
                    "use supported state pseudo-classes, ZenUI element names, or child/next-sibling combinators",
                    matrix,
                    false,
                );
            }
            if root == "in"
                && let Variant::Arbitrary { selector, .. } = variant.as_ref()
            {
                let inner = unwrap_compound_arbitrary_selector(selector);
                return check_single_pseudo_selector(
                    &format!(":where({inner})"),
                    &format!("in-[{inner}]"),
                    "arbitrary `in-[…]` variant uses an unsupported selector or combinator in ZenUI",
                    "use compound selectors without combinators inside `in-[…]`",
                    matrix,
                    ctx.in_has,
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
                    return check_arbitrary_variant(
                        selector,
                        matrix,
                        ctx.in_has,
                        ctx.not_depth + 1,
                    );
                }
                let inner = unwrap_compound_arbitrary_selector(selector);
                return check_single_pseudo_selector(
                    &format!(":not({inner})"),
                    &format!("not-[{inner}]"),
                    "arbitrary `:not()` variant uses an unsupported selector or combinator in ZenUI",
                    "use compound selectors without combinators inside `not-[…]`",
                    matrix,
                    ctx.in_has,
                );
            }
            let next_ctx = VariantCtx {
                in_has: ctx.in_has || root == "has",
                in_not: ctx.in_not || root == "not",
                not_depth: if root == "not" { ctx.not_depth + 1 } else { 0 },
                in_selector_compound: ctx.in_selector_compound
                    || matches!(root.as_str(), "group" | "peer" | "has" | "in"),
            };
            check_variant_capability_ctx(variant, matrix, next_ctx, lookup)
        }
        Variant::Arbitrary { selector, .. } => {
            check_arbitrary_variant(selector, matrix, ctx.in_has, ctx.not_depth)
        }
        Variant::Functional {
            root,
            value,
            modifier,
        } => check_functional_variant(
            root,
            value.as_ref(),
            modifier.as_ref(),
            matrix,
            lookup,
            ctx.not_depth,
        ),
    }
}

/// 校验 `group-*`/`peer-*` 的 `/modifier` 必须与 `.group\/<mod>` / `.peer\/<mod>` 构成单个干净的 CSS 类选择器，
/// 拒绝伪元素、伪类、空白组合子、花括号块、非法字符（如 `%`）及尾反斜杠逃逸。
fn check_group_peer_modifier(root: &str, mod_val: &str) -> Result<(), CapabilityError> {
    let label = format!("{root}-*/{mod_val}");
    let selector = format!(".{root}\\/{mod_val}");
    let tokens = tokenize(&selector).map_err(|_| {
        CapabilityError::new(
            label.clone(),
            CapabilityStatus::Unsupported {
                reason: "invalid `group-*`/`peer-*` modifier",
                suggestion: "use a plain CSS identifier modifier such as `group-hover/sidebar`",
            },
        )
    })?;
    let single_class = matches!(
        tokens.as_slice(),
        [first, second]
            if matches!(first.token, CssToken::Delim('.'))
                && matches!(second.token, CssToken::Ident(_))
                && first.span.offset == 0
                && second.span.offset == 1
                && second.span.offset + second.span.len == selector.len()
    );
    let boundary_ok = tokenize(&format!("{selector})"))
        .is_ok_and(|toks| toks.len() == 3 && matches!(toks[2].token, CssToken::RightParen));
    if single_class && boundary_ok {
        Ok(())
    } else {
        Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "invalid `group-*`/`peer-*` modifier (must form a single CSS class identifier without spaces, combinators, pseudo-selectors, or blocks)",
                suggestion: "use a plain CSS identifier modifier such as `group-hover/sidebar` or `peer-checked/nav`",
            },
        ))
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
    matrix.check_selector_css(wrapped, false)?;
    if in_has && selector_list_contains_has(&list) {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "nested `:has()` selectors are not supported",
                suggestion: "flatten the `:has()` condition onto a single ancestor",
            },
        ));
    }
    Ok(())
}

/// 检查 at-rule 前奏词法流是否含顶层 `{`/`}`/`;` 或未闭合/错配分隔符。
///
/// 括号内的配对 `{ ... ; ... }` 块（如 `@supports (--tokens: { color: red; })`）合法，
/// 交由对应 at-rule 解析器按文法继续校验；顶层 `{`/`;` 与任何错配或未闭合分隔符直接拒绝。
fn has_forbidden_prelude_tokens(tokens: &[SpannedToken]) -> bool {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Paren,
        Bracket,
        Brace,
    }
    let mut stack: Vec<Delim> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(Delim::Paren),
            CssToken::LeftBracket => stack.push(Delim::Bracket),
            CssToken::LeftBrace => {
                if stack.is_empty() {
                    return true;
                }
                stack.push(Delim::Brace);
            }
            CssToken::RightParen => {
                if stack.pop() != Some(Delim::Paren) {
                    return true;
                }
            }
            CssToken::RightBracket => {
                if stack.pop() != Some(Delim::Bracket) {
                    return true;
                }
            }
            CssToken::RightBrace => {
                if stack.pop() != Some(Delim::Brace) {
                    return true;
                }
            }
            CssToken::Semicolon if stack.is_empty() => return true,
            _ => {}
        }
    }
    !stack.is_empty()
}

/// 直接按词法流校验单条 at-rule 前奏，拒绝顶层 `{`/`}`/`;` 或未配对分隔符注入，不经字符串拼接合成样式表。
fn check_single_at_rule_prelude(
    raw: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
    not_depth: usize,
) -> Result<(), CapabilityError> {
    let (kw, params) = extract_at_rule_prelude(raw, label, reason, suggestion)?;
    match kw.as_str() {
        "starting-style" => {
            let has_non_ws = tokenize(params)
                .map(|toks| {
                    toks.iter()
                        .any(|t| !matches!(t.token, CssToken::Whitespace))
                })
                .unwrap_or(true);
            if has_non_ws {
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
            let effective = toggle_not_at_rule_prelude("media", params, not_depth);
            let _ =
                parse_media_query_list(&effective, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                })?;
            matrix.check_media_query_css(&effective)
        }
        "container" => {
            let effective = toggle_not_at_rule_prelude("container", params, not_depth);
            let _ =
                parse_container_query(&effective, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                })?;
            matrix.check_container_query_css(&effective)
        }
        "supports" => {
            let effective = toggle_not_at_rule_prelude("supports", params, not_depth);
            let _ = parse_supports_condition(&effective, SelectorProfile::Restricted).map_err(
                |_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                },
            )?;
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
    match at_keyword {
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
            matrix.check_media_query_css(&expr)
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
            matrix.check_container_query_css(&expr)
        }
        _ => Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        )),
    }
}

fn check_functional_variant(
    root: &str,
    value: Option<&VariantValue>,
    modifier: Option<&VariantModifier>,
    matrix: CapabilityMatrix,
    lookup: VariantThresholdLookup<'_>,
    not_depth: usize,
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
                "use a non-negative integer such as `nth-2`, or bracketed `An+B` syntax such as `nth-[odd]` or `nth-[2n+1]`",
                matrix,
                false,
            )
        }
        "min" | "max" => {
            if val.value.trim_ascii().is_empty() {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "empty breakpoint value",
                        suggestion: "provide a named breakpoint or CSS length such as `min-[40rem]`",
                    },
                ));
            }
            let op = if root == "min" { ">=" } else { "<" };
            let threshold = match val.kind {
                VariantValueKind::Arbitrary => Some(val.value.as_str()),
                VariantValueKind::Named => lookup.breakpoint_value(&val.value),
            };
            let Some(len) = threshold else {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "unresolved theme breakpoint in `min-*`/`max-*` variant",
                        suggestion: "define `--breakpoint-*` in theme or use an arbitrary length such as `min-[40rem]`",
                    },
                ));
            };
            check_single_length_condition(
                len,
                "@media",
                op,
                &label,
                "invalid breakpoint length in `min-*`/`max-*` variant",
                "provide a single static CSS length such as `min-[40rem]` or `max-[640px]`",
                matrix,
            )?;
            Ok(())
        }
        "@" | "@min" | "@max" => {
            if val.value.trim_ascii().is_empty() {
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
            let op = if root == "@max" { "<" } else { ">=" };
            let threshold = match val.kind {
                VariantValueKind::Arbitrary => Some(val.value.as_str()),
                VariantValueKind::Named => lookup.container_value(&val.value),
            };
            let Some(len) = threshold else {
                return Err(CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "unresolved theme container threshold in `@*` variant",
                        suggestion: "define `--container-*` in theme or use an arbitrary length such as `@[30rem]`",
                    },
                ));
            };
            check_single_length_condition(
                len,
                "@container",
                op,
                &label,
                "invalid container query length",
                "provide a single static CSS length such as `@[30rem]`",
                matrix,
            )?;
            Ok(())
        }
        "supports" => {
            let cond_str = parse_supports_variant_value(val, &label)?;
            let effective = toggle_not_at_rule_prelude("supports", &cond_str, not_depth);
            let _ = parse_supports_condition(&effective, SelectorProfile::Restricted).map_err(
                |_| {
                    CapabilityError::new(
                        label,
                        CapabilityStatus::Unsupported {
                            reason: "invalid negated `@supports` condition in `not-supports-*` variant",
                            suggestion: "wrap compound conditions in parentheses such as `not-supports-[((display:flex)_and_(color:red))]`",
                        },
                    )
                },
            )?;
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
            matrix.check_selector_css(&wrapped, false)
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
    not_depth: usize,
) -> Result<(), CapabilityError> {
    let trimmed = selector.trim_ascii();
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
            not_depth,
        );
    }

    matrix.check_selector_css(trimmed, true)?;
    if in_has {
        let list = parse_selector_list(trimmed, SelectorProfile::FullCascade).map_err(|_| {
            CapabilityError::new(
                format!("[{selector}]"),
                CapabilityStatus::Unsupported {
                    reason: "arbitrary variant selector is not supported in ZenUI",
                    suggestion: "use supported pseudo-classes, ZenUI element names, or data/aria attributes",
                },
            )
        })?;
        if selector_list_contains_has(&list) {
            return Err(CapabilityError::new(
                format!("[{selector}]"),
                CapabilityStatus::Unsupported {
                    reason: "nested `:has()` selectors are not supported",
                    suggestion: "flatten the `:has()` condition onto a single ancestor",
                },
            ));
        }
    }
    Ok(())
}

fn selector_list_contains_has(list: &SelectorList) -> bool {
    list.selectors.iter().any(complex_contains_has)
}

fn complex_contains_has(sel: &ComplexSelector) -> bool {
    compound_contains_has(&sel.head) || sel.tail.iter().any(|(_, c)| compound_contains_has(c))
}

fn compound_contains_has(compound: &CompoundSelector) -> bool {
    compound.simples.iter().any(|simple| match simple {
        SimpleSelector::PseudoClass(PseudoClass::Has(_)) => true,
        SimpleSelector::PseudoClass(
            PseudoClass::Not(items) | PseudoClass::Is(items) | PseudoClass::Where(items),
        ) => items.iter().any(complex_contains_has),
        _ => false,
    })
}

/// 将任意声明属性名经 CSS 词法解码为单个标识符，拒绝空白/多 token/非法字符与裸 `--`。
fn decode_single_property_ident(property: &str) -> Result<String, CapabilityError> {
    let tokens = tokenize(property).map_err(|_| {
        CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "invalid CSS property name",
                suggestion: "provide a single valid CSS property identifier",
            },
        )
    })?;
    let [tok] = tokens.as_slice() else {
        return Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "CSS property name must be a single identifier",
                suggestion: "provide a single valid CSS property identifier without whitespace or delimiters",
            },
        ));
    };
    let CssToken::Ident(decoded) = &tok.token else {
        return Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "CSS property name must be a single identifier",
                suggestion: "provide a single valid CSS property identifier",
            },
        ));
    };
    if decoded == "--" {
        return Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "bare `--` is not a valid custom property name",
                suggestion: "use a custom property name with at least one character after `--`",
            },
        ));
    }
    Ok(decoded.clone())
}

fn check_pe(matrix: CapabilityMatrix, pe_name: &str, label: &str) -> Result<(), CapabilityError> {
    let status = matrix.pseudo_element_name_status(pe_name);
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
                // 先按 CSS 词法解码单个属性标识符，防止十六进制转义或注释拼写变体绕过
                // `--tw-*` 内部槽位门禁与条件 `container-type` 禁止，同时使合法转义标准属性按真实属性名校验。
                let decoded_prop = decode_single_property_ident(property)?;
                if forbid_container_type
                    && (decoded_prop.eq_ignore_ascii_case("container-type")
                        || decoded_prop.eq_ignore_ascii_case("container"))
                {
                    return Err(CapabilityError::new(
                        property.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "`container-type` cannot be declared conditionally because container queries require a static containment graph",
                            suggestion: "declare `@container` unconditionally on the element; only `container-name` or descendant styles may vary under variants",
                        },
                    ));
                }
                if check_tailwind_internal_prop(&decoded_prop, val, matrix)? {
                    continue;
                }
                // 传递原始属性名给 Tier-1 `property_name_status`，保证 CSS 转义/注释只解码一次
                // （避免对已解码自定义属性名如 `--a/*b*/c` 二次词法化误拒），再由 `check_declaration_css`
                // 完成单声明解析、分号/`!important` 与值级门禁。
                let status = matrix.property_name_status(property);
                if !status.is_supported() {
                    return Err(CapabilityError::new(property.clone(), status));
                }
                matrix.check_declaration_css(property, val)?;
            }
            AstNode::Rule { selector, nodes } => {
                matrix.check_selector_css(selector, true)?;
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
                    let _ = parse_supports_condition(
                        params.trim_ascii(),
                        SelectorProfile::Restricted,
                    )
                    .map_err(|_| {
                        CapabilityError::new(
                            format!("{name} {params}"),
                            CapabilityStatus::Unsupported {
                                reason: "unsupported `@supports` condition emitted by utility",
                                suggestion: "use a valid `@supports` query",
                            },
                        )
                    })?;
                    if !matrix.evaluate_supports_css(params.trim_ascii())? {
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
                        0,
                    )?;
                    true
                } else if lower == "@property" {
                    // `@property` 内部是描述符（`syntax`/`inherits`/`initial-value`）而非常规样式声明：
                    // 先校验单标识符前奏/描述符名、禁止 `!important`、拒绝未闭合注释/尾反斜杠/顶层 `;`/失衡括号，
                    // 再交给 Tier-1 样式表门禁校验完整 `@property` 规则，杜绝字符串拼接逃逸。
                    let target = format!("{name} {params}");
                    let params_trimmed = params.trim_ascii();
                    let decoded_name = decode_single_property_ident(params_trimmed)?;
                    let params_boundary_ok =
                        tokenize(&format!("{params_trimmed}  {{")).is_ok_and(|toks| {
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
                                let prop_trimmed = property.trim_ascii();
                                let decoded_prop = decode_single_property_ident(prop_trimmed)?;
                                let prop_boundary_ok = tokenize(&format!("{prop_trimmed}:"))
                                    .is_ok_and(|toks| {
                                        matches!(
                                            toks.iter()
                                                .map(|t| &t.token)
                                                .collect::<Vec<_>>()
                                                .as_slice(),
                                            [CssToken::Ident(id), CssToken::Colon]
                                                if id == &decoded_prop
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
                                let val_boundary_ok =
                                    tokenize(&format!("{val};")).is_ok_and(|toks| {
                                        toks.len() == val_tokens.len() + 1
                                            && matches!(
                                                toks.last().map(|t| &t.token),
                                                Some(CssToken::Semicolon)
                                            )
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
                    matrix.check_stylesheet_css(&css)?;
                    continue;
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
                check_ast_nodes_capability(nodes, matrix, forbid_container_type)?;
            }
        }
    }
    Ok(())
}
