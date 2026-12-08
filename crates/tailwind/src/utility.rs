//! Tailwind CSS 4.3.5 前端设计系统：`DesignSystem`、变体名次缓存、规则编译与能力门禁。
//!
//! `DesignSystem` 把变体注册表、主题表、候选解析器、工具展开器与排序器统一成一个
//! 前端入口，与 `zenui-style::cascade` 严格解耦：它只产出 CSS AST、排序键与
//! 能力校验结果，不侵入引擎的级联或求值阶段。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use zenui_css::at_rule::parse_supports_condition;
use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::parser::{ParsedRule, RuleCondition, parse_inline_style, parse_stylesheet};
use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass, PseudoElement,
    SelectorList, SelectorProfile, SimpleSelector, ZENUI_ELEMENTS, parse_selector_list,
};
use zenui_css::value::parse_value;
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus,
};

use crate::candidate::{
    Candidate, MAX_COMPOUND_DEPTH, MAX_VARIANT_STACK, parse_candidate_utility,
    parse_variant_uncached, parse_variant_with_resolver, split_top_level,
};
use crate::compile_util::{ThemeLookup, compile_utility};
use crate::order::{
    AstNode, PropertySort, RuleSortKey, Variant, VariantMask, VariantModifier, VariantRegistry,
    VariantValue, VariantValueKind, compare_rule_sort, compute_property_sort,
};

/// 单条解析并展开后的 Tailwind 候选（含变体链、工具声明 AST 与排序键）。
///
/// S01 PR 1 产出候选的已解析 `candidate`（含变体链与 `!important`）、工具主体 AST `nodes`
/// （对 `before:`/`after:` 自动补齐 `content: var(--tw-content)` 声明以保证 `property_sort`
/// 与 `get_class_order` 对齐 Tailwind 4.3.5）与 `property_sort`；将变体链下沉为完整
/// `ParsedRule` 选择器与 `@media`/`@container`/`@supports` 条件的级联装配属于 S01 后续
/// `resolve` 集成阶段。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledCandidate {
    /// 原始候选类名。
    pub raw: String,
    /// 解析后的候选结构（含变体链、工具主体与 `!important`）。
    pub candidate: Candidate,
    /// 展开出的工具主体 CSS AST 节点（含 `before:`/`after:` 注入的 `content` 声明）。
    pub nodes: Vec<AstNode>,
    /// 属性排序键（供 `get_class_order` 与层内排序使用）。
    pub property_sort: PropertySort,
}

#[derive(Clone, Copy, Default)]
struct VariantCtx {
    in_has: bool,
    in_not: bool,
}

impl CompiledCandidate {
    /// 判断本候选上的所有 `@supports` 变体条件在给定能力矩阵下是否均成立。
    ///
    /// 在 [`CapabilityProfile::FullCascade`] 下始终返回 `true`。在 [`CapabilityProfile::Current`]
    /// 下静态求值 `supports-*` 与 `[@supports ...]` 变体；返回 `false` 表示该候选在当前渲染器
    /// 能力下属于应静态裁剪的死分支。
    pub fn supports_active(&self, matrix: CapabilityMatrix) -> bool {
        if matrix.profile() == CapabilityProfile::FullCascade {
            return true;
        }
        self.candidate
            .variants
            .iter()
            .all(|v| variant_supports_active(v, matrix))
    }

