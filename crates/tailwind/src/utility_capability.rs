//! Tailwind 候选变体链与 AST 节点的能力矩阵校验与 `@supports` 静态裁剪。

use std::borrow::Cow;

use zenui_css::at_rule::{
    ContainerCondition, MediaCondition, parse_container_query, parse_media_query_list,
    parse_supports_condition,
};
use zenui_css::lexer::{CssToken, tokenize, trim_css_ascii_ws};
use zenui_css::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SelectorProfile, SimpleSelector,
    parse_selector_list, parse_selector_list_unforgiving,
};
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus,
};

use crate::order::{
    AstNode, Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind,
};
use crate::utility_capability_slots::{
    AtRuleVariantSource, check_tailwind_internal_prop, format_arbitrary_at_rule_qe,
    has_forbidden_prelude_tokens, has_unbalanced_or_top_level_semi,
    normalize_arbitrary_variant_for_check, unwrap_compound_arbitrary_selector,
};
pub(crate) use crate::utility_capability_slots::{
    LoweredVariantAtRule, check_utility_data_type_hints, format_data_or_aria_attr_selector,
    format_raw_supports_for_expansion, lower_variant_at_rule, split_at_rule_qe,
};

#[derive(Clone, Copy, Default)]
pub(crate) struct VariantCtx {
    pub(crate) in_has: bool,
    pub(crate) in_not: bool,
    pub(crate) not_depth: usize,
    pub(crate) in_selector_compound: bool,
}

fn unsupported(
    target: impl Into<String>,
    reason: &'static str,
    suggestion: &'static str,
) -> CapabilityError {
    CapabilityError::new(target, CapabilityStatus::Unsupported { reason, suggestion })
}

/// 候选编译期从 `VariantRegistry` 与下沉管线捕获的命名断点、容器查询阈值、自定义静态变体与
/// 按 `Variant` 键控的下沉 at-rule 快照，使独立的 `CompiledCandidate::check_capability`
/// 与 `DesignSystem::compile_checked` 走同一套闭默认（fail-closed）校验路径。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResolvedVariantThresholds {
    /// `min-*`/`max-*` 引用的主题 `--breakpoint-*` 阈值（不授予同名静态变体断点身份）。
    theme_breakpoints: Vec<(String, String)>,
    /// 经注册顺序胜出的静态断点变体（`VariantOwner::ThemeBreakpoint`）。
    static_breakpoints: Vec<(String, String)>,
    /// 经 `register_static_variant` 覆写/新增的自定义静态变体名。
    custom_statics: Vec<String>,
    containers: Vec<(String, String)>,
    /// 按展示展开后的源 `Variant` 绑定的下沉 at-rule 快照，避免下标错位命中陈旧快照。
    lowered_at_rules: Vec<(Variant, LoweredVariantAtRule)>,
}

impl ResolvedVariantThresholds {
    pub(crate) fn collect_from(
        variants: &[Variant],
        registry: &VariantRegistry,
        lowered_at_rules: Vec<Option<LoweredVariantAtRule>>,
    ) -> Self {
        if variants.len() != lowered_at_rules.len() {
            return Self::default();
        }
        let mut bound = Vec::new();
        for (variant, lowered) in variants.iter().zip(lowered_at_rules) {
            if let Some(at) = lowered
                && !bound.iter().any(|(v, _)| v == variant)
            {
                bound.push((variant.clone(), at));
            }
        }
        let mut out = Self {
            lowered_at_rules: bound,
            ..Self::default()
        };
        for variant in variants {
            out.collect_variant(variant, registry);
        }
        out
    }

    pub(crate) fn lowered_at_rule(&self, variant: &Variant) -> Option<&LoweredVariantAtRule> {
        self.lowered_at_rules
            .iter()
            .find_map(|(origin, at)| (origin == variant).then_some(at))
    }

