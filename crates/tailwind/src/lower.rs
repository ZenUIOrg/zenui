//! Tailwind 4.3.5 候选类名到 `zenui-style::cascade::CompiledSheet` 的下沉桥接层。
//!
//! 职责严格单向（`zenui-tailwind` → `zenui-style`）：
//! 1. 经 [`DesignSystem`] 完成变体排位、主题函数展开与可选 [`CapabilityMatrix`] 门禁；
//! 2. 按 Tailwind 4.3.5 `applyVariant` 语义，自顶向下（由外向内）展开每条 [`OrderedEmission`] 的变体链，
//!    在每一步即时剪枝无效展平选择器并强制分支/字节硬上限，精确保留 `before:`/`after:` 的 `content` 归属层级、
//!    `not-*-hover:` De Morgan 双分支、`marker:` 4 规则与相对任意选择器 `& -> *` 替换，
//!    仅按浏览器容错丢弃单条非法展平选择器分支，剥离 `--tw-sort` 并按需提升 `AtRoot` `@property`；
//! 3. 经 [`SheetBuilder::for_lowered_rules`] 写入单调递增的 `rule_order` 与源类名标签，
//!    产出对 `zenui-style` 完全透明的 [`CompiledSheet`]；
//! 4. 委托 `lower_conflicts` 在规范化后的真实选择器模式与排序 `@` 条件下检出确定性的
//!    [`ClassConflictWarning`]（展开同轴简写并静默 `--tw-*` 组合模板、自回退与逻辑/物理对）。

use std::collections::HashMap;
use std::fmt;

use zenui_css::at_rule::{parse_container_query, parse_media_query_list, parse_supports_condition};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::selector::{SelectorProfile, parse_selector_list};
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CompiledSheet, SheetBuilder, SheetParseError,
};

use crate::compile_util::ThemeLookup;
use crate::lower_conflicts::{NormalizedConflictRule, detect_class_conflicts_from_rules};
use crate::lower_selector::{
    MAX_LOWERED_SELECTOR_BYTES, combine_nested_selector, desugar_nested_parent_for_amp,
    has_top_level_combinator, has_top_level_comma, has_unquoted_double_colon,
    prune_dead_selector_branches, strip_amp_for_compound, substitute_amp_checked,
};
use crate::order::{
    AstNode, MAX_CUSTOM_UTILITY_AST_DEPTH, MAX_CUSTOM_UTILITY_AST_NODES, Variant, VariantRegistry,
};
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
    /// 冲突所属变体标签列表（空表示无变体基态）：双方原始变体序列完全一致时保留原序；
    /// 否则（变体顺序不同或等价条件不同拼写，如 `dark:hover:` vs `hover:dark:`、`sm:` vs `min-[40rem]:`）
    /// 返回胜出候选按字典序排序后的变体标签列表。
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
        if let Some(bad) = self.find_over_budget_candidate(classes) {
            return Err(SheetParseError::Parse(format!(
                "custom utility `{bad}` exceeds AST depth ({MAX_CUSTOM_UTILITY_AST_DEPTH}) or node ({MAX_CUSTOM_UTILITY_AST_NODES}) budget"
            )));
        }
        let collected = match self.collect_sorted_emissions_with_thresholds(classes, None) {
            Ok(collected) => collected,
            Err(err) => return Err(SheetParseError::Parse(err.to_string())),
        };
        let (sheet, conflict_rules) = lower_ordered_emissions(
            &collected.ordered,
            &collected.injected_pseudo_content,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
        )?;
        let conflicts = detect_class_conflicts_from_rules(&conflict_rules);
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
        if let Some(bad) = self.find_over_budget_candidate(classes) {
            return Err(SheetParseError::Parse(format!(
                "custom utility `{bad}` exceeds AST depth ({MAX_CUSTOM_UTILITY_AST_DEPTH}) or node ({MAX_CUSTOM_UTILITY_AST_NODES}) budget"
            ))
            .into());
        }
        let collected = self.collect_sorted_emissions_with_thresholds(classes, Some(matrix))?;
        let (sheet, conflict_rules) = lower_ordered_emissions(
            &collected.ordered,
            &collected.injected_pseudo_content,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
        )?;
        let conflicts = detect_class_conflicts_from_rules(&conflict_rules);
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
    /// 是否由选择器样式规则包装（区别于纯 `@media`/`@supports`/`@container` at-rule 变体）。
    is_style_rule: bool,
    /// 是否像 Tailwind 4.3.5 `not-*hover` De Morgan 双分支一样被外层 `& { ... }` 样式规则包裹。
    wraps_in_amp_rule: bool,
}

