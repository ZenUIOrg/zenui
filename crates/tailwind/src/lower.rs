//! Tailwind 4.3.5 候选类名到 `zenui-style::cascade::CompiledSheet` 的下沉桥接层。
//!
//! 职责严格单向（`zenui-tailwind` → `zenui-style`）：
//! 1. 经 [`DesignSystem`] 完成变体排位、主题函数展开与可选 [`CapabilityMatrix`] 门禁；
//! 2. 按 Tailwind 4.3.5 `applyVariant` 语义（外层到内层）将每条 [`OrderedEmission`] 的
//!    变体链下沉为真实 CSS 选择器与 `@media`/`@container`/`@supports`/`@starting-style`
//!    条件包裹，剥离内部排序锚点 `--tw-sort`，仅提升本次实际发射的 `AtRoot` `@property`；
//! 3. 经 [`SheetBuilder::for_lowered_rules`] 写入单调递增的 `rule_order` 与源类名标签，
//!    产出对 `zenui-style` 完全透明的 [`CompiledSheet`]；
//! 4. 检测同一元素上相同规范变体集合下的同属性类冲突，产出确定性的
//!    [`ClassConflictWarning`]（自动静默 `--tw-*` 组合模板、自回退与方向相关逻辑/物理对）。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CompiledSheet, SheetBuilder, SheetParseError,
};

use crate::compile_util::ThemeLookup;
use crate::order::{AstNode, Variant, VariantRegistry};
use crate::utility::{DesignSystem, OrderedEmission};
use crate::utility_capability::{
    ResolvedVariantThresholds, VariantThresholdLookup, format_data_or_aria_attr_selector,
    lower_variant_at_rule,
};
use crate::utility_capability_slots::toggle_not_at_rule_prelude;

/// Tailwind 候选下沉到 [`CompiledSheet`] 时的错误类型（Tier-1 稳定错误枚举）。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LowerError {
    /// 候选变体或声明被 [`CapabilityMatrix`] 拒绝。
    Capability(CapabilityError),
    /// 下沉后的 CSS 规则解析或声明驻留失败。
    Parse(SheetParseError),
}

impl From<CapabilityError> for LowerError {
    fn from(err: CapabilityError) -> Self {
        Self::Capability(err)
    }
}