    /// 按给定 [`CapabilityMatrix`] 校验本候选的所有变体与声明是否允许进入生产作者面。
    ///
    /// 校验遵循闭默认（fail-closed）原则：任一变体伪元素/任意选择器、嵌套规则选择器或
    /// 无法解析的声明都会被拒绝并返回结构化的 [`CapabilityError`]。若存在语法合法但
    /// 在当前能力矩阵下静态求值为 `false` 的 `@supports` 变体，则仅校验 `@supports` 条件
    /// 语法并跳过死分支主体检查（配合 [`DesignSystem::compile_checked`] 静态裁剪其节点）。
    ///
    /// # Errors
    ///
    /// 变体伪元素（如 `before:`、`after:`、`placeholder:`、`selection:`、`marker:`）、
    /// 任意变体选择器（如 `[&::before]:`、`[&:visited]:`、`has-[:has(.a)]:`）或活动分支展开出的
    /// 任一 CSS 规则/声明不被能力矩阵接受时返回 [`CapabilityError`]。
    pub fn check_capability(&self, matrix: CapabilityMatrix) -> Result<(), CapabilityError> {
        if matrix.profile() == CapabilityProfile::FullCascade {
            return Ok(());
        }
        // 先校验所有 `@supports` 变体语法并静态求值；若任一 `@supports` 为 false，则整条候选
        // 属于展开期裁剪的死分支，跳过其被保护的主体检查。
        let mut all_supports_active = true;
        for variant in &self.candidate.variants {
            if !check_variant_supports_syntax_and_eval(variant, matrix)? {
                all_supports_active = false;
            }
        }
        if !all_supports_active {
            return Ok(());
        }
        for variant in &self.candidate.variants {
            check_variant_capability_ctx(variant, matrix, VariantCtx::default())?;
        }
        check_ast_nodes_capability(&self.nodes, matrix)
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

fn variant_supports_active(variant: &Variant, matrix: CapabilityMatrix) -> bool {
    match variant {
        Variant::Functional {
            root,
            value: Some(val),
            ..
        } if root == "supports" => {
            let Some(cond_str) = format_supports_variant_condition(val) else {
                return false;
            };
            parse_supports_condition(&cond_str, SelectorProfile::Restricted)
                .is_ok_and(|cond| matrix.evaluate_supports(&cond))
        }
        Variant::Arbitrary { selector, .. } => {
            let trimmed = selector.trim();
            if let Some(rest) = trimmed
                .strip_prefix("@supports")
                .or_else(|| trimmed.strip_prefix("@SUPPORTS"))
            {
                parse_supports_condition(rest.trim(), SelectorProfile::Restricted)
                    .is_ok_and(|cond| matrix.evaluate_supports(&cond))
            } else {
                true
            }
        }
        Variant::Compound { variant, .. } => variant_supports_active(variant, matrix),
        _ => true,
    }
}

fn check_variant_supports_syntax_and_eval(
    variant: &Variant,
    matrix: CapabilityMatrix,
) -> Result<bool, CapabilityError> {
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
            let cond = parse_supports_condition(&cond_str, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(
                    label,
                    CapabilityStatus::Unsupported {
                        reason: "invalid `@supports` condition in `supports-*` variant",
                        suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                    },
                )
            })?;
            Ok(matrix.evaluate_supports(&cond))
        }
        Variant::Arbitrary { selector, .. } => {
            let trimmed = selector.trim();
            if let Some(rest) = trimmed
                .strip_prefix("@supports")
                .or_else(|| trimmed.strip_prefix("@SUPPORTS"))
                && rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '(')
            {
                let cond = parse_supports_condition(rest.trim(), SelectorProfile::Restricted)
                    .map_err(|_| {
                        CapabilityError::new(
                            format!("[{selector}]"),
                            CapabilityStatus::Unsupported {
                                reason: "invalid `@supports` condition in arbitrary variant",
                                suggestion: "provide a valid `@supports (...)` query",
                            },
                        )
                    })?;
                return Ok(matrix.evaluate_supports(&cond));
            }
            Ok(true)
        }
        Variant::Compound { variant, .. } => {
            check_variant_supports_syntax_and_eval(variant, matrix)
        }
        _ => Ok(true),
    }
}