    fn collect_variant(&mut self, variant: &Variant, registry: &VariantRegistry) {
        match variant {
            Variant::Static { root } => {
                if let Some(val) = registry.static_breakpoint_value(root) {
                    if !self.static_breakpoints.iter().any(|(k, _)| k == root) {
                        self.static_breakpoints.push((root.clone(), val.to_owned()));
                    }
                } else if registry.is_custom_static(root)
                    && !self.custom_statics.iter().any(|k| k == root)
                {
                    self.custom_statics.push(root.clone());
                }
            }
            Variant::Functional {
                root,
                value: Some(val),
                ..
            } if (root == "min" || root == "max") && val.kind == VariantValueKind::Named => {
                if let Some(threshold) = registry.breakpoint_value(&val.value)
                    && !self.theme_breakpoints.iter().any(|(k, _)| k == &val.value)
                {
                    self.theme_breakpoints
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
        self.theme_breakpoints
            .iter()
            .find_map(|(k, v)| (k == key).then_some(v.as_str()))
    }

    pub(crate) fn static_breakpoint_value(&self, key: &str) -> Option<&str> {
        self.static_breakpoints
            .iter()
            .find_map(|(k, v)| (k == key).then_some(v.as_str()))
    }

    pub(crate) fn is_custom_static(&self, key: &str) -> bool {
        self.custom_statics.iter().any(|k| k == key)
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
    pub(crate) fn breakpoint_value(self, key: &str) -> Option<&'a str> {
        match self {
            Self::Registry(reg) => reg.breakpoint_value(key),
            Self::Snapshot(snap) => snap.breakpoint_value(key),
        }
    }

    pub(crate) fn static_breakpoint_value(self, key: &str) -> Option<&'a str> {
        match self {
            Self::Registry(reg) => reg.static_breakpoint_value(key),
            Self::Snapshot(snap) => snap.static_breakpoint_value(key),
        }
    }

    pub(crate) fn is_custom_static(self, key: &str) -> bool {
        match self {
            Self::Registry(reg) => reg.is_custom_static(key),
            Self::Snapshot(snap) => snap.is_custom_static(key),
        }
    }

    pub(crate) fn is_builtin_static(self, key: &str) -> bool {
        match self {
            Self::Registry(reg) => reg.is_builtin_static(key),
            Self::Snapshot(snap) => {
                snap.static_breakpoint_value(key).is_none()
                    && !snap.is_custom_static(key)
                    && crate::tables::variant_order::get(key).is_some_and(|v| {
                        v.kind == crate::tables::variant_order::VariantKind::Static
                            && v.theme.is_none()
                    })
            }
        }
    }

    pub(crate) fn container_value(self, key: &str) -> Option<&'a str> {
        match self {
            Self::Registry(reg) => reg.container_value(key),
            Self::Snapshot(snap) => snap.container_value(key),
        }
    }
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
    let params = trim_css_ascii_ws(&raw[first.span.offset + first.span.len..]);
    Ok((kw.to_ascii_lowercase(), params))
}

fn is_static_at_rule_variant_name(root: &str, lookup: VariantThresholdLookup<'_>) -> bool {
    if lookup.static_breakpoint_value(root).is_some() {
        return true;
    }
    lookup.is_builtin_static(root)
        && matches!(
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
        )
}

/// 判断变体或其嵌套内层是否为 at-rule 条件（字节 0 为 `'@'` 的任意 at-rule、
/// 断点或媒体/容器/`supports` 变体），用于阻止 `group-*`/`peer-*`/`has-*`/`in-*` 包裹非选择器条件。
pub(crate) fn variant_wraps_at_rule(v: &Variant, lookup: VariantThresholdLookup<'_>) -> bool {
    match v {
        Variant::Functional { root, .. } => {
            matches!(
                root.as_str(),
                "supports" | "min" | "max" | "@" | "@min" | "@max"
            )
        }
        Variant::Arbitrary { selector, .. } => selector.starts_with('@'),
        Variant::Static { root } => is_static_at_rule_variant_name(root, lookup),
        Variant::Compound { variant, .. } => variant_wraps_at_rule(variant, lookup),
    }
}

fn lowered_arbitrary_prelude(at: &LoweredVariantAtRule) -> Cow<'_, str> {
    if at.params.is_empty() {
        Cow::Borrowed(at.name.as_str())
    } else {
        Cow::Owned(format!("{} {}", at.name, at.params))
    }
}