impl From<SheetParseError> for LowerError {
    fn from(err: SheetParseError) -> Self {
        Self::Parse(err)
    }
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capability(err) => write!(f, "{err}"),
            Self::Parse(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LowerError {}

/// 同元素相同变体集合下的类冲突告警。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassConflictWarning {
    /// 发生冲突的标准 CSS 属性或自定义属性名。
    pub property: String,
    /// 在级联顺序中胜出的类名。
    pub winner: String,
    /// 被覆盖的较早类名。
    pub overridden: String,
    /// 双方共同携带的规范排序变体列表（空表示无变体基态）。
    pub variants: Vec<String>,
    /// `overridden` 发射的全部有效声明是否均被其他类覆盖。
    pub completely_shadowed: bool,
}

/// [`DesignSystem::lower_candidates`] / [`DesignSystem::lower_candidates_checked`] 的下沉输出。
#[derive(Clone, Debug)]
pub struct LoweredSheet {
    /// 已排序并携带 `@property` 登记的样式表，可直接交给 `Resolve` 或驻留为 `&'static Sheet`。
    pub sheet: CompiledSheet,
    /// 同变体集合下的类冲突告警（按确定性字典序排列）。
    pub conflicts: Vec<ClassConflictWarning>,
    /// 无法识别为合法 Tailwind 工具的输入类名（如用户自定义 class hook）。
    pub unknown: Vec<String>,
}

/// W3C CSSOM `CSS.escape`（序列化标识符），与 Tailwind 4.3.5 `utils/escape.ts` 完全同构。
pub fn css_escape_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let first_is_dash = raw.starts_with('-');
    let total_chars = raw.chars().count();
    for (idx, ch) in raw.chars().enumerate() {
        match ch {
            '\0' => out.push('\u{FFFD}'),
            '\x01'..='\x1F' | '\x7F' => {
                use std::fmt::Write;
                let _ = write!(out, "\\{:x} ", ch as u32);
            }
            c if (idx == 0 && c.is_ascii_digit())
                || (idx == 1 && first_is_dash && c.is_ascii_digit()) =>
            {
                use std::fmt::Write;
                let _ = write!(out, "\\{:x} ", c as u32);
            }
            '-' if idx == 0 && total_chars == 1 => out.push_str("\\-"),
            c if !c.is_ascii() || c == '-' || c == '_' || c.is_ascii_alphanumeric() => {
                out.push(c);
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

impl DesignSystem {
    /// 将一组候选类名下沉为 [`LoweredSheet`]（全量 Tailwind 4.3.5 语义，不施加 `CURRENT` 限制）。
    ///
    /// # Errors
    ///
    /// 下沉后的 CSS 规则解析或值驻留失败时返回 [`SheetParseError`]。
    pub fn lower_candidates(&mut self, classes: &[&str]) -> Result<LoweredSheet, SheetParseError> {
        let collected = self
            .collect_sorted_emissions_with_thresholds(classes, None)
            .expect("unchecked compilation never returns CapabilityError");
        let sheet = lower_ordered_emissions(
            &collected.ordered,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
        )?;
        let conflicts = detect_class_conflicts(&collected.ordered);
        Ok(LoweredSheet {
            sheet,
            conflicts,
            unknown: collected.unknown,
        })
    }

    /// 先按 [`CapabilityMatrix`] 校验并静态裁剪死 `@supports` 分支，再下沉为 [`LoweredSheet`]。
    ///
    /// 未知类名（如 `card`、`group` 等 class hook）记录在 [`LoweredSheet::unknown`] 中而不报错；
    /// 任一活动候选违反能力矩阵时返回 [`LowerError::Capability`]。
    ///
    /// # Errors
    ///
    /// 候选违反能力矩阵时返回 [`LowerError::Capability`]；样式表构建失败时返回
    /// [`LowerError::Parse`]。
    pub fn lower_candidates_checked(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
    ) -> Result<LoweredSheet, LowerError> {
        let collected = self.collect_sorted_emissions_with_thresholds(classes, Some(matrix))?;
        let sheet = lower_ordered_emissions(
            &collected.ordered,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
        )?;
        let conflicts = detect_class_conflicts(&collected.ordered);
        Ok(LoweredSheet {
            sheet,
            conflicts,
            unknown: collected.unknown,
        })
    }
}

#[derive(Clone, Debug)]
struct RuleWrapper {
    selector: String,
    at_rules: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
struct FlattenedCssRule {
    selector: String,
    at_rules: Vec<(String, String)>,
    decls: Vec<(String, String, bool)>,
}

fn lower_ordered_emissions(
    ordered: &[OrderedEmission],
    thresholds: &HashMap<String, ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<CompiledSheet, SheetParseError> {
    let mut builder = SheetBuilder::for_lowered_rules();
    let mut hoisted_properties: Vec<(String, String)> = Vec::new();
    let mut hoisted_positions: HashMap<String, usize> = HashMap::new();
    let mut next_rule_order = 0u32;

    for emission in ordered {
        let base_selector = format!(".{}", css_escape_ident(&emission.raw));
        let snap = thresholds.get(&emission.raw);
        let wrappers =
            apply_variant_chain(&base_selector, &emission.variants, snap, registry, theme);
        if wrappers.is_empty() {
            continue;
        }
        let mut flat_rules = Vec::new();
        for wrapper in &wrappers {
            flatten_emission_nodes(
                &emission.nodes,
                &wrapper.selector,
                &wrapper.at_rules,
                &mut flat_rules,
                &mut hoisted_properties,
                &mut hoisted_positions,
            );
        }
        for rule in flat_rules {
            if rule.decls.is_empty() {
                continue;
            }
            let css_text = render_css_rule(&rule);
            builder.push_css_rule(next_rule_order, &css_text, Some(&emission.raw))?;
            next_rule_order = next_rule_order.saturating_add(1);
        }
    }

    for (_, prop_css) in hoisted_properties {
        builder.push_property_css(&prop_css)?;
    }

    Ok(builder.build())
}

fn apply_variant_chain(
    base_selector: &str,
    variants: &[Variant],
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Vec<RuleWrapper> {
    // `Candidate::variants` 已按书写顺序（外层到内层）存储，与 Tailwind 4.3.5
    // `compileAstNodes` 从最外层变体依次包裹到最内层（例如 `hover:before:` ->
    // `@media (hover: hover) { .hover\:before\:...:hover::before }`）完全同构。
    let mut current = vec![RuleWrapper {
        selector: base_selector.to_owned(),
        at_rules: Vec::new(),
    }];
    for variant in variants {
        let mut next = Vec::with_capacity(current.len());
        for wrapper in current {
            let applied = apply_single_variant(wrapper, variant, snap, registry, theme);
            next.extend(applied);
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    current
}

fn apply_single_variant(
    mut wrapper: RuleWrapper,
    variant: &Variant,
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Vec<RuleWrapper> {
    if let Some(at) = snap.and_then(|s| s.lowered_at_rule(variant)) {
        wrapper.at_rules.push((at.name.clone(), at.params.clone()));
        return vec![wrapper];
    }
    let lookup = VariantThresholdLookup::Registry(registry);
    if let Ok(Some(at)) = lower_variant_at_rule(variant, lookup, Some(theme)) {
        wrapper.at_rules.push((at.name, at.params));
        return vec![wrapper];
    }

    match variant {
        Variant::Static { root } => apply_static_variant(wrapper, root, registry),
        Variant::Functional {
            root,
            value: Some(val),
            modifier: None,
        } => {
            let template = match root.as_str() {
                "aria" | "data" => format!("&{}", format_data_or_aria_attr_selector(root, val)),
                "nth" => format!("&:nth-child({})", val.value),
                "nth-last" => format!("&:nth-last-child({})", val.value),
                "nth-of-type" => format!("&:nth-of-type({})", val.value),
                "nth-last-of-type" => format!("&:nth-last-of-type({})", val.value),
                _ => return Vec::new(),
            };
            wrapper.selector = substitute_amp(&template, &wrapper.selector);
            vec![wrapper]
        }
        Variant::Arbitrary { selector, relative } => {
            if *relative || selector.starts_with('@') {
                return Vec::new();
            }
            wrapper.selector = substitute_amp(selector, &wrapper.selector);
            vec![wrapper]
        }
        Variant::Compound {
            root,
            variant: inner,
            modifier,
        } => apply_compound_variant(
            wrapper,
            root,
            inner,
            modifier.as_ref().map(|m| m.value.as_str()),
            registry,
            theme,
        ),
        Variant::Functional { .. } => Vec::new(),
    }
}

fn apply_static_variant(
    mut wrapper: RuleWrapper,
    root: &str,
    registry: &VariantRegistry,
) -> Vec<RuleWrapper> {
    if let Some(threshold) = registry.static_breakpoint_value(root) {
        wrapper
            .at_rules
            .push(("@media".to_owned(), format!("(width >= {threshold})")));
        return vec![wrapper];
    }
    if !registry.is_builtin_static(root) {
        return vec![wrapper];
    }
    match root {
        "*" => {
            wrapper.selector = substitute_amp(":is(& > *)", &wrapper.selector);
            vec![wrapper]
        }
        "**" => {
            wrapper.selector = substitute_amp(":is(& *)", &wrapper.selector);
            vec![wrapper]
        }
        "marker" => {
            let sel_desc = substitute_amp("& *::marker", &wrapper.selector);
            let sel_self = substitute_amp("&::marker", &wrapper.selector);
            vec![
                RuleWrapper {
                    selector: sel_desc,
                    at_rules: wrapper.at_rules.clone(),
                },
                RuleWrapper {
                    selector: sel_self,
                    at_rules: wrapper.at_rules,
                },
            ]
        }
        "selection" => {
            let sel_desc = substitute_amp("& ::selection", &wrapper.selector);
            let sel_self = substitute_amp("&::selection", &wrapper.selector);
            vec![
                RuleWrapper {
                    selector: sel_desc,
                    at_rules: wrapper.at_rules.clone(),
                },
                RuleWrapper {
                    selector: sel_self,
                    at_rules: wrapper.at_rules,
                },
            ]
        }
        "hover" => {
            wrapper
                .at_rules
                .push(("@media".to_owned(), "(hover: hover)".to_owned()));
            wrapper.selector = substitute_amp("&:hover", &wrapper.selector);
            vec![wrapper]
        }
        "first-letter" => with_selector(wrapper, "&::first-letter"),
        "first-line" => with_selector(wrapper, "&::first-line"),
        "file" => with_selector(wrapper, "&::file-selector-button"),
        "placeholder" => with_selector(wrapper, "&::placeholder"),
        "backdrop" => with_selector(wrapper, "&::backdrop"),
        "details-content" => with_selector(wrapper, "&::details-content"),
        "before" => with_selector(wrapper, "&::before"),
        "after" => with_selector(wrapper, "&::after"),
        "first" => with_selector(wrapper, "&:first-child"),
        "last" => with_selector(wrapper, "&:last-child"),
        "only" => with_selector(wrapper, "&:only-child"),
        "odd" => with_selector(wrapper, "&:nth-child(odd)"),
        "even" => with_selector(wrapper, "&:nth-child(even)"),
        "first-of-type" => with_selector(wrapper, "&:first-of-type"),
        "last-of-type" => with_selector(wrapper, "&:last-of-type"),
        "only-of-type" => with_selector(wrapper, "&:only-of-type"),
        "visited" => with_selector(wrapper, "&:visited"),
        "target" => with_selector(wrapper, "&:target"),
        "open" => with_selector(wrapper, "&:is([open], :popover-open, :open)"),
        "default" => with_selector(wrapper, "&:default"),
        "checked" => with_selector(wrapper, "&:checked"),
        "indeterminate" => with_selector(wrapper, "&:indeterminate"),
        "placeholder-shown" => with_selector(wrapper, "&:placeholder-shown"),
        "autofill" => with_selector(wrapper, "&:autofill"),
        "optional" => with_selector(wrapper, "&:optional"),
        "required" => with_selector(wrapper, "&:required"),
        "valid" => with_selector(wrapper, "&:valid"),
        "invalid" => with_selector(wrapper, "&:invalid"),
        "user-valid" => with_selector(wrapper, "&:user-valid"),
        "user-invalid" => with_selector(wrapper, "&:user-invalid"),
        "in-range" => with_selector(wrapper, "&:in-range"),
        "out-of-range" => with_selector(wrapper, "&:out-of-range"),
        "read-only" => with_selector(wrapper, "&:read-only"),
        "empty" => with_selector(wrapper, "&:empty"),
        "focus-within" => with_selector(wrapper, "&:focus-within"),
        "focus" => with_selector(wrapper, "&:focus"),
        "focus-visible" => with_selector(wrapper, "&:focus-visible"),
        "active" => with_selector(wrapper, "&:active"),
        "enabled" => with_selector(wrapper, "&:enabled"),
        "disabled" => with_selector(wrapper, "&:disabled"),
        "inert" => with_selector(wrapper, "&:is([inert], [inert] *)"),
        "ltr" => with_selector(wrapper, r#"&:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)"#),
        "rtl" => with_selector(wrapper, r#"&:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#),
        "motion-safe" => with_media(wrapper, "(prefers-reduced-motion: no-preference)"),
        "motion-reduce" => with_media(wrapper, "(prefers-reduced-motion: reduce)"),
        "contrast-more" => with_media(wrapper, "(prefers-contrast: more)"),
        "contrast-less" => with_media(wrapper, "(prefers-contrast: less)"),
        "portrait" => with_media(wrapper, "(orientation: portrait)"),
        "landscape" => with_media(wrapper, "(orientation: landscape)"),
        "dark" => with_media(wrapper, "(prefers-color-scheme: dark)"),
        "print" => with_media(wrapper, "print"),
        "forced-colors" => with_media(wrapper, "(forced-colors: active)"),
        "inverted-colors" => with_media(wrapper, "(inverted-colors: inverted)"),
        "pointer-none" => with_media(wrapper, "(pointer: none)"),
        "pointer-coarse" => with_media(wrapper, "(pointer: coarse)"),
        "pointer-fine" => with_media(wrapper, "(pointer: fine)"),
        "any-pointer-none" => with_media(wrapper, "(any-pointer: none)"),
        "any-pointer-coarse" => with_media(wrapper, "(any-pointer: coarse)"),
        "any-pointer-fine" => with_media(wrapper, "(any-pointer: fine)"),
        "noscript" => with_media(wrapper, "(scripting: none)"),
        "starting" => {
            wrapper
                .at_rules
                .push(("@starting-style".to_owned(), String::new()));
            vec![wrapper]
        }
        _ => Vec::new(),
    }
}

fn with_selector(mut wrapper: RuleWrapper, template: &str) -> Vec<RuleWrapper> {
    wrapper.selector = substitute_amp(template, &wrapper.selector);
    vec![wrapper]
}

fn with_media(mut wrapper: RuleWrapper, query: &str) -> Vec<RuleWrapper> {
    wrapper
        .at_rules
        .push(("@media".to_owned(), query.to_owned()));
    vec![wrapper]
}

fn apply_compound_variant(
    wrapper: RuleWrapper,
    root: &str,
    inner: &Variant,
    modifier: Option<&str>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Vec<RuleWrapper> {
    // `has-[+p]` / `in-[...]` 相对任意选择器不经 `apply_single_variant`（其会拒绝 `relative: true`），
    // 直接按 Tailwind 4.3.5 规则嵌入 `:has( ...)` 或 `:where(...) &`。
    if let Variant::Arbitrary {
        selector,
        relative: true,
    } = inner
    {
        return match root {
            "has" => with_selector(wrapper, &format!("&:has( {selector})")),
            "in" => with_selector(wrapper, &format!(":where({selector}) &")),
            _ => Vec::new(),
        };
    }

    let inner_wrappers = apply_single_variant(
        RuleWrapper {
            selector: "&".to_owned(),
            at_rules: Vec::new(),
        },
        inner,
        None,
        registry,
        theme,
    );
    if inner_wrappers.is_empty() {
        return Vec::new();
    }

    match root {
        "not" => apply_not_compound(wrapper, &inner_wrappers),
        "group" => {
            let group_cls = match modifier {
                Some(m) => format!(".{}", css_escape_ident(&format!("group/{m}"))),
                None => ".group".to_owned(),
            };
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let group_sel = substitute_amp(&iw.selector, &format!(":where({group_cls})"));
                let combined = substitute_amp(&format!(":is({group_sel} &)"), &wrapper.selector);
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            out
        }
        "peer" => {
            let peer_cls = match modifier {
                Some(m) => format!(".{}", css_escape_ident(&format!("peer/{m}"))),
                None => ".peer".to_owned(),
            };
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let peer_sel = substitute_amp(&iw.selector, &format!(":where({peer_cls})"));
                let combined = substitute_amp(&format!(":is({peer_sel} ~ &)"), &wrapper.selector);
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            out
        }
        "in" => {
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let inner_cond = strip_amp_for_compound(&iw.selector);
                let combined =
                    substitute_amp(&format!(":where({inner_cond}) &"), &wrapper.selector);
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            out
        }
        "has" => {
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let inner_cond = strip_amp_for_compound(&iw.selector);
                let combined = substitute_amp(&format!("&:has({inner_cond})"), &wrapper.selector);
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            out
        }
        _ => Vec::new(),
    }
}

fn apply_not_compound(wrapper: RuleWrapper, inner_wrappers: &[RuleWrapper]) -> Vec<RuleWrapper> {
    let mut out = Vec::new();
    for iw in inner_wrappers {
        // Tailwind 4.3.5 `not-hover:` 双分支规则：
        // 1. `&:not(:hover)`（无 `@media (hover: hover)`）
        // 2. `@media not (hover: hover) { & }`
        if iw.selector == "&:hover"
            && iw.at_rules.len() == 1
            && iw.at_rules[0].0 == "@media"
            && iw.at_rules[0].1 == "(hover: hover)"
        {
            out.push(RuleWrapper {
                selector: substitute_amp("&:not(:hover)", &wrapper.selector),
                at_rules: wrapper.at_rules.clone(),
            });
            let mut neg_at = wrapper.at_rules.clone();
            neg_at.push(("@media".to_owned(), "not (hover: hover)".to_owned()));
            out.push(RuleWrapper {
                selector: wrapper.selector.clone(),
                at_rules: neg_at,
            });
            continue;
        }
        // 纯静态 at-rule 变体（如 `not-dark:`、`not-print:`、`not-motion-reduce:`）。
        if iw.selector == "&" && iw.at_rules.len() == 1 {
            let (ref name, ref params) = iw.at_rules[0];
            let kw = match name.as_str() {
                "@media" => Some("media"),
                "@supports" => Some("supports"),
                "@container" => Some("container"),
                _ => None,
            };
            if let Some(kw) = kw {
                let mut neg_at = wrapper.at_rules.clone();
                neg_at.push((name.clone(), toggle_not_at_rule_prelude(kw, params, 1)));
                out.push(RuleWrapper {
                    selector: wrapper.selector.clone(),
                    at_rules: neg_at,
                });
                continue;
            }
        }
        // 常规选择器取反（如 `not-disabled:`、`not-[.foo]:`、`not-open:`）。
        let inner_cond = strip_amp_for_compound(&iw.selector);
        let combined = substitute_amp(&format!("&:not({inner_cond})"), &wrapper.selector);
        let mut at_rules = wrapper.at_rules.clone();
        at_rules.extend(iw.at_rules.clone());
        out.push(RuleWrapper {
            selector: combined,
            at_rules,
        });
    }
    out
}

/// 将模板选择器中引号外的 `&` 替换为 `replacement`（保留引号内字面 `&`）。
fn substitute_amp(template: &str, replacement: &str) -> String {
    if !template.contains('&') {
        return template.to_owned();
    }
    let mut out = String::with_capacity(template.len() + replacement.len());
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in template.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            out.push(ch);
            continue;
        }
        if ch == '&' {
            out.push_str(replacement);
        } else {
            out.push(ch);
        }
    }
    out
}

/// 将用于复合变体内层的选择器（如 `&:hover`、`&:is(.foo)`、`:is(:where(.group):hover &)`）
/// 剥去前导 `&` 或将非前导 `&` 替换为 `*`，与 Tailwind 4.3.5 `replaceAmps` 语义一致。
fn strip_amp_for_compound(selector: &str) -> String {
    if let Some(rest) = selector.strip_prefix('&')
        && !rest.is_empty()
        && !rest.starts_with(char::is_whitespace)
        && !rest.contains('&')
    {
        return rest.to_owned();
    }
    let bytes = selector.as_bytes();
    let mut out = String::with_capacity(selector.len());
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    for (i, ch) in selector.char_indices() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch as u32 == u32::from(q) {
                in_quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch as u8);
            out.push(ch);
            continue;
        }
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let prev_is_compound = i > 0
            && !matches!(
                bytes[i - 1],
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b'('
            );
        let next_is_compound = bytes.get(i + 1).is_some_and(|&b| {
            !matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b')' | b'&'
            )
        });
        if prev_is_compound || !next_is_compound {
            out.push('*');
        }
    }
    out
}

fn flatten_emission_nodes(
    nodes: &[AstNode],
    selector: &str,
    at_rules: &[(String, String)],
    out_rules: &mut Vec<FlattenedCssRule>,
    hoisted_props: &mut Vec<(String, String)>,
    hoisted_positions: &mut HashMap<String, usize>,
) {
    // 按文档原顺序分组收集声明，避免把前导声明与后置嵌套 `@supports` 声明错位合并。
    let mut pending_decls: Vec<(String, String, bool)> = Vec::new();
    let flush_pending = |pending: &mut Vec<(String, String, bool)>,
                         out: &mut Vec<FlattenedCssRule>| {
        if !pending.is_empty() {
            out.push(FlattenedCssRule {
                selector: selector.to_owned(),
                at_rules: at_rules.to_vec(),
                decls: std::mem::take(pending),
            });
        }
    };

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
                pending_decls.push((property.clone(), val.clone(), *important));
            }
            AstNode::Declaration { value: None, .. } => {}
            AstNode::AtRoot { nodes: root_nodes } => {
                for rn in root_nodes {
                    collect_hoisted_at_root(rn, hoisted_props, hoisted_positions);
                }
            }
            AstNode::Rule {
                selector: nested_sel,
                nodes: nested_nodes,
            } => {
                flush_pending(&mut pending_decls, out_rules);
                let combined_sel = if nested_sel.contains('&') {
                    substitute_amp(nested_sel, selector)
                } else {
                    format!("{selector} {nested_sel}")
                };
                flatten_emission_nodes(
                    nested_nodes,
                    &combined_sel,
                    at_rules,
                    out_rules,
                    hoisted_props,
                    hoisted_positions,
                );
            }
            AstNode::AtRule {
                name,
                params,
                nodes: nested_nodes,
            } => {
                flush_pending(&mut pending_decls, out_rules);
                let mut child_at = at_rules.to_vec();
                child_at.push((name.clone(), params.clone()));
                flatten_emission_nodes(
                    nested_nodes,
                    selector,
                    &child_at,
                    out_rules,
                    hoisted_props,
                    hoisted_positions,
                );
            }
        }
    }
    flush_pending(&mut pending_decls, out_rules);
}

fn collect_hoisted_at_root(
    node: &AstNode,
    hoisted_props: &mut Vec<(String, String)>,
    hoisted_positions: &mut HashMap<String, usize>,
) {
    match node {
        AstNode::AtRule {
            name,
            params,
            nodes,
        } if name.eq_ignore_ascii_case("@property") => {
            let prop_name = params.trim().to_owned();
            let mut css = format!("@property {prop_name} {{");
            for decl in nodes {
                if let AstNode::Declaration {
                    property,
                    value: Some(val),
                    ..
                } = decl
                {
                    css.push(' ');
                    css.push_str(property);
                    css.push_str(": ");
                    css.push_str(val);
                    css.push(';');
                }
            }
            css.push_str(" }");
            if let Some(&idx) = hoisted_positions.get(&prop_name) {
                hoisted_props[idx].1 = css;
            } else {
                let idx = hoisted_props.len();
                hoisted_positions.insert(prop_name.clone(), idx);
                hoisted_props.push((prop_name, css));
            }
        }
        AstNode::AtRoot { nodes } => {
            for child in nodes {
                collect_hoisted_at_root(child, hoisted_props, hoisted_positions);
            }
        }
        _ => {}
    }
}

fn render_css_rule(rule: &FlattenedCssRule) -> String {
    let mut css = String::new();
    for (name, params) in &rule.at_rules {
        css.push_str(name);
        if !params.is_empty() {
            css.push(' ');
            css.push_str(params);
        }
        css.push_str(" { ");
    }
    css.push_str(&rule.selector);
    css.push_str(" { ");
    for (prop, val, important) in &rule.decls {
        css.push_str(prop);
        css.push_str(": ");
        css.push_str(val);
        if *important {
            css.push_str(" !important");
        }
        css.push_str("; ");
    }
    css.push('}');
    for _ in &rule.at_rules {
        css.push_str(" }");
    }
    css
}

/// 冲突检测槽位条目（记录单条有效声明在有序发射中的位置与重要性）。
#[derive(Clone, Debug)]
struct ConflictDeclEntry {
    class_raw: String,
    value: String,
    important: bool,
    emission_order: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SlotIdentity {
    nested_sel: String,
    conds: Vec<(String, String)>,
    property: String,
}

struct FlatConflictDecl {
    slot: SlotIdentity,
    value: String,
    important: bool,
}

struct RawConflict {
    variants: Vec<String>,
    property: String,
    winner: String,
    overridden: String,
}

type ClassSlotSetMap = BTreeMap<(Vec<String>, String), BTreeSet<SlotIdentity>>;

fn detect_class_conflicts(ordered: &[OrderedEmission]) -> Vec<ClassConflictWarning> {
    let mut by_slot: BTreeMap<(Vec<String>, SlotIdentity), Vec<ConflictDeclEntry>> =
        BTreeMap::new();
    let mut class_total_slots: ClassSlotSetMap = BTreeMap::new();

    for (order_idx, emission) in ordered.iter().enumerate() {
        let mut canonical_variants = canonical_variant_labels(&emission.raw);
        canonical_variants.sort();
        let mut flat = Vec::new();
        collect_conflict_decls(&emission.nodes, "", &[], &mut flat);
        for decl in flat {
            class_total_slots
                .entry((canonical_variants.clone(), emission.raw.clone()))
                .or_default()
                .insert(decl.slot.clone());
            by_slot
                .entry((canonical_variants.clone(), decl.slot))
                .or_default()
                .push(ConflictDeclEntry {
                    class_raw: emission.raw.clone(),
                    value: decl.value,
                    important: decl.important,
                    emission_order: order_idx,
                });
        }
    }

    let mut raw_conflicts: Vec<RawConflict> = Vec::new();
    let mut shadowed_slots: ClassSlotSetMap = BTreeMap::new();

    for ((variants, slot), entries) in by_slot {
        let mut per_class: Vec<ConflictDeclEntry> = Vec::new();
        for entry in entries {
            if let Some(existing) = per_class
                .iter_mut()
                .find(|e| e.class_raw == entry.class_raw)
            {
                if (entry.important, entry.emission_order)
                    >= (existing.important, existing.emission_order)
                {
                    *existing = entry;
                }
            } else {
                per_class.push(entry);
            }
        }
        if per_class.len() < 2 {
            continue;
        }
        per_class.sort_by_key(|e| (e.important, e.emission_order));
        let winner = per_class.last().expect("len >= 2").clone();
        for loser in &per_class[..per_class.len() - 1] {
            if loser.value == winner.value {
                continue;
            }
            shadowed_slots
                .entry((variants.clone(), loser.class_raw.clone()))
                .or_default()
                .insert(slot.clone());
            raw_conflicts.push(RawConflict {
                variants: variants.clone(),
                property: slot.property.clone(),
                winner: winner.class_raw.clone(),
                overridden: loser.class_raw.clone(),
            });
        }
    }

    let mut warnings: Vec<ClassConflictWarning> = raw_conflicts
        .into_iter()
        .map(|rc| {
            let total = class_total_slots
                .get(&(rc.variants.clone(), rc.overridden.clone()))
                .map_or(0, BTreeSet::len);
            let shadowed = shadowed_slots
                .get(&(rc.variants.clone(), rc.overridden.clone()))
                .map_or(0, BTreeSet::len);
            ClassConflictWarning {
                property: rc.property,
                winner: rc.winner,
                overridden: rc.overridden,
                variants: rc.variants,
                completely_shadowed: total > 0 && shadowed >= total,
            }
        })
        .collect();
    warnings.sort_by(|a, b| {
        (&a.variants, &a.property, &a.overridden, &a.winner).cmp(&(
            &b.variants,
            &b.property,
            &b.overridden,
            &b.winner,
        ))
    });
    warnings.dedup();
    warnings
}

fn canonical_variant_labels(raw: &str) -> Vec<String> {
    let parts = crate::candidate::split_top_level(raw, ':');
    parts[..parts.len().saturating_sub(1)]
        .iter()
        .map(|&s| s.to_owned())
        .collect()
}

fn collect_conflict_decls(
    nodes: &[AstNode],
    nested_sel: &str,
    conds: &[(String, String)],
    out: &mut Vec<FlatConflictDecl>,
) {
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
                out.push(FlatConflictDecl {
                    slot: SlotIdentity {
                        nested_sel: nested_sel.to_owned(),
                        conds: conds.to_vec(),
                        property: property.clone(),
                    },
                    value: val.clone(),
                    important: *important,
                });
            }
            AstNode::Rule {
                selector,
                nodes: children,
            } => {
                let next_sel = if nested_sel.is_empty() {
                    selector.clone()
                } else {
                    format!("{nested_sel} | {selector}")
                };
                collect_conflict_decls(children, &next_sel, conds, out);
            }
            AstNode::AtRule {
                name,
                params,
                nodes: children,
            } => {
                let mut next_conds = conds.to_vec();
                next_conds.push((name.clone(), params.clone()));
                collect_conflict_decls(children, nested_sel, &next_conds, out);
            }
            AstNode::AtRoot { .. } | AstNode::Declaration { value: None, .. } => {}
        }
    }
}

#[cfg(test)]
#[path = "lower_tests.rs"]
mod tests;