fn prune_inactive_supports_ast(nodes: &mut Vec<AstNode>, matrix: CapabilityMatrix) {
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

fn check_variant_capability_ctx(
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

fn check_synthesized_at_rule(
    synthetic: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let sheet = parse_stylesheet(synthetic, SelectorProfile::Restricted).map_err(|_| {
        CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
    })?;
    if sheet.rules.len() != 1 {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    }
    matrix.check_sheet(&sheet)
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
    // 先直接解析单个 CSS 值，彻底阻止 `)` / `,` / `and (...)` 括号逃逸注入。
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
    let synthetic = format!("{at_keyword} (width {op} {raw}) {{ .probe {{ color: red; }} }}");
    let sheet = parse_stylesheet(&synthetic, SelectorProfile::Restricted).map_err(|_| {
        CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
    })?;
    let single_feature = matches!(
        sheet.rules.as_slice(),
        [ParsedRule::Style { conditions, .. }]
            if match conditions.as_slice() {
                [RuleCondition::Media(mq)] => {
                    mq.queries.len() == 1 && mq.queries[0].features.len() == 1
                }
                [RuleCondition::Container(cq)] => {
                    cq.name.is_none() && cq.features.len() == 1
                }
                _ => false,
            }
    );
    if !single_feature {
        return Err(CapabilityError::new(
            label,
            CapabilityStatus::Unsupported { reason, suggestion },
        ));
    }
    matrix.check_sheet(&sheet)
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
            "and" | "or" | "not" | "none"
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
        VariantValueKind::Arbitrary => format!("{root}-[{}] ", val.value).trim_end().to_owned(),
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
                    "provide a single CSS length such as `min-[40rem]` or `max-[640px]`",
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
                    "provide a single CSS length such as `@[30rem]`",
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
    if trimmed.starts_with('@') {
        let synthetic = format!("{trimmed} {{ .probe {{ color: red; }} }}");
        return check_synthesized_at_rule(
            &synthetic,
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

fn check_ast_nodes_capability(
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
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
                if property == "--tw-skew-x" || property == "--tw-skew-y" {
                    return Err(CapabilityError::new(
                        property.clone(),
                        CapabilityStatus::Deferred {
                            step: "S03",
                            reason: "skew transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                            suggestion: Some(
                                "use 2D `translate-*`, `scale-*`, or `rotate-*` in S01",
                            ),
                        },
                    ));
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
                check_ast_nodes_capability(nodes, matrix)?;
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
                if lower == "@supports" {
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
                } else if matches!(lower.as_str(), "@media" | "@container") {
                    let synthetic = format!("{name} {params} {{ .probe {{ color: red; }} }}");
                    check_synthesized_at_rule(
                        &synthetic,
                        &format!("{name} {params}"),
                        "unsupported at-rule condition emitted by utility",
                        "use supported `@media`, `@container`, or `@supports` queries",
                        matrix,
                    )?;
                } else if lower != "@property" {
                    return Err(CapabilityError::new(
                        name.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "unsupported at-rule emitted by utility",
                            suggestion: "use supported `@media`, `@container`, `@supports`, or `@property`",
                        },
                    ));
                }
                check_ast_nodes_capability(nodes, matrix)?;
            }
            AstNode::AtRoot { nodes } => {
                for child in nodes {
                    if let AstNode::AtRule { name, .. } = child
                        && name.eq_ignore_ascii_case("@property")
                    {
                        continue;
                    }
                    check_ast_nodes_capability(std::slice::from_ref(child), matrix)?;
                }
            }
        }
    }
    Ok(())
}

fn ast_declares_property(nodes: &[AstNode], target: &str) -> bool {
    nodes.iter().any(|n| match n {
        AstNode::Declaration {
            property,
            value: Some(_),
            ..
        } => property == target,
        AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } | AstNode::AtRoot { nodes } => {
            ast_declares_property(nodes, target)
        }
        AstNode::Declaration { value: None, .. } => false,
    })
}

fn variant_compound_depth(v: &Variant) -> usize {
    match v {
        Variant::Compound { variant, .. } => 1 + variant_compound_depth(variant),
        _ => 0,
    }
}

