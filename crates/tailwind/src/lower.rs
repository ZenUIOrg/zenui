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

use zenui_css::parser::MAX_BLOCK_DEPTH;
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CompiledSheet, SheetBuilder,
    SheetParseError,
};

use crate::compile_util::ThemeLookup;
use crate::lower_at_rules::{
    BatchBudgetTracker, CandidateLoweringOutcome, FlattenedCssRule, HoistedProperty, LowerNode,
    LoweredEmissionItem, NormalizedAtRules, ast_contains_rule_or_at_rule, convert_ast_nodes,
    flat_ast_within_full_cascade_fast_budget, has_layer_at_rule, normalize_or_prune_at_rules,
    record_outer_layers, record_pruned_outer_layers, validate_lowered_at_rules_for_current,
    validate_lowered_items_for_current, validate_lowered_items_for_full_cascade,
};
use crate::lower_conflicts::{NormalizedConflictRule, detect_class_conflicts_from_rules};
use crate::lower_selector::{
    MAX_LOWERED_SELECTOR_BYTES, combine_nested_selector, desugar_nested_parent_for_amp,
    has_empty_top_level_comma_branch, has_top_level_comma, has_unquoted_double_colon,
    is_valid_lowered_selector, prune_dead_selector_branches, replace_all_amp_checked,
    strip_amp_for_compound, substitute_amp_checked,
};
use crate::order::{
    MAX_CUSTOM_UTILITY_AST_DEPTH, MAX_CUSTOM_UTILITY_AST_NODES, Variant, VariantRegistry,
};
use crate::utility::{CompiledEmission, DesignSystem, OrderedEmission};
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
        match err {
            SheetParseError::Capability(cap) => Self::Capability(cap),
            other => Self::Parse(other),
        }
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
            Err(LowerError::Parse(err)) => return Err(err),
            Err(LowerError::Capability(err)) => return Err(SheetParseError::Capability(err)),
        };
        let (sheet, conflict_rules) = lower_ordered_emissions(
            &collected.ordered,
            &collected.injected_pseudo_content,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
            None,
        )
        .map_err(|err| match err {
            LowerError::Parse(e) => e,
            LowerError::Capability(e) => SheetParseError::Capability(e),
        })?;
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
            Some(matrix),
        )?;
        let conflicts = detect_class_conflicts_from_rules(&conflict_rules);
        Ok(LoweredSheet {
            sheet,
            conflicts,
            unknown: collected.unknown,
        })
    }

    #[cfg(test)]
    pub(crate) fn lower_candidate_debug_css(
        &mut self,
        candidate: &str,
    ) -> Result<String, SheetParseError> {
        let collected = match self.collect_sorted_emissions_with_thresholds(&[candidate], None) {
            Ok(collected) => collected,
            Err(LowerError::Parse(err)) => return Err(err),
            Err(LowerError::Capability(err)) => return Err(SheetParseError::Capability(err)),
        };
        let mut out = String::new();
        for (emission_idx, emission) in collected.ordered.iter().enumerate() {
            let injected_content = collected
                .injected_pseudo_content
                .get(emission_idx)
                .copied()
                .unwrap_or(false);
            let mut strip_once = injected_content;
            let mut pending_props: Vec<HoistedProperty> = Vec::new();
            let base_nodes = convert_ast_nodes(
                &emission.nodes,
                &mut strip_once,
                &mut pending_props,
                None,
                0,
                emission.variants.is_empty(),
            )?;
            let snap = collected.thresholds.get(&emission.raw);
            let base_selector = format!(".{}", css_escape_ident(&emission.raw));
            let CandidateLoweringOutcome::Emitted(items) = lower_candidate_top_down(
                &emission.raw,
                base_nodes,
                &emission.variants,
                &base_selector,
                snap,
                VariantThresholdLookup::Registry(self.variants()),
                Some(self.theme_lookup()),
            )?
            else {
                continue;
            };
            for (prop_name, descriptors) in pending_props {
                out.push_str(&format!("@property {prop_name} {{\n"));
                for (k, v) in descriptors {
                    out.push_str(&format!("  {k}: {v};\n"));
                }
                out.push_str("}\n");
            }
            for item in items {
                let LoweredEmissionItem::Rule(rule) = item else {
                    continue;
                };
                if rule.decls.is_empty() {
                    continue;
                }
                let Some(live_selector) = prune_dead_selector_branches(&rule.selector)? else {
                    continue;
                };
                let NormalizedAtRules::Live(at_rules) = normalize_or_prune_at_rules(rule.at_rules)?
                else {
                    continue;
                };
                for (name, params) in &at_rules {
                    if params.is_empty() {
                        out.push_str(&format!("{name} {{\n"));
                    } else {
                        out.push_str(&format!("{name} {params} {{\n"));
                    }
                }
                out.push_str(&format!("{live_selector} {{\n"));
                for (prop, val, important) in &rule.decls {
                    if *important {
                        out.push_str(&format!("  {prop}: {val} !important;\n"));
                    } else {
                        out.push_str(&format!("  {prop}: {val};\n"));
                    }
                }
                out.push_str("}\n");
                for _ in &at_rules {
                    out.push_str("}\n");
                }
            }
        }
        Ok(out)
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

/// 单次下沉允许处理的最大 AST 嵌套深度（纵深防御）。
pub(crate) const MAX_LOWER_AST_DEPTH: usize = 64;

/// 单次下沉允许产出的 CSS 规则总上限（防止跨大量候选与变体分支线性放大耗尽内存）。
pub(crate) const MAX_LOWERED_RULES_TOTAL: usize = zenui_css::at_rule::MAX_PARSED_RULES_PER_SHEET;

/// 供 `CompiledCandidate::check_capability` 与 `compile_checked` 复用的单一真值源下沉校验：
/// 执行与 `lower_candidates_checked` 相同的 `lower_candidate_top_down` 与 `CURRENT` 闭默认门禁，
/// 从结构上杜绝编译期与下沉期能力判定分叉或静默丢弃死分支。
pub(crate) fn check_lowered_candidate_for_current(
    raw: &str,
    variants: &[Variant],
    emissions: &[CompiledEmission],
    injected_flags: &[bool],
    thresholds: &ResolvedVariantThresholds,
    matrix: CapabilityMatrix,
    mut batch: Option<&mut BatchBudgetTracker>,
) -> Result<(), LowerError> {
    if matrix.profile() != CapabilityProfile::Current {
        return Ok(());
    }
    if variants.is_empty()
        && raw.len().saturating_mul(4).saturating_add(1) <= MAX_LOWERED_SELECTOR_BYTES
        && !emissions
            .iter()
            .any(|e| ast_contains_rule_or_at_rule(&e.nodes))
    {
        if let Some(tracker) = batch {
            tracker.record_flat_current_emissions(emissions)?;
        }
        return Ok(());
    }
    let base_selector = format!(".{}", css_escape_ident(raw));
    let lookup = VariantThresholdLookup::Snapshot(thresholds);
    for (idx, emission) in emissions.iter().enumerate() {
        let mut strip_once = injected_flags.get(idx).copied().unwrap_or(false);
        let mut pending_props = Vec::new();
        let base_nodes = convert_ast_nodes(
            &emission.nodes,
            &mut strip_once,
            &mut pending_props,
            Some(matrix),
            0,
            variants.is_empty(),
        )?;
        let outcome = lower_candidate_top_down(
            raw,
            base_nodes,
            variants,
            &base_selector,
            Some(thresholds),
            lookup,
            None,
        )?;
        validate_lowered_items_for_current(
            raw,
            &pending_props,
            &outcome,
            matrix,
            batch.as_deref_mut(),
        )?;
    }
    Ok(())
}

/// 供 `FULL_CASCADE` 档位下 `check_capability` / `compile_checked` / `compile_candidates_checked`
/// 复用的确定性资源预算校验（覆盖选择器字节、分支数、`@` 深度、`@layer` 名称、`@property` 及声明字节/编码键上限）。
pub(crate) fn check_lowered_candidate_for_full_cascade(
    raw: &str,
    variants: &[Variant],
    emissions: &[CompiledEmission],
    injected_flags: &[bool],
    thresholds: &ResolvedVariantThresholds,
    mut batch: Option<&mut BatchBudgetTracker>,
) -> Result<(), LowerError> {
    if variants.is_empty()
        && raw.len().saturating_mul(4).saturating_add(1) <= MAX_LOWERED_SELECTOR_BYTES
        && emissions
            .iter()
            .all(|e| flat_ast_within_full_cascade_fast_budget(&e.nodes))
    {
        if let Some(tracker) = batch {
            tracker.record_flat_full_cascade_emissions(emissions)?;
        }
        return Ok(());
    }
    let base_selector = format!(".{}", css_escape_ident(raw));
    let lookup = VariantThresholdLookup::Snapshot(thresholds);
    for (idx, emission) in emissions.iter().enumerate() {
        let mut strip_once = injected_flags.get(idx).copied().unwrap_or(false);
        let mut pending_props = Vec::new();
        let base_nodes = convert_ast_nodes(
            &emission.nodes,
            &mut strip_once,
            &mut pending_props,
            None,
            0,
            variants.is_empty(),
        )?;
        let outcome = lower_candidate_top_down(
            raw,
            base_nodes,
            variants,
            &base_selector,
            Some(thresholds),
            lookup,
            None,
        )?;
        validate_lowered_items_for_full_cascade(&pending_props, &outcome, batch.as_deref_mut())?;
    }
    Ok(())
}

fn lower_ordered_emissions(
    ordered: &[OrderedEmission],
    injected_flags: &[bool],
    thresholds: &HashMap<String, ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
    matrix: Option<CapabilityMatrix>,
) -> Result<(CompiledSheet, Vec<NormalizedConflictRule>), LowerError> {
    let mut builder = matrix.map_or_else(
        SheetBuilder::for_lowered_rules,
        SheetBuilder::for_lowered_rules_with_matrix,
    );
    let mut conflict_rules: Vec<NormalizedConflictRule> = Vec::new();
    let mut next_rule_order = 0u32;
    let enforce_current = matrix.filter(|m| m.profile() == CapabilityProfile::Current);
    let lookup = VariantThresholdLookup::Registry(registry);

    for (emission_idx, emission) in ordered.iter().enumerate() {
        let injected_content = injected_flags.get(emission_idx).copied().unwrap_or(false);
        let mut strip_once = injected_content;
        let mut pending_props: Vec<HoistedProperty> = Vec::new();
        let base_nodes = convert_ast_nodes(
            &emission.nodes,
            &mut strip_once,
            &mut pending_props,
            None,
            0,
            emission.variants.is_empty(),
        )?;
        let snap = thresholds.get(&emission.raw);
        let base_selector = format!(".{}", css_escape_ident(&emission.raw));
        let outcome = lower_candidate_top_down(
            &emission.raw,
            base_nodes,
            &emission.variants,
            &base_selector,
            snap,
            lookup,
            Some(theme),
        )?;
        if let Some(current) = enforce_current {
            validate_lowered_items_for_current(
                &emission.raw,
                &pending_props,
                &outcome,
                current,
                None,
            )?;
        }
        let CandidateLoweringOutcome::Emitted(items) = outcome else {
            // Tailwind 在变体应用阶段直接拒绝整个候选时，绝不提交提升的 `@property` 或外层 `@layer`。
            continue;
        };

        // 候选未被拒绝（即便所有规则均因浏览器非法选择器或无效 at-rule 被剪枝），仍按 Tailwind 4.3.5
        // 语义提交该候选依赖的 `@property` 定义（流式校验，非法重复定义绝不擦除已注册项）。
        for (prop_name, descriptors) in pending_props {
            builder.push_lowered_property(&prop_name, &descriptors)?;
        }

        for item in items {
            let mut rule = match item {
                LoweredEmissionItem::DeadSelector { .. } => continue,
                LoweredEmissionItem::EmptyBranch { at_rules, .. }
                | LoweredEmissionItem::PrunedLayers(at_rules) => {
                    if enforce_current.is_none() {
                        record_pruned_outer_layers(&mut builder, at_rules)?;
                    }
                    continue;
                }
                LoweredEmissionItem::Rule(rule) => rule,
            };
            if enforce_current.is_none() && rule.at_rules.len() > MAX_BLOCK_DEPTH {
                return Err(SheetParseError::Parse(format!(
                    "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
                ))
                .into());
            }
            if rule.decls.is_empty() {
                if enforce_current.is_none() {
                    record_pruned_outer_layers(&mut builder, rule.at_rules)?;
                }
                continue;
            }
            if let Some(current) = enforce_current {
                rule.at_rules = validate_lowered_at_rules_for_current(&rule.at_rules, current)?;
            } else {
                // 按浏览器 CSS Nesting 容错与死分支剪枝：过滤非法选择器（如 `::before:hover`）、
                // 空 `:is()` 死分支以及无效/未知 at-rule（如 `not-[@media_only_screen]:` 退化为 `not all`），
                // 同时在跳过规则前登记已合法的外层 `@layer` 前缀以保持层声明顺序，并保持预算与能力门禁为硬错误。
                let Some(live_selector) = prune_dead_selector_branches(&rule.selector)? else {
                    record_pruned_outer_layers(&mut builder, rule.at_rules)?;
                    continue;
                };
                rule.selector = live_selector;
                let live_at_rules = match normalize_or_prune_at_rules(rule.at_rules)? {
                    NormalizedAtRules::Live(at_rules) => at_rules,
                    NormalizedAtRules::Pruned(valid_prefix) => {
                        record_outer_layers(&mut builder, &valid_prefix)?;
                        continue;
                    }
                };
                rule.at_rules = live_at_rules;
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

/// 单个候选下沉阶段允许展开的最大存活分支规则数上限。
const MAX_LOWERED_BRANCHES_PER_CANDIDATE: usize = 256;

#[derive(Clone, Debug)]
struct LoweringState {
    selector: String,
    selector_pattern: String,
    at_rules: Vec<(String, String)>,
    in_css_nesting: bool,
    dead_selector: bool,
}

fn push_pruned_layer_item(
    items: &mut Vec<LoweredEmissionItem>,
    base: &[(String, String)],
    extra: &[(String, String)],
) {
    if !has_layer_at_rule(base) && !has_layer_at_rule(extra) {
        return;
    }
    let mut combined = base.to_vec();
    combined.extend_from_slice(extra);
    if !matches!(items.last(), Some(LoweredEmissionItem::PrunedLayers(prev)) if prev == &combined) {
        items.push(LoweredEmissionItem::PrunedLayers(combined));
    }
}

fn push_dead_selector_state(
    next_states: &mut Vec<LoweringState>,
    at_rules: Vec<(String, String)>,
    selector: String,
    raw_candidate: &str,
) -> Result<(), SheetParseError> {
    if next_states
        .iter()
        .any(|s| s.dead_selector && s.at_rules == at_rules)
    {
        return Ok(());
    }
    if next_states.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
        return Err(SheetParseError::Parse(format!(
            "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
        )));
    }
    next_states.push(LoweringState {
        selector,
        selector_pattern: String::new(),
        at_rules,
        in_css_nesting: false,
        dead_selector: true,
    });
    Ok(())
}

fn remaining_variants_reject(
    rest: &[Variant],
    snap: Option<&ResolvedVariantThresholds>,
    lookup: VariantThresholdLookup<'_>,
    theme: Option<&ThemeLookup>,
) -> Result<bool, SheetParseError> {
    for rem in rest {
        if !matches!(rem, Variant::Static { root } if (root == "before" || root == "after") && lookup.is_builtin_static(root))
            && apply_single_variant(RuleWrapper::identity(), rem, snap, lookup, theme)?.is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 自顶向下（最外层变体到最内层变体）下沉候选变体栈：
/// 在非 CSS 嵌套层保留失效选择器状态以继续收集外层提升的 at-rule（如 `@layer`/`@media`/`@supports`），
/// 一旦进入 `before:`/`after:` 嵌套则按 CSS Nesting 容错就地剪枝并在 AST 源码顺序内发出层序标记；
/// 存活分支数超 [`MAX_LOWERED_BRANCHES_PER_CANDIDATE`] 或选择器长度超 [`MAX_LOWERED_SELECTOR_BYTES`]
/// 时显式返回 [`SheetParseError`]。
#[allow(clippy::too_many_arguments)]
fn lower_candidate_top_down(
    raw_candidate: &str,
    mut base_nodes: Vec<LowerNode>,
    variants: &[Variant],
    base_selector: &str,
    snap: Option<&ResolvedVariantThresholds>,
    lookup: VariantThresholdLookup<'_>,
    theme: Option<&ThemeLookup>,
) -> Result<CandidateLoweringOutcome, SheetParseError> {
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
        dead_selector: false,
    }];
    let mut items: Vec<LoweredEmissionItem> = Vec::new();
    let mut emitted_rules = 0usize;

    for (idx, variant) in variants.iter().enumerate() {
        let is_last = idx + 1 == variants.len();
        if let Variant::Static { root } = variant
            && (root == "before" || root == "after")
            && lookup.is_builtin_static(root)
        {
            let tpl = if root == "before" {
                "&::before"
            } else {
                "&::after"
            };
            let mut next_states = Vec::with_capacity(states.len());
            for st in states {
                if st.dead_selector {
                    // 进入 `before:`/`after:` 规则块后，`content: var(--tw-content)` 阻止后续嵌套 `@layer`
                    // 提升出失效样式规则，故此处立即提交此前累积的外层 `@layer` 并丢弃该死状态。
                    items.push(LoweredEmissionItem::DeadSelector {
                        selector: st.selector,
                    });
                    push_pruned_layer_item(&mut items, &st.at_rules, &[]);
                    continue;
                }
                let (next_sel, next_pat) = if st.in_css_nesting {
                    let parent = desugar_nested_parent_for_amp(&st.selector)?;
                    let sel = substitute_amp_checked(tpl, &parent)?;
                    if !is_valid_lowered_selector(&sel)? {
                        items.push(LoweredEmissionItem::DeadSelector { selector: sel });
                        push_pruned_layer_item(&mut items, &st.at_rules, &[]);
                        continue;
                    }
                    (sel.clone(), sel)
                } else {
                    let sel = substitute_amp_checked(tpl, &st.selector)?;
                    if !is_valid_lowered_selector(&sel)? {
                        items.push(LoweredEmissionItem::DeadSelector { selector: sel });
                        push_pruned_layer_item(&mut items, &st.at_rules, &[]);
                        continue;
                    }
                    let pat = substitute_amp_checked(tpl, &st.selector_pattern)?;
                    (sel, pat)
                };
                if !is_last {
                    if emitted_rules >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                        return Err(SheetParseError::Parse(format!(
                            "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                        )));
                    }
                    emitted_rules += 1;
                    items.push(LoweredEmissionItem::Rule(FlattenedCssRule {
                        selector: next_sel.clone(),
                        selector_pattern: next_pat.clone(),
                        at_rules: st.at_rules.clone(),
                        decls: vec![("content".to_owned(), "var(--tw-content)".to_owned(), false)],
                    }));
                }
                next_states.push(LoweringState {
                    selector: next_sel,
                    selector_pattern: next_pat,
                    at_rules: st.at_rules,
                    in_css_nesting: true,
                    dead_selector: false,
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
                if remaining_variants_reject(&variants[idx + 1..], snap, lookup, theme)? {
                    return Ok(CandidateLoweringOutcome::Rejected);
                }
                return Ok(CandidateLoweringOutcome::Emitted(items));
            }
            continue;
        }

        let wrappers = apply_single_variant(RuleWrapper::identity(), variant, snap, lookup, theme)?;
        if wrappers.is_empty() {
            return Ok(CandidateLoweringOutcome::Rejected);
        }

        let mut next_states = Vec::new();
        for st in &states {
            for w in &wrappers {
                if st.dead_selector {
                    let mut at_rules = st.at_rules.clone();
                    at_rules.extend(w.at_rules.iter().cloned());
                    push_dead_selector_state(
                        &mut next_states,
                        at_rules,
                        st.selector.clone(),
                        raw_candidate,
                    )?;
                    continue;
                }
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
                    //（全含伪元素时退化为 `:is()`），并保留中间死选择器供更深层 `:not(&)` 展开；
                    // 若嵌套选择器自身含空顶层逗号分支（如 `&.a,`），浏览器整条丢弃该嵌套规则。
                    if has_empty_top_level_comma_branch(&w.selector) {
                        items.push(LoweredEmissionItem::DeadSelector {
                            selector: w.selector.clone(),
                        });
                        push_pruned_layer_item(&mut items, &st.at_rules, &w.at_rules);
                        continue;
                    }
                    let parent = desugar_nested_parent_for_amp(&st.selector)?;
                    let desugared = combine_nested_selector(&parent, &w.selector)?;
                    if !is_valid_lowered_selector(&desugared)? {
                        items.push(LoweredEmissionItem::DeadSelector {
                            selector: desugared,
                        });
                        push_pruned_layer_item(&mut items, &st.at_rules, &w.at_rules);
                        continue;
                    }
                    (desugared.clone(), desugared, true)
                } else {
                    let sel = combine_nested_selector(&st.selector, &w.selector)?;
                    if !is_valid_lowered_selector(&sel)? {
                        // 非 CSS 嵌套态下，后续变体引入的 `@layer`/`@media`/`@supports` 仍会被 Tailwind
                        // 提升到失效选择器之外，故转入去重后的 `dead_selector` 状态继续累积外层 at-rule。
                        let mut at_rules = st.at_rules.clone();
                        at_rules.extend(w.at_rules.iter().cloned());
                        push_dead_selector_state(&mut next_states, at_rules, sel, raw_candidate)?;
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
                    dead_selector: false,
                });
            }
        }
        states = next_states;
        if states.is_empty() {
            if remaining_variants_reject(&variants[idx + 1..], snap, lookup, theme)? {
                return Ok(CandidateLoweringOutcome::Rejected);
            }
            return Ok(CandidateLoweringOutcome::Emitted(items));
        }
    }

    for st in states {
        if st.dead_selector {
            items.push(LoweredEmissionItem::DeadSelector {
                selector: st.selector,
            });
            flatten_dead_selector_nodes(raw_candidate, &base_nodes, &st.at_rules, 0, &mut items)?;
            continue;
        }
        flatten_lower_nodes(
            raw_candidate,
            &base_nodes,
            &st.selector,
            &st.selector_pattern,
            &st.at_rules,
            st.in_css_nesting,
            0,
            &mut items,
            &mut emitted_rules,
        )?;
    }
    Ok(CandidateLoweringOutcome::Emitted(items))
}

fn flatten_dead_selector_nodes(
    raw_candidate: &str,
    nodes: &[LowerNode],
    at_rules: &[(String, String)],
    depth: usize,
    items: &mut Vec<LoweredEmissionItem>,
) -> Result<(), SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "candidate `{raw_candidate}` exceeds maximum AST nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    // 仅当当前块不含直接声明时，Tailwind 4.3.5 才会把块内顶层 at-rule 提升出失效选择器；
    // 一旦存在直接声明（如 `color: red; @layer afterdecl { ... }`），嵌套 `@layer` 滞留在失效规则块内不得注册。
    if nodes.iter().any(|n| matches!(n, LowerNode::Decl { .. })) {
        push_pruned_layer_item(items, at_rules, &[]);
        return Ok(());
    }
    let mut descended = false;
    for node in nodes {
        match node {
            LowerNode::AtRule {
                name,
                params,
                children,
            } => {
                descended = true;
                let mut child_at = at_rules.to_vec();
                child_at.push((name.clone(), params.clone()));
                flatten_dead_selector_nodes(raw_candidate, children, &child_at, depth + 1, items)?;
            }
            LowerNode::Rule { children, .. } => {
                descended = true;
                flatten_dead_selector_nodes(raw_candidate, children, at_rules, depth + 1, items)?;
            }
            LowerNode::Decl { .. } => {}
        }
    }
    if !descended {
        push_pruned_layer_item(items, at_rules, &[]);
    }
    Ok(())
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
    items: &mut Vec<LoweredEmissionItem>,
    emitted_rules: &mut usize,
) -> Result<(), SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "candidate `{raw_candidate}` exceeds maximum AST nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    if nodes.is_empty() {
        if *emitted_rules >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
            return Err(SheetParseError::Parse(format!(
                "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
            )));
        }
        *emitted_rules += 1;
        items.push(LoweredEmissionItem::EmptyBranch {
            selector: selector.to_owned(),
            at_rules: at_rules.to_vec(),
        });
        return Ok(());
    }
    let mut pending_decls: Vec<(String, String, bool)> = Vec::new();
    let flush_pending = |pending: &mut Vec<(String, String, bool)>,
                         items: &mut Vec<LoweredEmissionItem>,
                         emitted: &mut usize|
     -> Result<(), SheetParseError> {
        if !pending.is_empty() {
            if *emitted >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                return Err(SheetParseError::Parse(format!(
                    "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                )));
            }
            *emitted += 1;
            items.push(LoweredEmissionItem::Rule(FlattenedCssRule {
                selector: selector.to_owned(),
                selector_pattern: selector_pattern.to_owned(),
                at_rules: at_rules.to_vec(),
                decls: std::mem::take(pending),
            }));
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
                flush_pending(&mut pending_decls, items, emitted_rules)?;
                let (combined_sel, combined_pat) = if in_css_nesting {
                    if has_empty_top_level_comma_branch(nested_sel) {
                        items.push(LoweredEmissionItem::DeadSelector {
                            selector: nested_sel.clone(),
                        });
                        push_pruned_layer_item(items, at_rules, &[]);
                        continue;
                    }
                    let parent = desugar_nested_parent_for_amp(selector)?;
                    let desugared = combine_nested_selector(&parent, nested_sel)?;
                    if !is_valid_lowered_selector(&desugared)? {
                        items.push(LoweredEmissionItem::DeadSelector {
                            selector: desugared,
                        });
                        push_pruned_layer_item(items, at_rules, &[]);
                        continue;
                    }
                    (desugared.clone(), desugared)
                } else {
                    let sel = combine_nested_selector(selector, nested_sel)?;
                    if !is_valid_lowered_selector(&sel)? {
                        items.push(LoweredEmissionItem::DeadSelector { selector: sel });
                        flatten_dead_selector_nodes(
                            raw_candidate,
                            children,
                            at_rules,
                            depth + 1,
                            items,
                        )?;
                        continue;
                    }
                    (sel, combine_nested_selector(selector_pattern, nested_sel)?)
                };
                flatten_lower_nodes(
                    raw_candidate,
                    children,
                    &combined_sel,
                    &combined_pat,
                    at_rules,
                    in_css_nesting,
                    depth + 1,
                    items,
                    emitted_rules,
                )?;
            }
            LowerNode::AtRule {
                name,
                params,
                children,
            } => {
                flush_pending(&mut pending_decls, items, emitted_rules)?;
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
                    items,
                    emitted_rules,
                )?;
            }
        }
    }
    flush_pending(&mut pending_decls, items, emitted_rules)?;
    Ok(())
}

fn apply_single_variant(
    mut wrapper: RuleWrapper,
    variant: &Variant,
    snap: Option<&ResolvedVariantThresholds>,
    lookup: VariantThresholdLookup<'_>,
    theme: Option<&ThemeLookup>,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if let Some(at) = snap.and_then(|s| s.lowered_at_rule(variant)) {
        wrapper.at_rules.push((at.name.clone(), at.params.clone()));
        return Ok(vec![wrapper]);
    }
    match lower_variant_at_rule(variant, lookup, theme) {
        Ok(Some(at)) => {
            wrapper.at_rules.push((at.name, at.params));
            return Ok(vec![wrapper]);
        }
        Ok(None) => {}
        Err(()) => return Ok(Vec::new()),
    }

    match variant {
        Variant::Static { root } => apply_static_variant(wrapper, root, lookup),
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
            lookup,
            theme,
        ),
        Variant::Functional { .. } => Ok(Vec::new()),
    }
}

fn apply_static_variant(
    mut wrapper: RuleWrapper,
    root: &str,
    lookup: VariantThresholdLookup<'_>,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if let Some(threshold) = lookup.static_breakpoint_value(root) {
        wrapper
            .at_rules
            .push(("@media".to_owned(), format!("(width >= {threshold})")));
        return Ok(vec![wrapper]);
    }
    if !lookup.is_builtin_static(root) {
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
    lookup: VariantThresholdLookup<'_>,
    theme: Option<&ThemeLookup>,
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

    let inner_wrappers = apply_single_variant(RuleWrapper::identity(), inner, None, lookup, theme)?;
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
                    replace_all_amp_checked(&iw.selector, &format!(":where({group_cls})"))?;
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
                    replace_all_amp_checked(&iw.selector, &format!(":where({peer_cls})"))?;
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
            let inner_cond = strip_amp_for_compound(&iw.selector);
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
        let inner_cond = strip_amp_for_compound(&iw.selector);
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

#[cfg(test)]
#[path = "lower_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lower_extra_tests.rs"]
mod extra_tests;