impl RuleWrapper {
    fn identity() -> Self {
        Self {
            selector: "&".to_owned(),
            at_rules: Vec::new(),
            is_style_rule: false,
            wraps_in_amp_rule: false,
        }
    }
}

#[derive(Clone, Debug)]
enum LowerNode {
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

/// 单次下沉允许处理的最大 AST 嵌套深度（纵深防御）。
const MAX_LOWER_AST_DEPTH: usize = 64;

#[derive(Clone, Debug)]
struct FlattenedCssRule {
    selector: String,
    selector_pattern: String,
    at_rules: Vec<(String, String)>,
    decls: Vec<(String, String, bool)>,
}

/// 单次下沉允许产出的 CSS 规则总上限（防止跨大量候选与变体分支线性放大耗尽内存）。
const MAX_LOWERED_RULES_TOTAL: usize = 65_536;

fn lower_ordered_emissions(
    ordered: &[OrderedEmission],
    injected_flags: &[bool],
    thresholds: &HashMap<String, ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<(CompiledSheet, Vec<NormalizedConflictRule>), SheetParseError> {
    let mut builder = SheetBuilder::for_lowered_rules();
    let mut conflict_rules: Vec<NormalizedConflictRule> = Vec::new();
    let mut next_rule_order = 0u32;

    for (emission_idx, emission) in ordered.iter().enumerate() {
        let injected_content = injected_flags.get(emission_idx).copied().unwrap_or(false);
        let mut strip_once = injected_content;
        let base_nodes = convert_ast_nodes(&emission.nodes, &mut strip_once, &mut builder, 0)?;
        let snap = thresholds.get(&emission.raw);
        let base_selector = format!(".{}", css_escape_ident(&emission.raw));
        let mut pruned_layer_at_rules: Vec<Vec<(String, String)>> = Vec::new();
        let flat_rules = lower_candidate_top_down(
            &emission.raw,
            base_nodes,
            &emission.variants,
            &base_selector,
            snap,
            registry,
            theme,
            &mut pruned_layer_at_rules,
        )?;
        for at_rules in pruned_layer_at_rules {
            record_pruned_outer_layers(&mut builder, at_rules)?;
        }
        if flat_rules.is_empty() {
            continue;
        }

        for mut rule in flat_rules {
            if rule.decls.is_empty() {
                record_pruned_outer_layers(&mut builder, rule.at_rules)?;
                continue;
            }
            // 按浏览器 CSS Nesting 容错与死分支剪枝：过滤非法选择器（如 `::before:hover`）、
            // 空 `:is()` 死分支以及无效/未知 at-rule（如 `not-[@media_only_screen]:` 退化为 `not all`），
            // 同时在跳过规则前登记已合法的外层 `@layer` 前缀以保持层声明顺序，并保持预算与能力门禁为硬错误。
            let Some(live_selector) = prune_dead_selector_branches(&rule.selector) else {
                record_pruned_outer_layers(&mut builder, rule.at_rules)?;
                continue;
            };
            rule.selector = live_selector;
            let live_at_rules = match normalize_or_prune_at_rules(rule.at_rules) {
                NormalizedAtRules::Live(at_rules) => at_rules,
                NormalizedAtRules::Pruned(valid_prefix) => {
                    record_outer_layers(&mut builder, &valid_prefix)?;
                    continue;
                }
            };
            rule.at_rules = live_at_rules;
            if next_rule_order as usize >= MAX_LOWERED_RULES_TOTAL {
                return Err(SheetParseError::Parse(format!(
                    "lowered stylesheet exceeds maximum total rule limit ({MAX_LOWERED_RULES_TOTAL})"
                )));
            }
            let surviving = builder.push_lowered_rule(
                next_rule_order,
                &rule.selector,
                &rule.at_rules,
                &rule.decls,
                Some(&emission.raw),
            )?;
            if surviving.is_empty() {
                continue;
            }
            next_rule_order = next_rule_order.saturating_add(1);
            let surviving_decls: Vec<(String, String, bool)> = surviving
                .into_iter()
                .filter_map(|idx| rule.decls.get(idx).cloned())
                .collect();

            let mut sorted_at = rule.at_rules;
            sorted_at.sort();
            conflict_rules.push(NormalizedConflictRule {
                class_raw: emission.raw.clone(),
                emission_order: emission_idx,
                selector_pattern: rule.selector_pattern,
                sorted_at_rules: sorted_at,
                decls: surviving_decls,
                skip_synthetic_tw_content: injected_content,
            });
        }
    }

    Ok((builder.build(), conflict_rules))
}

fn convert_ast_nodes(
    nodes: &[AstNode],
    strip_injected_content: &mut bool,
    builder: &mut SheetBuilder,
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
                    collect_hoisted_at_root(rn, builder, depth + 1)?;
                }
            }
            AstNode::Rule {
                selector,
                nodes: nested_nodes,
            } => {
                let children =
                    convert_ast_nodes(nested_nodes, strip_injected_content, builder, depth + 1)?;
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
                let children =
                    convert_ast_nodes(nested_nodes, strip_injected_content, builder, depth + 1)?;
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

/// 单个候选下沉阶段允许展开的最大存活分支规则数上限。
const MAX_LOWERED_BRANCHES_PER_CANDIDATE: usize = 256;

#[derive(Clone, Debug)]
struct LoweringState {
    selector: String,
    selector_pattern: String,
    at_rules: Vec<(String, String)>,
    in_css_nesting: bool,
}

fn has_layer_at_rule(at_rules: &[(String, String)]) -> bool {
    at_rules
        .iter()
        .any(|(name, _)| name.trim_ascii().eq_ignore_ascii_case("@layer"))
}

fn push_pruned_layer_at_rules(
    pruned: &mut Vec<Vec<(String, String)>>,
    base: &[(String, String)],
    extra: &[(String, String)],
) {
    if !has_layer_at_rule(base) && !has_layer_at_rule(extra) {
        return;
    }
    let mut combined = base.to_vec();
    combined.extend_from_slice(extra);
    if !pruned.iter().any(|existing| existing == &combined) {
        pruned.push(combined);
    }
}

fn remaining_variants_reject(
    rest: &[Variant],
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<bool, SheetParseError> {
    for rem in rest {
        if !matches!(rem, Variant::Static { root } if (root == "before" || root == "after") && registry.is_builtin_static(root))
            && apply_single_variant(RuleWrapper::identity(), rem, snap, registry, theme)?.is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn record_outer_layers(
    builder: &mut SheetBuilder,
    at_rules: &[(String, String)],
) -> Result<(), SheetParseError> {
    if has_layer_at_rule(at_rules) {
        let _ = builder.push_lowered_rule(0, "*", at_rules, &[], None)?;
    }
    Ok(())
}

fn record_pruned_outer_layers(
    builder: &mut SheetBuilder,
    at_rules: Vec<(String, String)>,
) -> Result<(), SheetParseError> {
    let prefix = match normalize_or_prune_at_rules(at_rules) {
        NormalizedAtRules::Live(v) | NormalizedAtRules::Pruned(v) => v,
    };
    record_outer_layers(builder, &prefix)
}

/// 自顶向下（最外层变体到最内层变体）下沉候选变体栈：
/// 每层立即裁剪产生非法 CSS 选择器的死分支（如 `::marker::marker`、`::before:hover`），
/// 并在存活分支数超 [`MAX_LOWERED_BRANCHES_PER_CANDIDATE`] 或选择器长度超 [`MAX_LOWERED_SELECTOR_BYTES`]
/// 时显式返回 [`SheetParseError`]，避免静默丢失或 OOM。
#[allow(clippy::too_many_arguments)]
fn lower_candidate_top_down(
    raw_candidate: &str,
    mut base_nodes: Vec<LowerNode>,
    variants: &[Variant],
    base_selector: &str,
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
    pruned_layer_at_rules: &mut Vec<Vec<(String, String)>>,
) -> Result<Vec<FlattenedCssRule>, SheetParseError> {
    if base_selector.len() > MAX_LOWERED_SELECTOR_BYTES {
        return Err(SheetParseError::Parse(format!(
            "lowered selector for `{raw_candidate}` exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
        )));
    }
    let mut states = vec![LoweringState {
        selector: base_selector.to_owned(),
        selector_pattern: "&".to_owned(),
        at_rules: Vec::new(),
        in_css_nesting: false,
    }];
    let mut out_rules: Vec<FlattenedCssRule> = Vec::new();

    for (idx, variant) in variants.iter().enumerate() {
        let is_last = idx + 1 == variants.len();
        if let Variant::Static { root } = variant
            && (root == "before" || root == "after")
            && registry.is_builtin_static(root)
        {
            let tpl = if root == "before" {
                "&::before"
            } else {
                "&::after"
            };
            let mut next_states = Vec::with_capacity(states.len());
            for st in states {
                let (next_sel, next_pat) = if st.in_css_nesting {
                    let parent = desugar_nested_parent_for_amp(&st.selector);
                    let sel = substitute_amp_checked(tpl, &parent)?;
                    if parse_selector_list(&sel, SelectorProfile::FullCascade).is_err() {
                        push_pruned_layer_at_rules(pruned_layer_at_rules, &st.at_rules, &[]);
                        continue;
                    }
                    (sel.clone(), sel)
                } else {
                    let sel = substitute_amp_checked(tpl, &st.selector)?;
                    if parse_selector_list(&sel, SelectorProfile::FullCascade).is_err() {
                        push_pruned_layer_at_rules(pruned_layer_at_rules, &st.at_rules, &[]);
                        continue;
                    }
                    let pat = substitute_amp_checked(tpl, &st.selector_pattern)?;
                    (sel, pat)
                };
                if !is_last {
                    if out_rules.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                        return Err(SheetParseError::Parse(format!(
                            "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                        )));
                    }
                    out_rules.push(FlattenedCssRule {
                        selector: next_sel.clone(),
                        selector_pattern: next_pat.clone(),
                        at_rules: st.at_rules.clone(),
                        decls: vec![("content".to_owned(), "var(--tw-content)".to_owned(), false)],
                    });
                }
                next_states.push(LoweringState {
                    selector: next_sel,
                    selector_pattern: next_pat,
                    at_rules: st.at_rules,
                    in_css_nesting: true,
                });
            }
            if is_last && !next_states.is_empty() {
                let mut with_content = Vec::with_capacity(base_nodes.len() + 1);
                with_content.push(LowerNode::Decl {
                    property: "content".to_owned(),
                    value: "var(--tw-content)".to_owned(),
                    important: false,
                });
                with_content.extend(base_nodes);
                base_nodes = with_content;
            }
            states = next_states;
            if states.is_empty() {
                if remaining_variants_reject(&variants[idx + 1..], snap, registry, theme)? {
                    pruned_layer_at_rules.clear();
                    return Ok(Vec::new());
                }
                return Ok(out_rules);
            }
            continue;
        }

        let wrappers =
            apply_single_variant(RuleWrapper::identity(), variant, snap, registry, theme)?;
        if wrappers.is_empty() {
            pruned_layer_at_rules.clear();
            return Ok(Vec::new());
        }

        let mut next_states = Vec::new();
        for st in &states {
            for w in &wrappers {
                let (next_sel, next_pat, next_nesting) = if !w.is_style_rule && !w.wraps_in_amp_rule
                {
                    (
                        st.selector.clone(),
                        st.selector_pattern.clone(),
                        st.in_css_nesting,
                    )
                } else if st.in_css_nesting {
                    // Tailwind 4.3.5 在 `before:`/`after:` 含外层 `content` 声明后，把其余所有样式规则变体
                    // 与工具内部嵌套规则持续置入 CSS 嵌套块内；每层按 CSS Nesting Level 1 剥离父级含伪元素分支
                    //（全含伪元素时退化为 `:is()`），并保留中间死选择器供更深层 `:not(&)` 展开。
                    let parent = desugar_nested_parent_for_amp(&st.selector);
                    let desugared = combine_nested_selector(&parent, &w.selector)?;
                    if parse_selector_list(&desugared, SelectorProfile::FullCascade).is_err() {
                        push_pruned_layer_at_rules(
                            pruned_layer_at_rules,
                            &st.at_rules,
                            &w.at_rules,
                        );
                        continue;
                    }
                    (desugared.clone(), desugared, true)
                } else {
                    let sel = combine_nested_selector(&st.selector, &w.selector)?;
                    if parse_selector_list(&sel, SelectorProfile::FullCascade).is_err() {
                        push_pruned_layer_at_rules(
                            pruned_layer_at_rules,
                            &st.at_rules,
                            &w.at_rules,
                        );
                        continue;
                    }
                    let pat = combine_nested_selector(&st.selector_pattern, &w.selector)?;
                    (sel, pat, false)
                };
                if next_states.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                    return Err(SheetParseError::Parse(format!(
                        "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                    )));
                }
                let mut at_rules = st.at_rules.clone();
                at_rules.extend(w.at_rules.iter().cloned());
                next_states.push(LoweringState {
                    selector: next_sel,
                    selector_pattern: next_pat,
                    at_rules,
                    in_css_nesting: next_nesting,
                });
            }
        }
        states = next_states;
        if states.is_empty() {
            if remaining_variants_reject(&variants[idx + 1..], snap, registry, theme)? {
                pruned_layer_at_rules.clear();
                return Ok(Vec::new());
            }
            return Ok(out_rules);
        }
    }

    for st in states {
        flatten_lower_nodes(
            raw_candidate,
            &base_nodes,
            &st.selector,
            &st.selector_pattern,
            &st.at_rules,
            st.in_css_nesting,
            0,
            &mut out_rules,
            pruned_layer_at_rules,
        )?;
    }
    Ok(out_rules)
}

#[allow(clippy::too_many_arguments)]
fn flatten_lower_nodes(
    raw_candidate: &str,
    nodes: &[LowerNode],
    selector: &str,
    selector_pattern: &str,
    at_rules: &[(String, String)],
    in_css_nesting: bool,
    depth: usize,
    out_rules: &mut Vec<FlattenedCssRule>,
    pruned_layer_at_rules: &mut Vec<Vec<(String, String)>>,
) -> Result<(), SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "candidate `{raw_candidate}` exceeds maximum AST nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    let mut pending_decls: Vec<(String, String, bool)> = Vec::new();
    let flush_pending = |pending: &mut Vec<(String, String, bool)>,
                         out: &mut Vec<FlattenedCssRule>|
     -> Result<(), SheetParseError> {
        if !pending.is_empty() {
            if out.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                return Err(SheetParseError::Parse(format!(
                    "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                )));
            }
            out.push(FlattenedCssRule {
                selector: selector.to_owned(),
                selector_pattern: selector_pattern.to_owned(),
                at_rules: at_rules.to_vec(),
                decls: std::mem::take(pending),
            });
        }
        Ok(())
    };

    for node in nodes {
        match node {
            LowerNode::Decl {
                property,
                value,
                important,
            } => {
                pending_decls.push((property.clone(), value.clone(), *important));
            }
            LowerNode::Rule {
                selector: nested_sel,
                children,
            } => {
                flush_pending(&mut pending_decls, out_rules)?;
                let (combined_sel, combined_pat) = if in_css_nesting {
                    let parent = desugar_nested_parent_for_amp(selector);
                    let desugared = combine_nested_selector(&parent, nested_sel)?;
                    if parse_selector_list(&desugared, SelectorProfile::FullCascade).is_err() {
                        push_pruned_layer_at_rules(pruned_layer_at_rules, at_rules, &[]);
                        continue;
                    }
                    (desugared.clone(), desugared)
                } else {
                    (
                        combine_nested_selector(selector, nested_sel)?,
                        combine_nested_selector(selector_pattern, nested_sel)?,
                    )
                };
                flatten_lower_nodes(
                    raw_candidate,
                    children,
                    &combined_sel,
                    &combined_pat,
                    at_rules,
                    in_css_nesting,
                    depth + 1,
                    out_rules,
                    pruned_layer_at_rules,
                )?;
            }
            LowerNode::AtRule {
                name,
                params,
                children,
            } => {
                flush_pending(&mut pending_decls, out_rules)?;
                let mut child_at = at_rules.to_vec();
                child_at.push((name.clone(), params.clone()));
                flatten_lower_nodes(
                    raw_candidate,
                    children,
                    selector,
                    selector_pattern,
                    &child_at,
                    in_css_nesting,
                    depth + 1,
                    out_rules,
                    pruned_layer_at_rules,
                )?;
            }
        }
    }
    flush_pending(&mut pending_decls, out_rules)?;
    Ok(())
}

fn apply_single_variant(
    mut wrapper: RuleWrapper,
    variant: &Variant,
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if let Some(at) = snap.and_then(|s| s.lowered_at_rule(variant)) {
        wrapper.at_rules.push((at.name.clone(), at.params.clone()));
        return Ok(vec![wrapper]);
    }
    let lookup = VariantThresholdLookup::Registry(registry);
    match lower_variant_at_rule(variant, lookup, Some(theme)) {
        Ok(Some(at)) => {
            wrapper.at_rules.push((at.name, at.params));
            return Ok(vec![wrapper]);
        }
        Ok(None) => {}
        Err(()) => return Ok(Vec::new()),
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
                _ => return Ok(Vec::new()),
            };
            wrapper.selector = substitute_amp_checked(&template, &wrapper.selector)?;
            wrapper.is_style_rule = true;
            Ok(vec![wrapper])
        }
        Variant::Arbitrary { selector, relative } => {
            if *relative || selector.starts_with('@') {
                return Ok(Vec::new());
            }
            // 保留原始任意选择器文本（如 `.a,&`、`&`），由顶层 `combine_nested_selector`
            // 与复合变体 `group`/`peer`/`not`/`has`/`in` 各自按 Tailwind 4.3.5 语义展开。
            wrapper.selector = if wrapper.selector == "&" {
                selector.clone()
            } else {
                combine_nested_selector(&wrapper.selector, selector)?
            };
            wrapper.is_style_rule = true;
            Ok(vec![wrapper])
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
        Variant::Functional { .. } => Ok(Vec::new()),
    }
}

fn apply_static_variant(
    mut wrapper: RuleWrapper,
    root: &str,
    registry: &VariantRegistry,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if let Some(threshold) = registry.static_breakpoint_value(root) {
        wrapper
            .at_rules
            .push(("@media".to_owned(), format!("(width >= {threshold})")));
        return Ok(vec![wrapper]);
    }
    if !registry.is_builtin_static(root) {
        return Ok(vec![wrapper]);
    }
    match root {
        "*" => with_selector(wrapper, ":is(& > *)"),
        "**" => with_selector(wrapper, ":is(& *)"),
        "marker" => {
            // Tailwind 4.3.5 `marker:` 精确顺序发射 4 条规则（含 WebKit `<summary>` 标记伪元素）。
            let templates = [
                "& *::marker",
                "&::marker",
                "& *::-webkit-details-marker",
                "&::-webkit-details-marker",
            ];
            let mut out = Vec::with_capacity(templates.len());
            for tpl in templates {
                out.push(RuleWrapper {
                    selector: substitute_amp_checked(tpl, &wrapper.selector)?,
                    at_rules: wrapper.at_rules.clone(),
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
            }
            Ok(out)
        }
        "selection" => {
            let sel_desc = substitute_amp_checked("& ::selection", &wrapper.selector)?;
            let sel_self = substitute_amp_checked("&::selection", &wrapper.selector)?;
            Ok(vec![
                RuleWrapper {
                    selector: sel_desc,
                    at_rules: wrapper.at_rules.clone(),
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                },
                RuleWrapper {
                    selector: sel_self,
                    at_rules: wrapper.at_rules,
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                },
            ])
        }
        "hover" => {
            wrapper
                .at_rules
                .push(("@media".to_owned(), "(hover: hover)".to_owned()));
            wrapper.selector = substitute_amp_checked("&:hover", &wrapper.selector)?;
            wrapper.is_style_rule = true;
            Ok(vec![wrapper])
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
        "motion-safe" => Ok(with_media(
            wrapper,
            "(prefers-reduced-motion: no-preference)",
        )),
        "motion-reduce" => Ok(with_media(wrapper, "(prefers-reduced-motion: reduce)")),
        "contrast-more" => Ok(with_media(wrapper, "(prefers-contrast: more)")),
        "contrast-less" => Ok(with_media(wrapper, "(prefers-contrast: less)")),
        "portrait" => Ok(with_media(wrapper, "(orientation: portrait)")),
        "landscape" => Ok(with_media(wrapper, "(orientation: landscape)")),
        "dark" => Ok(with_media(wrapper, "(prefers-color-scheme: dark)")),
        "print" => Ok(with_media(wrapper, "print")),
        "forced-colors" => Ok(with_media(wrapper, "(forced-colors: active)")),
        "inverted-colors" => Ok(with_media(wrapper, "(inverted-colors: inverted)")),
        "pointer-none" => Ok(with_media(wrapper, "(pointer: none)")),
        "pointer-coarse" => Ok(with_media(wrapper, "(pointer: coarse)")),
        "pointer-fine" => Ok(with_media(wrapper, "(pointer: fine)")),
        "any-pointer-none" => Ok(with_media(wrapper, "(any-pointer: none)")),
        "any-pointer-coarse" => Ok(with_media(wrapper, "(any-pointer: coarse)")),
        "any-pointer-fine" => Ok(with_media(wrapper, "(any-pointer: fine)")),
        "noscript" => Ok(with_media(wrapper, "(scripting: none)")),
        "starting" => {
            wrapper
                .at_rules
                .push(("@starting-style".to_owned(), String::new()));
            Ok(vec![wrapper])
        }
        _ => Ok(Vec::new()),
    }
}

fn with_selector(
    mut wrapper: RuleWrapper,
    template: &str,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    wrapper.selector = substitute_amp_checked(template, &wrapper.selector)?;
    wrapper.is_style_rule = true;
    Ok(vec![wrapper])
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
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    // `has-[>div>&]` / `in-[>&]` 相对任意选择器中的 `&` 按 Tailwind 4.3.5 替换为 `*`，
    // 绝不把外部候选类名替换进 `:has(...)` / `:where(...)` 内部。
    if let Variant::Arbitrary {
        selector,
        relative: true,
    } = inner
    {
        let inner_cond = strip_amp_for_compound(selector);
        return match root {
            "has" => with_selector(wrapper, &format!("&:has( {inner_cond})")),
            "in" => with_selector(wrapper, &format!(":where({inner_cond}) &")),
            _ => Ok(Vec::new()),
        };
    }

    let inner_wrappers =
        apply_single_variant(RuleWrapper::identity(), inner, None, registry, theme)?;
    if inner_wrappers.is_empty() {
        return Ok(Vec::new());
    }

    match root {
        "not" => apply_not_compound(wrapper, &inner_wrappers),
        "group" | "peer" | "in" | "has"
            if inner_wrappers
                .iter()
                .any(|iw| !iw.is_style_rule || iw.wraps_in_amp_rule) =>
        {
            // Tailwind 4.3.5 `group`/`peer`/`in`/`has` 仅复合纯样式规则内层变体，
            // 拒绝纯 at-rule（如 `not-dark`、`not-md`、`not-supports-[...]`）与 `&` 包装的
            // De Morgan 多分支（如 `not-hover`、`not-group-hover`）。
            Ok(Vec::new())
        }
        "group" => {
            let group_cls = match modifier {
                Some(m) => format!(".{}", css_escape_ident(&format!("group/{m}"))),
                None => ".group".to_owned(),
            };
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let group_sel =
                    substitute_amp_checked(&iw.selector, &format!(":where({group_cls})"))?;
                let group_lhs = if has_top_level_comma(&group_sel) {
                    format!(":is({group_sel})")
                } else {
                    group_sel
                };
                let combined =
                    substitute_amp_checked(&format!(":is({group_lhs} &)"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
            }
            Ok(out)
        }
        "peer" => {
            let peer_cls = match modifier {
                Some(m) => format!(".{}", css_escape_ident(&format!("peer/{m}"))),
                None => ".peer".to_owned(),
            };
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let peer_sel =
                    substitute_amp_checked(&iw.selector, &format!(":where({peer_cls})"))?;
                let peer_lhs = if has_top_level_comma(&peer_sel) {
                    format!(":is({peer_sel})")
                } else {
                    peer_sel
                };
                let combined =
                    substitute_amp_checked(&format!(":is({peer_lhs} ~ &)"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
            }
            Ok(out)
        }
        "in" => {
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let inner_cond = strip_amp_for_compound(&iw.selector);
                let combined =
                    substitute_amp_checked(&format!(":where({inner_cond}) &"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
            }
            Ok(out)
        }
        "has" => {
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let inner_cond = strip_amp_for_compound(&iw.selector);
                let combined =
                    substitute_amp_checked(&format!("&:has({inner_cond})"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                    is_style_rule: true,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
            }
            Ok(out)
        }
        _ => Ok(Vec::new()),
    }
}

fn format_not_inner_cond(selector: &str) -> String {
    let stripped = strip_amp_for_compound(selector);
    let needs_is = !stripped.starts_with(":is(")
        && !stripped.starts_with(":has(")
        && has_top_level_combinator(&stripped);
    if needs_is {
        format!(":is({stripped})")
    } else {
        stripped
    }
}

fn apply_not_compound(
    wrapper: RuleWrapper,
    inner_wrappers: &[RuleWrapper],
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if inner_wrappers.len() != 1 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for iw in inner_wrappers {
        // 不可取反的 at-rule（如 `@starting-style`）与伪元素选择器不得生成 `not-*` 规则。
        if iw
            .at_rules
            .iter()
            .any(|(name, _)| !matches!(name.as_str(), "@media" | "@supports" | "@container"))
            || has_unquoted_double_colon(&iw.selector)
        {
            continue;
        }
        // Tailwind 4.3.5 De Morgan 双分支下沉：凡内层含 `@media (hover: hover)` 的变体
        // （含 `not-hover:`、`not-group-hover:`、`not-peer-hover:`、`not-in-hover:`、`not-has-hover:`），
        // 统一包裹在 `& { ... }` 内产出：
        // 1. `&:not(<inner_cond>)`（剥离 `@media (hover: hover)`）
        // 2. `@media not (hover: hover) { & }`
        if let Some(hover_pos) = iw
            .at_rules
            .iter()
            .position(|(n, p)| n == "@media" && p == "(hover: hover)")
        {
            let mut other_at = wrapper.at_rules.clone();
            for (idx, at) in iw.at_rules.iter().enumerate() {
                if idx != hover_pos {
                    other_at.push(at.clone());
                }
            }
            let inner_cond = format_not_inner_cond(&iw.selector);
            out.push(RuleWrapper {
                selector: substitute_amp_checked(
                    &format!("&:not({inner_cond})"),
                    &wrapper.selector,
                )?,
                at_rules: other_at.clone(),
                is_style_rule: true,
                wraps_in_amp_rule: true,
            });
            let mut neg_at = other_at;
            neg_at.push(("@media".to_owned(), "not (hover: hover)".to_owned()));
            out.push(RuleWrapper {
                selector: wrapper.selector.clone(),
                at_rules: neg_at,
                is_style_rule: true,
                wraps_in_amp_rule: true,
            });
            continue;
        }
        // 纯静态 at-rule 变体（如 `not-dark:`、`not-print:`、`not-motion-reduce:`）。
        if !iw.is_style_rule && iw.at_rules.len() == 1 {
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
                    is_style_rule: wrapper.is_style_rule,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
                continue;
            }
        }
        // 常规选择器取反（如 `not-disabled:`、`not-[.foo]:`、`not-open:`、`not-[&]:`）。
        let inner_cond = format_not_inner_cond(&iw.selector);
        let combined = substitute_amp_checked(&format!("&:not({inner_cond})"), &wrapper.selector)?;
        let mut at_rules = wrapper.at_rules.clone();
        at_rules.extend(iw.at_rules.clone());
        out.push(RuleWrapper {
            selector: combined,
            at_rules,
            is_style_rule: true,
            wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
        });
    }
    Ok(out)
}

fn collect_hoisted_at_root(
    node: &AstNode,
    builder: &mut SheetBuilder,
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
            let prop_name = params.trim_ascii();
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
            // 流式送入 `SheetBuilder::push_lowered_property`，确保先完成语义与初始值校验再决定是否覆盖，
            // 从而使后续非法重复 `@property` 绝不擦除先前已注册的有效自定义属性。
            builder.push_lowered_property(prop_name, &descriptors)?;
        }
        AstNode::AtRoot { nodes } => {
            for child in nodes {
                collect_hoisted_at_root(child, builder, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn is_valid_single_layer_name(tokens: &[zenui_css::lexer::SpannedToken]) -> bool {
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

fn prelude_tokens_safe_and_balanced(tokens: &[zenui_css::lexer::SpannedToken]) -> bool {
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

fn split_media_prelude_top_level<'a>(
    trimmed: &'a str,
    tokens: &[zenui_css::lexer::SpannedToken],
) -> Option<Vec<&'a str>> {
    let mut stack: Vec<u8> = Vec::new();
    let mut parts = Vec::new();
    let mut start = 0usize;
    for tok in tokens {
        if stack.is_empty()
            && matches!(
                tok.token,
                CssToken::Semicolon | CssToken::LeftBrace | CssToken::RightBrace
            )
        {
            return None;
        }
        match &tok.token {
            CssToken::Comma if stack.is_empty() => {
                parts.push(&trimmed[start..tok.span.offset]);
                start = tok.span.offset + tok.span.len;
            }
            CssToken::LeftParen | CssToken::Function(_) => stack.push(b')'),
            CssToken::LeftBracket => stack.push(b']'),
            CssToken::LeftBrace => stack.push(b'}'),
            CssToken::RightParen if stack.last() == Some(&b')') => {
                stack.pop();
            }
            CssToken::RightBracket if stack.last() == Some(&b']') => {
                stack.pop();
            }
            CssToken::RightBrace if stack.last() == Some(&b'}') => {
                stack.pop();
            }
            _ => {}
        }
    }
    parts.push(&trimmed[start..]);
    Some(parts)
}

/// 校验并规范化下沉规则的 at-rule 包装栈：
/// 匹配 Chrome 158 容错语义，将非法/未知 at-rule（如 `not-[@media_only_screen]:`、`[@unknown_foo]:`）
/// 裁剪为死分支，省略空 `@media` 无条件包装，并对逗号分隔 `@media` 列表保留合法分支。
enum NormalizedAtRules {
    Live(Vec<(String, String)>),
    Pruned(Vec<(String, String)>),
}

fn normalize_or_prune_at_rules(at_rules: Vec<(String, String)>) -> NormalizedAtRules {
    let mut out = Vec::with_capacity(at_rules.len());
    for (raw_name, raw_params) in at_rules {
        let Ok(tokens) = tokenize(raw_name.trim_ascii()) else {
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
        let trimmed = raw_params.trim_ascii();
        let Ok(param_tokens) = tokenize(trimmed) else {
            return NormalizedAtRules::Pruned(out);
        };
        let has_non_ws_params = param_tokens
            .iter()
            .any(|t| !matches!(t.token, CssToken::Whitespace));
        match lower.as_str() {
            "media" => {
                if !has_non_ws_params {
                    continue;
                }
                let Some(segments) = split_media_prelude_top_level(trimmed, &param_tokens) else {
                    return NormalizedAtRules::Pruned(out);
                };
                let mut valid_queries = Vec::new();
                for seg in segments {
                    let q = seg.trim_ascii();
                    if q.is_empty() {
                        continue;
                    }
                    if let Ok(q_tokens) = tokenize(q)
                        && prelude_tokens_safe_and_balanced(&q_tokens)
                        && parse_media_query_list(q, SelectorProfile::FullCascade).is_ok()
                    {
                        valid_queries.push(q);
                    }
                }
                if valid_queries.is_empty() {
                    return NormalizedAtRules::Pruned(out);
                }
                out.push(("@media".to_owned(), valid_queries.join(", ")));
            }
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
                    || parse_container_query(trimmed, SelectorProfile::FullCascade).is_err()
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

#[cfg(test)]
#[path = "lower_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lower_extra_tests.rs"]
mod extra_tests;