/// 校验已完成 `applyVariant` → `not` → `Me()` 下沉后的 `supports-*` 最终前奏。
fn validate_lowered_supports(at: &LoweredVariantAtRule) -> Result<&str, CapabilityError> {
    if at.raw_invalid || crate::ecma::trim_js(&at.params).is_empty() {
        return Err(CapabilityError::new(
            at.label.clone(),
            CapabilityStatus::Unsupported {
                reason: "`supports-*` condition must be non-empty with balanced delimiters and no top-level `;`",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        ));
    }
    let cond_tokens = tokenize(&at.params).map_err(|_| {
        CapabilityError::new(
            at.label.clone(),
            CapabilityStatus::Unsupported {
                reason: "invalid `@supports` condition in `supports-*` variant",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        )
    })?;
    if has_forbidden_prelude_tokens(&cond_tokens) {
        return Err(CapabilityError::new(
            at.label.clone(),
            CapabilityStatus::Unsupported {
                reason: "`supports-*` condition must not contain top-level `{`, `}`, `;`, or unbalanced delimiters",
                suggestion: "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            },
        ));
    }
    let _ = parse_supports_condition(&at.params, SelectorProfile::Restricted).map_err(|_| {
        let (reason, suggestion) = if at.negated {
            (
                "invalid negated `@supports` condition in `not-supports-*` variant",
                "wrap compound conditions in parentheses such as `not-supports-[((display:flex)_and_(color:red))]`",
            )
        } else {
            (
                "invalid `@supports` condition in `supports-*` variant",
                "provide a valid CSS declaration or query such as `supports-[display:flex]`",
            )
        };
        CapabilityError::new(
            at.label.clone(),
            CapabilityStatus::Unsupported { reason, suggestion },
        )
    })?;
    Ok(at.params.as_str())
}

fn eval_lowered_supports(
    at: &LoweredVariantAtRule,
    matrix: CapabilityMatrix,
) -> Result<Option<bool>, CapabilityError> {
    match at.source {
        AtRuleVariantSource::SupportsFunctional => {
            let effective = validate_lowered_supports(at)?;
            Ok(Some(matrix.evaluate_supports_css(effective)?))
        }
        AtRuleVariantSource::Arbitrary => {
            let raw_prelude = lowered_arbitrary_prelude(at);
            let (kw, params) = extract_at_rule_prelude(
                &raw_prelude,
                &at.label,
                "invalid at-rule condition in arbitrary variant",
                "provide a valid `@media`, `@container`, or `@supports` query",
            )?;
            if kw != "supports" {
                return Ok(None);
            }
            let _ =
                parse_supports_condition(params, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        at.label.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "invalid `@supports` condition in arbitrary variant",
                            suggestion: "provide a valid `@supports (...)` query",
                        },
                    )
                })?;
            Ok(Some(matrix.evaluate_supports_css(params)?))
        }
        AtRuleVariantSource::BreakpointMedia | AtRuleVariantSource::ContainerFunctional => Ok(None),
    }
}

/// 按统一 `LoweredVariantAtRule` 快照校验最终下沉后的 `@media`/`@container`/`@supports` 条件。
pub(crate) fn check_lowered_at_rule_capability(
    at: &LoweredVariantAtRule,
    matrix: CapabilityMatrix,
    supports_already_checked: bool,
) -> Result<(), CapabilityError> {
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Ok(());
    }
    match at.source {
        AtRuleVariantSource::SupportsFunctional => {
            if !supports_already_checked {
                let _ = validate_lowered_supports(at)?;
            }
            Ok(())
        }
        AtRuleVariantSource::Arbitrary => {
            let raw_prelude = lowered_arbitrary_prelude(at);
            let (kw, params) = extract_at_rule_prelude(
                &raw_prelude,
                &at.label,
                "arbitrary at-rule variant is not supported in ZenUI",
                "use supported `@media`, `@container`, or `@supports` queries",
            )?;
            if supports_already_checked && kw == "supports" {
                return Ok(());
            }
            check_extracted_at_rule_prelude(
                &kw,
                params,
                &at.label,
                "arbitrary at-rule variant is not supported in ZenUI",
                "use supported `@media`, `@container`, or `@supports` queries",
                matrix,
            )
        }
        AtRuleVariantSource::BreakpointMedia => {
            let reason = "invalid breakpoint length in `@media` variant";
            let suggestion =
                "provide a single static CSS length such as `min-[40rem]` or `max-[640px]`";
            let tokens = tokenize(&at.params).map_err(|_| {
                CapabilityError::new(
                    at.label.clone(),
                    CapabilityStatus::Unsupported { reason, suggestion },
                )
            })?;
            if has_forbidden_prelude_tokens(&tokens) {
                return Err(CapabilityError::new(
                    at.label.clone(),
                    CapabilityStatus::Unsupported { reason, suggestion },
                ));
            }
            let mq =
                parse_media_query_list(&at.params, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        at.label.clone(),
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                })?;
            if mq.queries.len() != 1
                || mq.queries[0].media_type.is_some()
                || mq.queries[0].features.len() != 1
                || !matches!(mq.queries[0].condition, Some(MediaCondition::Feature(_)))
            {
                return Err(CapabilityError::new(
                    at.label.clone(),
                    CapabilityStatus::Unsupported { reason, suggestion },
                ));
            }
            matrix.check_media_query_css(&at.params)
        }
        AtRuleVariantSource::ContainerFunctional => {
            let reason = "invalid container query condition or name";
            let suggestion = "use a single valid container name and static CSS length such as `@md/card` or `@[30rem]`";
            let tokens = tokenize(&at.params).map_err(|_| {
                CapabilityError::new(
                    at.label.clone(),
                    CapabilityStatus::Unsupported { reason, suggestion },
                )
            })?;
            if has_forbidden_prelude_tokens(&tokens) {
                return Err(CapabilityError::new(
                    at.label.clone(),
                    CapabilityStatus::Unsupported { reason, suggestion },
                ));
            }
            let cq =
                parse_container_query(&at.params, SelectorProfile::Restricted).map_err(|_| {
                    CapabilityError::new(
                        at.label.clone(),
                        CapabilityStatus::Unsupported { reason, suggestion },
                    )
                })?;
            // 此分支仅约束结构化 `@*`/`@min-*`/`@max-*` 功能变体（含外层 `not-@*`，取反记在 `cq.negated`），
            // 防止修饰符注入额外复合条件；原始 `[@container ...]` 任意复合查询走 `AtRuleVariantSource::Arbitrary`。
            if cq.features.len() != 1
                || !matches!(cq.condition, Some(ContainerCondition::Feature(_)))
            {
                return Err(unsupported(
                    at.label.clone(),
                    "`@*` container variant must resolve to a single container name and single size feature (no injected compound conditions)",
                    suggestion,
                ));
            }
            matrix.check_container_query_css(&at.params)
        }
    }
}