/// 保持插入顺序的变体解析缓存（既避免 `HashMap` 遍历非确定性，又维护 `Arc` 对象身份）。
struct VariantCache {
    entries: Vec<(String, Option<Arc<Variant>>)>,
    index: HashMap<String, usize>,
}

impl VariantCache {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn invalidate_for_static_variant(&mut self, name: &str) {
        let suffix = format!("-{name}");
        let mid = format!("-{name}/");
        self.entries.retain(|(raw, v)| {
            v.is_some()
                && raw != name
                && !raw.ends_with(&suffix)
                && !raw.contains(&mid)
                && !raw.starts_with(&format!("{name}/"))
        });
        self.index.clear();
        for (i, (k, _)) in self.entries.iter().enumerate() {
            self.index.insert(k.clone(), i);
        }
    }

    fn parse(&mut self, registry: &VariantRegistry, raw: &str) -> Option<Arc<Variant>> {
        self.parse_depth(registry, raw, 0)
    }

    fn parse_depth(
        &mut self,
        registry: &VariantRegistry,
        raw: &str,
        depth: usize,
    ) -> Option<Arc<Variant>> {
        if depth > MAX_COMPOUND_DEPTH {
            return None;
        }
        if let Some(&idx) = self.index.get(raw) {
            let cached = self.entries[idx].1.as_ref()?;
            if depth + variant_compound_depth(cached) > MAX_COMPOUND_DEPTH {
                return None;
            }
            return Some(Arc::clone(cached));
        }
        let parsed = parse_variant_with_resolver(
            registry,
            raw,
            false,
            depth,
            &mut |reg, inner_raw, inner_rel, inner_depth| {
                if inner_rel {
                    parse_variant_uncached(reg, inner_raw, true, inner_depth).map(Arc::new)
                } else {
                    self.parse_depth(reg, inner_raw, inner_depth)
                }
            },
        )
        .map(Arc::new);
        if parsed.is_some() || depth == 0 {
            let idx = self.entries.len();
            self.entries.push((raw.to_owned(), parsed.clone()));
            self.index.insert(raw.to_owned(), idx);
        }
        parsed
    }

    fn get_ref(&self, raw: &str) -> Option<&Variant> {
        let &idx = self.index.get(raw)?;
        self.entries[idx].1.as_deref()
    }
}

/// 保证严格弱序的变体比较包装：防止 `Variants.compare` 在同值不同修饰符（如
/// `group-hover/foo` 与 `group-hover/[foo]`）上的非反对称结果触发 Rust 排序 panic。
fn strict_weak_variant_cmp(
    registry: &VariantRegistry,
    a_raw: &str,
    a: Option<&Variant>,
    z_raw: &str,
    z: Option<&Variant>,
) -> Ordering {
    if a_raw == z_raw {
        return Ordering::Equal;
    }
    let fwd = registry.compare(a, z);
    let rev = registry.compare(z, a);
    if fwd == -rev {
        match fwd.cmp(&0) {
            Ordering::Equal => a_raw.cmp(z_raw),
            ord => ord,
        }
    } else {
        a_raw.cmp(z_raw)
    }
}

/// Tailwind CSS 4.3.5 前端设计系统实例。
///
/// 持有变体注册表、主题表、自定义探测工具、插入有序的变体解析缓存（保持
/// `Variants.compare` 的对象身份语义）与 `get_variant_order` 缓存（按缓存条数复用）。
pub struct DesignSystem {
    variants: VariantRegistry,
    theme: ThemeLookup,
    custom_utilities: HashMap<String, Vec<AstNode>>,
    variant_cache: VariantCache,
    cached_variant_order: Option<CachedVariantOrder>,
    next_cache_generation: u64,
}

struct CachedVariantOrder {
    generation: u64,
    parsed_count: usize,
    order: HashMap<Variant, usize>,
}