/// 统一校验并静态求值变体链上的 `@supports` 条件。
///
/// - 返回 `Ok(None)`：非 `@supports` 变体；
/// - 返回 `Ok(Some(active))`：合法 `@supports` 变体（已在 `not-*` 外层正确取反）；
/// - 返回 `Err(_)`：语法非法或被 `group`/`peer`/`has`/`in` 包裹的非法 `@supports` 变体。
pub(crate) fn eval_variant_supports(
    variant: &Variant,
    matrix: CapabilityMatrix,
    thresholds: &ResolvedVariantThresholds,
) -> Result<Option<bool>, CapabilityError> {
    if let Some(lowered) = thresholds.lowered_at_rule(variant) {
        return eval_lowered_supports(lowered, matrix);
    }
    eval_variant_supports_fallback(variant, matrix, thresholds)
}

fn eval_variant_supports_fallback(
    variant: &Variant,
    matrix: CapabilityMatrix,
    thresholds: &ResolvedVariantThresholds,
) -> Result<Option<bool>, CapabilityError> {
    let mut cur = variant;
    let mut has_not_modifier = false;
    while let Variant::Compound {
        root,
        variant: inner,
        modifier,
    } = cur
    {
        if root == "not" {
            has_not_modifier |= modifier.is_some();
            cur = inner.as_ref();
            continue;
        }
        let Some(_) = eval_variant_supports_fallback(inner, matrix, thresholds)? else {
            return Ok(None);
        };
        return Err(unsupported(
            format!("{root}-supports"),
            "selector compound variants (`group`, `peer`, `has`, `in`) cannot wrap `@supports` queries",
            "write `supports-[…]:group-hover:…` or `not-supports-[…]:…` instead",
        ));
    }
    match cur {
        Variant::Functional {
            root,
            value,
            modifier,
        } if root == "supports" => {
            if value.is_none() {
                return Err(unsupported(
                    "supports:",
                    "functional variant requires a value",
                    "provide a CSS declaration or `@supports` query such as `supports-[display:flex]`",
                ));
            }
            if modifier.is_some() || has_not_modifier {
                return Err(unsupported(
                    "supports-*",
                    "`supports-*` and `not-supports-*` do not accept a `/modifier`",
                    "remove the `/modifier` suffix from the `supports` variant",
                ));
            }
        }
        Variant::Arbitrary { selector, relative } if selector.starts_with('@') => {
            if *relative {
                return Err(unsupported(
                    format!("[{selector}]"),
                    "relative arbitrary variants cannot contain at-rules",
                    "use a non-relative `[@supports ...]` variant",
                ));
            }
            if has_not_modifier {
                return Err(unsupported(
                    format!("not-[{selector}]"),
                    "`not-*` compound variants do not accept a `/modifier`",
                    "remove the `/modifier` suffix from `not-*`",
                ));
            }
        }
        _ => {}
    }
    let lowered =
        lower_variant_at_rule(variant, VariantThresholdLookup::Snapshot(thresholds), None)
            .map_err(|()| {
                unsupported(
                    "not-*",
                    "variant cannot be wrapped by `not-*`",
                    "place the variant at the outer level or split comma-separated queries",
                )
            })?;
    match lowered {
        Some(at) => eval_lowered_supports(&at, matrix),
        None => Ok(None),
    }
}

pub(crate) fn variant_supports_active(
    variant: &Variant,
    matrix: CapabilityMatrix,
    thresholds: &ResolvedVariantThresholds,
) -> bool {
    eval_variant_supports(variant, matrix, thresholds).is_ok_and(|opt| opt.unwrap_or(true))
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
                    .evaluate_supports_css(trim_css_ascii_ws(params))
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
    if !ctx.in_selector_compound && ctx.not_depth == 0 {
        match lower_variant_at_rule(variant, lookup, None) {
            Ok(Some(lowered)) => return check_lowered_at_rule_capability(&lowered, matrix, false),
            Ok(None) => {}
            Err(()) => {
                // `theme` 为 `None` 时 `lower_variant_at_rule` 仅在 `not-*` 拒绝非 `@media`/`@supports`/`@container` 或逗号前奏时返回 `Err(())`。
                return Err(unsupported(
                    "not-*",
                    "at-rule variant cannot be negated with `not-*`",
                    "use a single `@media`, `@container`, or `@supports` query without commas",
                ));
            }
        }
    }
    match variant {
        Variant::Static { root } => {
            if (ctx.in_selector_compound || ctx.not_depth > 0)
                && lookup.static_breakpoint_value(root).is_some()
                && let Ok(Some(lowered)) = lower_variant_at_rule(variant, lookup, None)
            {
                return check_lowered_at_rule_capability(&lowered, matrix, false);
            }
            if lookup.is_custom_static(root) {
                return Err(unsupported(
                    format!("{root}:"),
                    "unknown or un-snapshotted static variant",
                    "use a supported built-in static variant or compile theme breakpoints through `DesignSystem`",
                ));
            }
            match root.as_str() {
                "*" | "**" if ctx.in_selector_compound || ctx.in_has || ctx.in_not => {
                    Err(unsupported(
                        format!("{root}:"),
                        "child/descendant `*`/`**` combinator variants cannot be wrapped inside compound variants in ZenUI",
                        "place `*:` / `**:` at the outer level without `group-*`/`peer-*`/`in-*`/`has-*`/`not-*`",
                    ))
                }
                "before" | "after" | "placeholder" | "selection" | "first-letter"
                | "first-line" | "marker" | "file" | "backdrop" | "details-content" => {
                    check_pe(matrix, root, &format!("::{root}"))
                }
                "visited" | "target" | "autofill" => Err(unsupported(
                    format!("{root}:"),
                    "browser navigation/autofill variants do not apply in ZenUI",
                    "use `data-*` attributes or supported state variants",
                )),
                "open" => Err(unsupported(
                    "open:",
                    "Tailwind `open:` lowers to `:popover-open` which is outside ZenUI's selector model",
                    "use `data-[state=open]:` or `[&:open]:`",
                )),
                "starting" => Err(CapabilityError::new(
                    "starting:",
                    CapabilityStatus::Deferred {
                        step: "S06",
                        reason: "`@starting-style` entry transitions land in step S06",
                        suggestion: None,
                    },
                )),
                "inverted-colors" | "noscript" | "print" => Err(unsupported(
                    format!("{root}:"),
                    "unsupported `@media` feature in ZenUI",
                    "use supported media variants such as `dark:`, `motion-reduce:`, `contrast-more:`, or breakpoints",
                )),
                _ => {
                    if crate::tables::variant_order::get(root).is_some_and(|v| {
                        v.kind == crate::tables::variant_order::VariantKind::Static
                            && v.theme.is_none()
                    }) {
                        Ok(())
                    } else {
                        Err(unsupported(
                            format!("{root}:"),
                            "unknown or un-snapshotted static variant",
                            "use a supported built-in static variant or compile theme breakpoints through `DesignSystem`",
                        ))
                    }
                }
            }
        }
        Variant::Compound {
            root,
            variant: inner,
            modifier,
        } => {
            if !matches!(root.as_str(), "not" | "group" | "peer" | "in" | "has") {
                return Err(unsupported(
                    format!("{root}-*"),
                    "unknown compound variant root",
                    "use `not-*`, `group-*`, `peer-*`, `in-*`, or `has-*`",
                ));
            }
            if let Some(m) = modifier {
                if !matches!(root.as_str(), "group" | "peer") {
                    return Err(unsupported(
                        format!("{root}-*/{}", m.value),
                        "only `group-*` and `peer-*` compound variants accept a `/modifier`",
                        "place `/modifier` on an inner `group-*`, `peer-*`, or `@*` variant instead",
                    ));
                }
                check_group_peer_modifier(root, &m.value)?;
            }
            if matches!(root.as_str(), "group" | "peer" | "has" | "in")
                && variant_wraps_at_rule(inner, lookup)
            {
                return Err(unsupported(
                    format!("{root}-*"),
                    "selector compound variants (`group`, `peer`, `has`, `in`) cannot wrap at-rule variants (`@media`, `@container`, `@supports`, breakpoints, `dark`, etc.)",
                    "place at-rule variants outside `group-*`/`peer-*`/`has-*`/`in-*` (e.g. `md:group-hover:…`)",
                ));
            }
            if root == "has" && ctx.in_has {
                return Err(unsupported(
                    "has-has-*",
                    "nested `:has()` variants are not supported in CSS or ZenUI",
                    "flatten the `:has()` condition onto a single ancestor",
                ));
            }
            if matches!(root.as_str(), "group" | "peer" | "in") && (ctx.in_has || ctx.in_not) {
                return Err(unsupported(
                    format!("{root}-*"),
                    "combinator variants (`group-*`/`peer-*`/`in-*`) cannot appear inside `has-*` or `not-*` in ZenUI's restricted selector profile",
                    "place `group-*`/`peer-*`/`in-*` outside `has-*` or `not-*`",
                ));
            }
            if crate::utility::variant_cannot_compound(inner, lookup)
                || crate::utility::variant_has_not_over_hover(inner, lookup)
                || crate::utility::not_rejects_comma_at_rule(root, inner)
            {
                return Err(unsupported(
                    format!("{root}-*"),
                    "variant cannot be wrapped by this compound variant",
                    "place the variant at the outer level or split comma-separated queries",
                ));
            }
            if root == "has"
                && let Variant::Arbitrary { selector, .. } = inner.as_ref()
            {
                let inner_sel = unwrap_compound_arbitrary_selector(selector);
                return check_single_pseudo_selector(
                    &format!(":has({inner_sel})"),
                    &format!("has-[{inner_sel}]"),
                    "arbitrary `:has()` variant uses an unsupported selector or combinator in ZenUI",
                    "use supported state pseudo-classes, ZenUI element names, or child/next-sibling combinators",
                    matrix,
                    false,
                );
            }
            if root == "in"
                && let Variant::Arbitrary { selector, .. } = inner.as_ref()
            {
                let inner_sel = unwrap_compound_arbitrary_selector(selector);
                return check_single_pseudo_selector(
                    &format!(":where({inner_sel})"),
                    &format!("in-[{inner_sel}]"),
                    "arbitrary `in-[…]` variant uses an unsupported selector or combinator in ZenUI",
                    "use compound selectors without combinators inside `in-[…]`",
                    matrix,
                    ctx.in_has,
                );
            }
            if root == "not"
                && let Variant::Arbitrary { selector, relative } = inner.as_ref()
            {
                if *relative {
                    return Err(unsupported(
                        format!("not-[{selector}]"),
                        "relative arbitrary variants are only allowed inside `has-*` or `in-*`",
                        "use `has-[…]` or `in-[…]` for relative selectors",
                    ));
                }
                if selector.starts_with('@') {
                    if ctx.in_selector_compound {
                        return Err(unsupported(
                            format!("not-[{selector}]"),
                            "at-rule variants cannot appear inside selector compound variants (`group`, `peer`, `has`, `in`)",
                            "place at-rule variants outside `group-*`/`peer-*`/`has-*`/`in-*`",
                        ));
                    }
                    let Ok(Some(lowered)) = lower_variant_at_rule(variant, lookup, None) else {
                        return Err(unsupported(
                            format!("not-[{selector}]"),
                            "at-rule variant cannot be negated with `not-*`",
                            "use a single `@media`, `@container`, or `@supports` query without commas",
                        ));
                    };
                    return check_lowered_at_rule_capability(&lowered, matrix, false);
                }
                let inner_sel = unwrap_compound_arbitrary_selector(selector);
                return check_single_pseudo_selector(
                    &format!(":not({inner_sel})"),
                    &format!("not-[{inner_sel}]"),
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
            check_variant_capability_ctx(inner, matrix, next_ctx, lookup)
        }
        Variant::Arbitrary { selector, relative } => {
            if *relative {
                return Err(unsupported(
                    format!("[{selector}]"),
                    "relative arbitrary variants are only allowed inside `has-*` or `in-*`",
                    "use `has-[…]` or `in-[…]` for relative selectors",
                ));
            }
            check_arbitrary_variant(selector, matrix, ctx.in_has)
        }
        Variant::Functional {
            root,
            value,
            modifier,
        } => check_functional_variant(
            variant,
            root,
            value.as_ref(),
            modifier.as_ref(),
            matrix,
            lookup,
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

/// 直接按词法流校验单条 at-rule 前奏，拒绝顶层 `{`/`}`/`;` 或未配对分隔符注入，不经字符串拼接合成样式表。
fn check_single_at_rule_prelude(
    raw: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let (kw, params) = extract_at_rule_prelude(raw, label, reason, suggestion)?;
    check_extracted_at_rule_prelude(&kw, params, label, reason, suggestion, matrix)
}

pub(crate) fn check_extracted_at_rule_prelude(
    kw: &str,
    params: &str,
    label: &str,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    match kw {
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
            let _ = parse_media_query_list(params, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
            })?;
            matrix.check_media_query_css(params)
        }
        "container" => {
            let _ = parse_container_query(params, SelectorProfile::Restricted).map_err(|_| {
                CapabilityError::new(label, CapabilityStatus::Unsupported { reason, suggestion })
            })?;
            matrix.check_container_query_css(params)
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

fn check_functional_variant(
    variant: &Variant,
    root: &str,
    value: Option<&VariantValue>,
    modifier: Option<&VariantModifier>,
    matrix: CapabilityMatrix,
    lookup: VariantThresholdLookup<'_>,
) -> Result<(), CapabilityError> {
    let Some(val) = value else {
        return Err(unsupported(
            format!("{root}:"),
            "functional variant requires a value",
            "provide a valid named or arbitrary value",
        ));
    };
    if let Some(m) = modifier
        && !matches!(root, "@" | "@min" | "@max")
    {
        return Err(unsupported(
            format!("{root}-*/{}", m.value),
            "only `@`/`@min`/`@max` functional variants accept a `/modifier`",
            "remove the `/modifier` suffix from this functional variant",
        ));
    }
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
            if val.kind == VariantValueKind::Named && lookup.breakpoint_value(&val.value).is_none()
            {
                return Err(unsupported(
                    label,
                    "unresolved theme breakpoint in `min-*`/`max-*` variant",
                    "define `--breakpoint-*` in theme or use an arbitrary length such as `min-[40rem]`",
                ));
            }
            let Ok(Some(lowered)) = lower_variant_at_rule(variant, lookup, None) else {
                return Err(unsupported(
                    label,
                    "invalid breakpoint length in `min-*`/`max-*` variant",
                    "provide a single static CSS length such as `min-[40rem]` or `max-[640px]`",
                ));
            };
            check_lowered_at_rule_capability(&lowered, matrix, false)
        }
        "@" | "@min" | "@max" => {
            if val.kind == VariantValueKind::Named && lookup.container_value(&val.value).is_none() {
                return Err(unsupported(
                    label,
                    "unresolved theme container threshold in `@*` variant",
                    "define `--container-*` in theme or use an arbitrary length such as `@[30rem]`",
                ));
            }
            let Ok(Some(lowered)) = lower_variant_at_rule(variant, lookup, None) else {
                return Err(unsupported(
                    label,
                    "invalid container query condition or name",
                    "use a single valid container name and static CSS length such as `@md/card` or `@[30rem]`",
                ));
            };
            check_lowered_at_rule_capability(&lowered, matrix, false)
        }
        "supports" => {
            let Ok(Some(lowered)) = lower_variant_at_rule(variant, lookup, None) else {
                return Err(unsupported(
                    label,
                    "invalid `@supports` condition in `supports-*` variant",
                    "provide a valid CSS declaration or query such as `supports-[display:flex]`",
                ));
            };
            check_lowered_at_rule_capability(&lowered, matrix, false)
        }
        "data" | "aria" => {
            let wrapped = format_data_or_aria_attr_selector(root, val);
            let list =
                parse_selector_list(&wrapped, SelectorProfile::Restricted).map_err(|_| {
                    unsupported(
                        label.clone(),
                        "unsupported attribute selector in `data-*`/`aria-*` variant",
                        "use presence `[data-open]` or `=`, `~=`, `^=`, `$=`, `*=` matchers",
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
                return Err(unsupported(
                    label,
                    "unsupported attribute selector in `data-*`/`aria-*` variant",
                    "provide a single attribute name or `name=value` condition",
                ));
            }
            matrix.check_selector_css(&wrapped, false)
        }
        _ => Err(unsupported(
            label,
            "unsupported functional variant in ZenUI",
            "use supported state, data/aria, nth, supports, breakpoint, or container variants",
        )),
    }
}

fn check_arbitrary_variant(
    selector: &str,
    matrix: CapabilityMatrix,
    in_has: bool,
) -> Result<(), CapabilityError> {
    let trimmed = normalize_arbitrary_variant_for_check(trim_css_ascii_ws(selector));
    if trimmed.is_empty() {
        return Err(CapabilityError::new(
            format!("[{selector}]"),
            CapabilityStatus::Unsupported {
                reason: "empty arbitrary variant selector",
                suggestion: "provide a non-empty selector or at-rule condition",
            },
        ));
    }
    if let Some(raw_prelude) = format_arbitrary_at_rule_qe(selector) {
        return check_single_at_rule_prelude(
            &raw_prelude,
            &format!("[{selector}]"),
            "arbitrary at-rule variant is not supported in ZenUI",
            "use supported `@media`, `@container`, or `@supports` queries",
            matrix,
        );
    }

    matrix.check_selector_css(&trimmed, true)?;
    if in_has {
        let list = if matrix.profile() == CapabilityProfile::Current {
            parse_selector_list_unforgiving(&trimmed, SelectorProfile::FullCascade)
        } else {
            parse_selector_list(&trimmed, SelectorProfile::FullCascade)
        }
        .map_err(|_| {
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
            PseudoClass::Not(items)
            | PseudoClass::Is(items)
            | PseudoClass::Where(items)
            | PseudoClass::NthChildOf(_, items)
            | PseudoClass::NthLastChildOf(_, items),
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
                    let params_trimmed = trim_css_ascii_ws(params);
                    parse_supports_condition(params_trimmed, SelectorProfile::Restricted).map_err(
                        |_| {
                            CapabilityError::new(
                                format!("{name} {params}"),
                                CapabilityStatus::Unsupported {
                                    reason: "unsupported `@supports` condition emitted by utility",
                                    suggestion: "use a valid `@supports` query",
                                },
                            )
                        },
                    )?;
                    if !matrix.evaluate_supports_css(params_trimmed)? {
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
                    // `@property` 内部是描述符（`syntax`/`inherits`/`initial-value`）而非常规样式声明：
                    // 先校验单标识符前奏/描述符名、禁止 `!important`、拒绝未闭合注释/尾反斜杠/顶层 `;`/失衡括号，
                    // 再交给 Tier-1 样式表门禁校验完整 `@property` 规则，杜绝字符串拼接逃逸。
                    let target = format!("{name} {params}");
                    let params_trimmed = trim_css_ascii_ws(params);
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
                                let prop_trimmed = trim_css_ascii_ws(property);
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
                                return Err(unsupported(
                                    target,
                                    "`@property` rule may only contain descriptor declarations",
                                    "declare `syntax`, `inherits`, and optional `initial-value` inside `@property`",
                                ));
                            }
                        }
                    }
                    let css = format!("@property {params_trimmed}  {{ {body}}}");
                    matrix.check_stylesheet_css(&css)?;
                    continue;
                } else {
                    return Err(unsupported(
                        name.clone(),
                        "unsupported at-rule emitted by utility",
                        "use supported `@media`, `@container`, `@supports`, or `@property`",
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