impl Default for DesignSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl DesignSystem {
    /// 使用钉住的 Tailwind 4.3.5 默认主题与完整变体注册表构造。
    pub fn new() -> Self {
        Self {
            variants: VariantRegistry::new(),
            theme: ThemeLookup::from_default_theme(),
            custom_utilities: HashMap::new(),
            variant_cache: VariantCache::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 使用自定义主题变量表构造（完全替换默认主题，例如 `sort.test.ts` 的精简主题）。
    pub fn with_theme(pairs: &[(&str, &str)]) -> Self {
        let theme = ThemeLookup::from_pairs(pairs);
        let mut variants = VariantRegistry::new();
        variants.set_breakpoints(theme.breakpoints());
        variants.set_containers(theme.containers());
        Self {
            variants,
            theme,
            custom_utilities: HashMap::new(),
            variant_cache: VariantCache::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 在默认 Tailwind 4.3.5 主题之上叠加热点/语义变量覆盖（例如 `--color-brand`、`--breakpoint-tablet`）。
    pub fn with_theme_overrides(overrides: &[(&str, &str)]) -> Self {
        let theme = ThemeLookup::from_default_with_overrides(overrides);
        let mut variants = VariantRegistry::new();
        variants.set_breakpoints(theme.breakpoints());
        variants.set_containers(theme.containers());
        Self {
            variants,
            theme,
            custom_utilities: HashMap::new(),
            variant_cache: VariantCache::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 只读访问变体注册表。
    pub fn variants(&self) -> &VariantRegistry {
        &self.variants
    }

    /// 注册额外静态变体到指定 `order`（供参考向量测试注册 `zz-alpha`/`zz-beta`）。
    pub fn register_static_variant(&mut self, name: impl Into<String>, order: u16) {
        let name = name.into();
        self.variants.register_static(name.clone(), order);
        self.variant_cache.invalidate_for_static_variant(&name);
        self.cached_variant_order = None;
    }

    /// 注册自定义静态工具类（供参考向量测试注册 `probe-*` 工具）。
    pub fn register_static_utility(&mut self, name: impl Into<String>, nodes: Vec<AstNode>) {
        self.custom_utilities.insert(name.into(), nodes);
    }

    /// 解析并缓存变体（相同输入返回同一指针，满足 `Variants.compare` 的身份比较语义）。
    pub fn parse_variant(&mut self, raw: &str) -> Option<&Variant> {
        let _ = self.variant_cache.parse(&self.variants, raw);
        self.variant_cache.get_ref(raw)
    }

    /// 解析一条候选类名，并把遇到的变体登记到缓存以供 [`Self::get_variant_order`] 排位。
    pub fn parse_candidate(&mut self, raw: &str) -> Option<Candidate> {
        if raw.is_empty() || raw.bytes().any(|b| b.is_ascii_whitespace()) {
            return None;
        }
        let parts = split_top_level(raw, ':');
        let (&base_raw, variant_strs) = parts.split_last()?;
        if base_raw.is_empty() || variant_strs.len() > MAX_VARIANT_STACK {
            return None;
        }

        // 先逐段通过缓存解析变体（含非法变体 -> None，以与 Tailwind `parsedVariants` 计数保持一致，
        // 同时让复合变体内层共享 `Arc<Variant>` 对象身份）。
        let mut parsed_variants = Vec::with_capacity(variant_strs.len());
        let mut all_valid = true;
        for &v_raw in variant_strs {
            match self.variant_cache.parse(&self.variants, v_raw) {
                Some(v) => parsed_variants.push((*v).clone()),
                None => all_valid = false,
            }
        }
        if !all_valid {
            return None;
        }

        let (utility, important) = parse_candidate_utility(base_raw)?;
        // 确保有效工具存在（未知类名在 `parseCandidate` 阶段返回空）。
        compile_utility(&self.theme, &self.custom_utilities, &utility, false)?;
        Some(Candidate {
            raw: raw.to_owned(),
            variants: parsed_variants,
            utility,
            important,
        })
    }

    /// 计算或复用已解析变体的名次表（对应 `variant-rank.tsv` 全部 13 步）。
    ///
    /// 返回 `(cache_generation, &rank_map)`：当 `variant_cache` 大小未变时直接命中
    /// 缓存并返回同一个 `cache_generation`。
    pub fn get_variant_order(&mut self) -> (u64, &HashMap<Variant, usize>) {
        let current_size = self.variant_cache.len();
        let hit = self
            .cached_variant_order
            .as_ref()
            .is_some_and(|c| c.parsed_count == current_size);
        if !hit {
            let mut ptrs: Vec<(&str, Option<&Variant>)> = self
                .variant_cache
                .entries
                .iter()
                .map(|(raw, opt)| (raw.as_str(), opt.as_deref()))
                .collect();
            let registry = &self.variants;
            ptrs.sort_by(|&(a_raw, a), &(z_raw, z)| {
                strict_weak_variant_cmp(registry, a_raw, a, z_raw, z)
            });

            let mut order = HashMap::new();
            let mut prev: Option<&Variant> = None;
            let mut index = 0usize;
            for (_, item) in ptrs {
                let Some(variant) = item else {
                    continue;
                };
                if let Some(p) = prev
                    && registry.compare(Some(p), Some(variant)) != 0
                {
                    index += 1;
                }
                order.insert(variant.clone(), index);
                prev = Some(variant);
            }

            let generation = self.next_cache_generation;
            self.next_cache_generation += 1;
            self.cached_variant_order = Some(CachedVariantOrder {
                generation,
                parsed_count: current_size,
                order,
            });
        }
        let cached = self
            .cached_variant_order
            .as_ref()
            .expect("cached_variant_order was just populated");
        (cached.generation, &cached.order)
    }

    /// 检查候选变体链在当前主题下是否全部可编译（例如 `min-foo:p-1` 在无 `--breakpoint-foo` 时产空规则）。
    fn variant_is_compilable(&self, v: &Variant) -> bool {
        match v {
            Variant::Static { root } => self.variants.get(root).is_some(),
            Variant::Functional { root, .. } if root == "min" || root == "max" => {
                self.variants.resolve_breakpoint_str(v).is_some()
            }
            Variant::Functional { root, .. } if root == "@" || root == "@min" || root == "@max" => {
                self.variants.resolve_container_str(v).is_some()
            }
            Variant::Compound { variant, .. } => self.variant_is_compilable(variant),
            _ => true,
        }
    }

    /// 解析并展开单条候选类名为 [`CompiledCandidate`]。
    ///
    /// 非法变体、未知工具或缺失主题断点（如 `min-foo:p-1`）返回 `None`。
    /// 若变体链含 `before:` 或 `after:` 且工具自身未声明 `content`，按 Tailwind 4.3.5
    /// 语义前置 `content: var(--tw-content)`，以保证 `property_sort` 与 `get_class_order`
    /// 与上游一致。
    pub fn compile_candidate(&mut self, raw: &str) -> Option<CompiledCandidate> {
        let candidate = self.parse_candidate(raw)?;
        if !candidate
            .variants
            .iter()
            .all(|v| self.variant_is_compilable(v))
        {
            return None;
        }
        let mut nodes = compile_utility(
            &self.theme,
            &self.custom_utilities,
            &candidate.utility,
            candidate.important,
        )?;
        if nodes.is_empty() {
            return None;
        }
        // 与 Tailwind 4.3.5 `compileAstNodes` 一致：`property_sort` 必须在变体注入 `content` 之前计算，
        // 避免 `before:[--foo:1]` 被注入的 `content` 污染排序键而与 `before:content-['x']` 倒序。
        let property_sort = compute_property_sort(&nodes);
        if candidate
            .variants
            .iter()
            .any(|v| matches!(v, Variant::Static { root } if root == "before" || root == "after"))
            && !ast_declares_property(&nodes, "content")
        {
            let insert_at = nodes
                .iter()
                .position(|n| !matches!(n, AstNode::AtRoot { .. }))
                .unwrap_or(nodes.len());
            nodes.insert(insert_at, AstNode::decl("content", "var(--tw-content)"));
        }
        Some(CompiledCandidate {
            raw: raw.to_owned(),
            candidate,
            nodes,
            property_sort,
        })
    }

    /// 编译并按 [`CapabilityMatrix`] 校验单条候选类名。
    ///
    /// 若候选携带在 `matrix` 下静态求值为 `false` 的 `@supports` 变体，返回 `Ok(Some(compiled))`
    /// 且将其 `nodes` 静态裁剪为空（[`CompiledCandidate::supports_active`] 返回 `false`），
    /// 与未知类名（`Ok(None)`）及受拒能力（`Err(CapabilityError)`）明确区分。
    ///
    /// # Errors
    ///
    /// 候选编译成功但活动分支违反能力矩阵（例如 `inline-flex`、`m-4`、`before:content-['']`）时
    /// 返回 [`CapabilityError`]；未知类名（如非 Tailwind class hook）返回 `Ok(None)`。
    pub fn compile_checked(
        &mut self,
        raw: &str,
        matrix: CapabilityMatrix,
    ) -> Result<Option<CompiledCandidate>, CapabilityError> {
        let Some(mut compiled) = self.compile_candidate(raw) else {
            return Ok(None);
        };
        compiled.check_capability(matrix)?;
        if matrix.profile() == CapabilityProfile::Current {
            if !compiled.supports_active(matrix) {
                compiled.nodes.clear();
            } else {
                prune_inactive_supports_ast(&mut compiled.nodes, matrix);
            }
        }
        Ok(Some(compiled))
    }

    /// 计算一组候选类名的 Tailwind 4.3.5 级联顺序（对应 `DesignSystem.getClassOrder`）。
    ///
    /// 未知类名或产空规则的候选返回 `None`；有效候选按 `rule-sort.tsv` 排序后给出
    /// 升序名次 `Some(rank)`。
    pub fn get_class_order(&mut self, classes: &[&str]) -> Vec<(String, Option<usize>)> {
        // 1. 编译每个候选（去重后计数决定是否启用 variantOrderMap）
        let mut compiled_map: HashMap<String, CompiledCandidate> = HashMap::new();
        for &raw in classes {
            if !compiled_map.contains_key(raw)
                && let Some(compiled) = self.compile_candidate(raw)
            {
                compiled_map.insert(raw.to_owned(), compiled);
            }
        }

        // 2. 与 `variant-mask` 判定表一致：仅当有效候选数 > 1 时查 variantOrderMap。
        let variant_order_map: Option<HashMap<Variant, usize>> = if compiled_map.len() > 1 {
            Some(self.get_variant_order().1.clone())
        } else {
            None
        };

        // 3. 构造每条有效候选的 RuleSortKey 并排序
        let mut sort_keys: Vec<RuleSortKey> = compiled_map
            .values()
            .map(|c| {
                let mut mask = VariantMask::empty();
                if let Some(ref map) = variant_order_map {
                    for v in &c.candidate.variants {
                        if let Some(&rank) = map.get(v) {
                            mask.set_bit(rank);
                        }
                    }
                }
                RuleSortKey {
                    variant_mask: mask,
                    properties: c.property_sort.clone(),
                    candidate: c.raw.clone(),
                }
            })
            .collect();

        sort_keys.sort_by(compare_rule_sort);

        let ranks: HashMap<&str, usize> = sort_keys
            .iter()
            .enumerate()
            .map(|(idx, key)| (key.candidate.as_str(), idx))
            .collect();

        classes
            .iter()
            .map(|&raw| (raw.to_owned(), ranks.get(raw).copied()))
            .collect()
    }
}
