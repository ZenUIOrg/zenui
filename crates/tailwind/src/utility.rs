//! Tailwind CSS 4.3.5 前端设计系统：`DesignSystem`、变体名次缓存、规则编译与能力门禁。
//!
//! `DesignSystem` 把变体注册表、主题表、候选解析器、工具展开器与排序器统一成一个
//! 前端入口，既可单独产出 CSS AST、排序键与能力校验结果，也经 [`crate::lower`] 将候选
//! 下沉为 `zenui-style::cascade::CompiledSheet` 与类冲突告警，始终保持单向依赖不侵入引擎核心。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityProfile};

use crate::candidate::{
    Candidate, MAX_COMPOUND_DEPTH, MAX_VARIANT_STACK, is_canonical_non_negative_int,
    parse_candidate_utility, parse_variant_with_resolver, split_top_level,
};
use crate::compile_util::{
    ThemeLookup, compile_utility_emissions, contains_theme_function,
    expand_theme_functions_in_at_rule,
};
use crate::lower::{LowerError, check_compiled_candidate_lowered, check_ordered_emissions};
use crate::lower_at_rules::{
    ast_contains_at_supports, map_lower_err_to_capability, over_budget_ast_capability_error,
};
use crate::order::{
    AstNode, MAX_CUSTOM_UTILITY_AST_DEPTH, MAX_CUSTOM_UTILITY_AST_NODES, PropertySort, RuleSortKey,
    Variant, VariantMask, VariantModifier, VariantRegistry, VariantValue, VariantValueKind,
    compare_rule_sort, compute_property_sort,
};
use crate::utility_capability::{
    LoweredVariantAtRule, ResolvedVariantThresholds, VariantCtx, VariantThresholdLookup,
    check_ast_nodes_capability, check_lowered_at_rule_capability, check_utility_data_type_hints,
    check_variant_capability_ctx, eval_variant_supports, format_data_or_aria_attr_selector,
    format_raw_supports_for_expansion, lower_variant_at_rule, prune_inactive_supports_ast,
    split_at_rule_qe, variant_supports_active, variant_wraps_at_rule,
};

/// 单个 `DesignSystem` 实例内变体解析缓存的容量上限，防止动态类名导致无界增长。
pub const MAX_CACHED_VARIANTS: usize = 65_536;

/// 负向（非法）变体缓存上限，防止大量非法输入挤占合法变体的排位缓存容量。
const MAX_CACHED_INVALID_VARIANTS: usize = 4_096;

/// 单个候选展开出的一条独立 CSS 规则发射（对应 Tailwind 4.3.5 `compileAstNodes` 数组的一项）。
///
/// 同一候选命中静态+功能双轨或子前缀+父前缀（如 `@theme { --translate-x-4: 3rem }` 下的
/// `translate-x-4`）时会产出多条独立发射，各自保留独立的 `nodes` 与 `property_sort`，
/// 在整表排序（[`DesignSystem::compile_candidates`]）中可与其他候选的发射自由交错。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledEmission {
    /// 命中的工具根名称（静态类名、功能根名或任意属性名）。
    pub root: String,
    /// 本条发射的工具主体 CSS AST 节点（对 `before:`/`after:` 在计算 `property_sort` 之后注入 `content`）。
    pub nodes: Vec<AstNode>,
    /// 本条发射独立的属性排序键（在变体注入 `content` 之前计算，供层内排序与 `get_class_order` 使用）。
    pub property_sort: PropertySort,
}

/// 单条解析并展开后的 Tailwind 候选（1:N 发射模型）。
///
/// 提供候选的只读 [`Candidate`] 视图（含变体链与 `!important`）与全部独立规则发射；
/// 字段封装为私有并经只读访问器暴露，保证公开视图与内部下沉 at-rule / 主题阈值快照始终一致。
#[derive(Clone, Debug)]
pub struct CompiledCandidate {
    /// 原始候选类名。
    raw: String,
    /// 解析后的候选结构（含变体链与工具主体及 `!important`）。
    candidate: Candidate,
    /// 本候选展开出的全部独立发射（若 `@supports` 变体静态裁剪为死分支，则为空）。
    emissions: Vec<CompiledEmission>,
    /// 与 `emissions` 逐项对应：标记该条发射是否由 `before:`/`after:` 变体合成注入了
    /// 非 `!important` 的 `content: var(--tw-content)`（供下沉层在真实伪元素嵌套层重放）。
    injected_pseudo_content: Vec<bool>,
    /// 编译期从设计系统主题与下沉管线快照的命名断点、容器查询阈值与按 `Variant` 键控的 at-rule 快照，
    /// 供 `check_capability` / `supports_active` 闭默认校验。
    resolved_thresholds: ResolvedVariantThresholds,
    /// 标记本候选包含缓存满载后按需临时解析的变体（不参与 `PartialEq`，仅用于切换批内排位）。
    has_overflow_variant: bool,
}

impl PartialEq for CompiledCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
            && self.candidate == other.candidate
            && self.emissions == other.emissions
            && self.injected_pseudo_content == other.injected_pseudo_content
            && self.resolved_thresholds == other.resolved_thresholds
    }
}

impl Eq for CompiledCandidate {}

pub(crate) struct CollectedEmissions {
    pub(crate) ordered: Vec<OrderedEmission>,
    pub(crate) injected_pseudo_content: Vec<bool>,
    pub(crate) thresholds: HashMap<String, ResolvedVariantThresholds>,
    pub(crate) unknown: Vec<String>,
}

/// 跨候选全局排序后的一条独立规则发射（对应 Tailwind 4.3.5 `compileCandidates` 的输出项）。
///
/// 级联下沉模块按此顺序逐条消费，保证多发射候选与其他候选之间的精确交错级联顺序。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedEmission {
    /// 所属原始候选类名。
    pub raw: String,
    /// 变体链（按书写顺序，从外到内；下沉模块按 `variants.iter()` 顺序逐层改写/包裹 AST 节点，
    /// 其中外层带 `not-*` 的条件 at-rule 变体保留原始已解析形态，按 `applyVariant -> not -> 主题展开` 顺序下沉）。
    pub variants: Vec<Variant>,
    /// 是否携带 `!important`。
    pub important: bool,
    /// 命中的工具根名称。
    pub root: String,
    /// 本条发射的完整排序键（变体位掩码 + 属性排序 + 自然类名）。
    pub sort_key: RuleSortKey,
    /// 本条发射的 CSS AST 节点。
    pub nodes: Vec<AstNode>,
}

impl CompiledCandidate {
    /// 返回原始候选类名。
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// 返回只读的已解析 [`Candidate`]（含变体链、工具主体与 `!important` 标记）。
    pub fn candidate(&self) -> &Candidate {
        &self.candidate
    }

    /// 返回本候选展开出的全部独立规则发射（若 `@supports` 静态裁剪为死分支，则为空切片）。
    pub fn emissions(&self) -> &[CompiledEmission] {
        &self.emissions
    }

    /// 判断本候选展开出的发射列表是否为空（例如经 `@supports` 静态裁剪后的死分支）。
    pub fn is_empty(&self) -> bool {
        self.emissions.is_empty()
    }

    /// 按发射顺序依次遍历本候选全部发射中的 CSS AST 节点。
    pub fn all_nodes(&self) -> impl Iterator<Item = &AstNode> {
        self.emissions
            .iter()
            .flat_map(|emission| emission.nodes.iter())
    }

    /// 判断本候选上的所有 `@supports` 变体条件在给定能力矩阵下是否均成立。
    ///
    /// 在 [`CapabilityProfile::FullCascade`] 下始终返回 `true`。在 [`CapabilityProfile::Current`]
    /// 下静态求值 `supports-*`、`not-supports-*` 与 `[@supports ...]` 变体；返回 `false` 表示
    /// 该候选在当前渲染器能力下属于应静态裁剪的死分支。
    pub fn supports_active(&self, matrix: CapabilityMatrix) -> bool {
        if matrix.profile() == CapabilityProfile::FullCascade {
            return true;
        }
        self.candidate
            .variants
            .iter()
            .all(|v| variant_supports_active(v, matrix, &self.resolved_thresholds))
    }

    /// 按给定 [`CapabilityMatrix`] 校验本候选的所有变体与各条发射声明是否允许进入生产作者面。
    ///
    /// 校验遵循闭默认（fail-closed）原则：任一变体伪元素/任意选择器、嵌套规则选择器或
    /// 无法解析的声明都会被拒绝并返回结构化的 [`CapabilityError`]。若存在语法合法但
    /// 在当前能力矩阵下静态求值为 `false` 的 `@supports` 变体，则仅校验 `@supports` 条件
    /// 语法并跳过死分支主体检查（配合 [`DesignSystem::compile_checked`] 静态裁剪其发射）。
    ///
    /// # Errors
    ///
    /// 变体伪元素（如 `before:`、`after:`、`placeholder:`、`selection:`、`marker:`）、
    /// 任意变体选择器（如 `[&::before]:`、`[&:visited]:`、`has-[:has(.a)]:`）、条件化
    /// `container-type` 或活动分支展开出的任一 CSS 规则/声明不被能力矩阵接受时返回
    /// [`CapabilityError`]。
    pub fn check_capability(&self, matrix: CapabilityMatrix) -> Result<(), CapabilityError> {
        self.check_capability_lower(matrix)
            .map_err(|err| map_lower_err_to_capability(&self.raw, err))
    }

    /// 执行 `CURRENT` 前端变体、AST 与数据类型提示门禁；若存在静态为假的 `@supports` 变体
    /// 返回 `Ok(false)`（调用方静默剪枝为空分支），否则在通过全部前端门禁后返回 `Ok(true)`。
    fn check_frontend_capability_current(
        &self,
        matrix: CapabilityMatrix,
    ) -> Result<bool, LowerError> {
        let mut all_supports_active = true;
        let mut has_dynamic_variant = false;
        for variant in &self.candidate.variants {
            match eval_variant_supports(variant, matrix, &self.resolved_thresholds)? {
                Some(active) => {
                    if !active {
                        all_supports_active = false;
                    }
                }
                None => {
                    has_dynamic_variant = true;
                }
            }
        }
        if !all_supports_active {
            return Ok(false);
        }
        let lookup = VariantThresholdLookup::Snapshot(&self.resolved_thresholds);
        for variant in &self.candidate.variants {
            if let Some(lowered) = self.resolved_thresholds.lowered_at_rule(variant) {
                check_lowered_at_rule_capability(lowered, matrix, true)?;
            } else {
                check_variant_capability_ctx(variant, matrix, VariantCtx::default(), lookup)?;
            }
        }
        let allow_bare_property = self.candidate.variants.is_empty();
        for emission in &self.emissions {
            check_ast_nodes_capability(
                &emission.nodes,
                matrix,
                has_dynamic_variant,
                allow_bare_property,
            )?;
            check_utility_data_type_hints(&self.candidate.utility, &emission.nodes)?;
        }
        Ok(true)
    }

    pub(crate) fn check_capability_lower(
        &self,
        matrix: CapabilityMatrix,
    ) -> Result<(), LowerError> {
        if matrix.profile() == CapabilityProfile::Current
            && !self.check_frontend_capability_current(matrix)?
        {
            return Ok(());
        }
        check_compiled_candidate_lowered(
            &self.raw,
            &self.candidate.variants,
            &self.emissions,
            &self.injected_pseudo_content,
            &self.resolved_thresholds,
            matrix,
        )
    }

    fn prune_inactive_supports_for_current(&mut self, matrix: CapabilityMatrix) {
        if matrix.profile() != CapabilityProfile::Current {
            return;
        }
        if !self.supports_active(matrix) {
            self.emissions.clear();
            self.injected_pseudo_content.clear();
            return;
        }
        let mut kept_em = Vec::with_capacity(self.emissions.len());
        let mut kept_inj = Vec::with_capacity(self.injected_pseudo_content.len());
        for (mut emission, injected) in self
            .emissions
            .drain(..)
            .zip(self.injected_pseudo_content.drain(..))
        {
            prune_inactive_supports_ast(&mut emission.nodes, matrix);
            if !emission.nodes.is_empty() {
                kept_em.push(emission);
                kept_inj.push(injected);
            }
        }
        self.emissions = kept_em;
        self.injected_pseudo_content = kept_inj;
    }
}

fn mark_nodes_important(nodes: &mut [AstNode]) {
    for node in nodes {
        match node {
            AstNode::Declaration { important, .. } => *important = true,
            AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } => {
                mark_nodes_important(nodes);
            }
            AstNode::AtRoot { .. } => {}
        }
    }
}

fn ast_declares_non_important_tw_content(nodes: &[AstNode]) -> bool {
    nodes.iter().any(|n| match n {
        AstNode::Declaration {
            property,
            value: Some(val),
            important,
        } => !*important && property == "content" && val == "var(--tw-content)",
        AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } => {
            ast_declares_non_important_tw_content(nodes)
        }
        AstNode::AtRoot { .. } | AstNode::Declaration { value: None, .. } => false,
    })
}

fn ast_registers_tw_property(nodes: &[AstNode], prop_name: &str) -> bool {
    nodes.iter().any(|n| match n {
        AstNode::AtRoot { nodes } => nodes.iter().any(|inner| {
            matches!(
                inner,
                AstNode::AtRule { name, params, .. }
                    if name == "@property" && params == prop_name
            )
        }),
        AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } => {
            ast_registers_tw_property(nodes, prop_name)
        }
        AstNode::Declaration { .. } => false,
    })
}

/// 对应 Tailwind 4.3.5 `We(e)`：校验 `[data-...]` / `[aria-...]` 属性选择器语法。
fn is_valid_tailwind_attr_selector(selector: &str) -> bool {
    let chars: Vec<char> = selector.chars().collect();
    if chars.len() < 3 || chars[0] != '[' || *chars.last().unwrap() != ']' {
        return false;
    }
    let is_fe = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
    let t = chars.len() - 1;
    let mut i = 1usize;
    while i < t && is_fe(chars[i]) {
        i += 1;
    }
    let attr_start = i;
    while i < t {
        let c = chars[i];
        if c == '\\' {
            if i + 1 >= t {
                return false;
            }
            i += 2;
            continue;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii() {
            i += 1;
        } else {
            break;
        }
    }
    if i == attr_start {
        return false;
    }
    while i < t && is_fe(chars[i]) {
        i += 1;
    }
    if i == t {
        return true;
    }
    if chars[i] == '=' {
        i += 1;
    } else if matches!(chars[i], '~' | '|' | '^' | '$' | '*') && i + 1 < t && chars[i + 1] == '=' {
        i += 2;
    } else {
        return false;
    }
    while i < t && is_fe(chars[i]) {
        i += 1;
    }
    if i == t {
        return false;
    }
    if matches!(chars[i], '\'' | '"') {
        let q = chars[i];
        i += 1;
        let mut end_after_quote = None;
        let mut d = i;
        while d < t {
            if chars[d] == q {
                end_after_quote = Some(d + 1);
                d += 1;
            } else if chars[d] == '\\' {
                d += 2;
            } else {
                d += 1;
            }
        }
        let Some(next_i) = end_after_quote else {
            return false;
        };
        i = next_i;
    } else {
        while i < t && !is_fe(chars[i]) {
            i += 1;
        }
    }
    while i < t && is_fe(chars[i]) {
        i += 1;
    }
    if i == t {
        return true;
    }
    if matches!(chars[i], 'i' | 'I' | 's' | 'S') {
        i += 1;
    } else {
        return false;
    }
    while i < t && is_fe(chars[i]) {
        i += 1;
    }
    i == t
}

/// 为未受外层 `not-*` 包裹的条件 at-rule 变体同步刷新 [`CompiledCandidate::candidate`] 变体列表
/// 的展示字段（不影响 `variant_cache` 排位身份；外层含 `not-*` 时原样保留已解析变体结构，
/// 由 `ResolvedVariantThresholds::lowered_at_rule` 保存完整 post-`not` post-`Me()` 真源前奏）。
fn apply_non_negated_display_expansion(
    variant: &Variant,
    lowered: Option<&LoweredVariantAtRule>,
    theme: &ThemeLookup,
) -> Variant {
    let Some(at) = lowered.filter(|at| !at.negated) else {
        return variant.clone();
    };
    match variant {
        Variant::Arbitrary {
            selector,
            relative: false,
        } => {
            if let Some((name, orig_params, split_at)) = split_at_rule_qe(selector)
                && matches!(
                    name,
                    "@media" | "@custom-media" | "@container" | "@supports"
                )
                && at.params != orig_params
            {
                let rebuilt = if selector[split_at..].starts_with('(') {
                    format!("{}{}", &selector[..split_at], at.params)
                } else {
                    format!("{name} {}", at.params)
                };
                return Variant::Arbitrary {
                    selector: rebuilt,
                    relative: false,
                };
            }
            variant.clone()
        }
        Variant::Functional {
            root,
            value: Some(val),
            modifier,
        } if matches!(root.as_str(), "min" | "max" | "@" | "@min" | "@max") => {
            let new_val =
                if val.kind == VariantValueKind::Arbitrary && contains_theme_function(&val.value) {
                    VariantValue {
                        kind: val.kind.clone(),
                        value: expand_theme_functions_in_at_rule(theme, &val.value)
                            .unwrap_or_else(|| val.value.clone()),
                    }
                } else {
                    val.clone()
                };
            let new_mod = modifier.as_ref().map(|m| {
                if matches!(root.as_str(), "@" | "@min" | "@max")
                    && contains_theme_function(&m.value)
                {
                    VariantModifier {
                        value: expand_theme_functions_in_at_rule(theme, &m.value)
                            .unwrap_or_else(|| m.value.clone()),
                        arbitrary: m.arbitrary,
                    }
                } else {
                    m.clone()
                }
            });
            Variant::Functional {
                root: root.clone(),
                value: Some(new_val),
                modifier: new_mod,
            }
        }
        _ => variant.clone(),
    }
}

fn selector_tokens_have_pseudo_element(selector: &str) -> bool {
    zenui_css::lexer::tokenize(selector).is_ok_and(|tokens| {
        tokens.windows(2).any(|w| {
            matches!(w[0].token, zenui_css::lexer::CssToken::Colon)
                && matches!(w[1].token, zenui_css::lexer::CssToken::Colon)
                && w[0].span.offset + w[0].span.len == w[1].span.offset
        })
    })
}

/// 返回可被 `not-*` 复合的精确小写 `@media`/`@supports`/`@container` 任意变体参数切片
/// （含裸 `not-[@media]`/`not-[@supports]`/`not-[@container]`，返回 `Some("")`）；
/// 其余 `@` 规则（如 `@starting-style`、`@layer`、`@keyframes`、`@MEDIA`、`@mediax`）返回 `None`。
pub(crate) fn compoundable_at_rule_params(selector: &str) -> Option<&str> {
    let (name, params, _) = split_at_rule_qe(selector)?;
    matches!(name, "@media" | "@supports" | "@container").then_some(params)
}

/// 对应 Tailwind 4.3.5 双分支 `not-hover` 限制：凡内层包含内建 `not(...hover...)` 的复合链，
/// 不得再被任何外层复合变体（`group`/`peer`/`has`/`in`/`not`）包裹；若 `hover` 已被
/// `--breakpoint-hover` 或自定义静态变体覆写，则不再触发此双分支限制。
pub(crate) fn variant_has_not_over_hover(
    mut v: &Variant,
    lookup: VariantThresholdLookup<'_>,
) -> bool {
    let mut saw_not = false;
    while let Variant::Compound { root, variant, .. } = v {
        if root == "not" {
            saw_not = true;
        }
        v = variant.as_ref();
    }
    saw_not
        && matches!(
            v,
            Variant::Static { root } if root == "hover" && lookup.is_builtin_static("hover")
        )
}

/// 对应 Tailwind 4.3.5 `not` 复合变体对逗号分隔 `@media`/`@supports`/`@container` 查询的拒绝规则
/// （覆盖任意 at-rule、`supports-[…]` 以及携带逗号容器名的 `@`/`@min`/`@max`）。
pub(crate) fn not_rejects_comma_at_rule(root: &str, inner: &Variant) -> bool {
    if root != "not" {
        return false;
    }
    match inner {
        Variant::Arbitrary { selector, .. } => compoundable_at_rule_params(selector)
            .is_some_and(|params| split_top_level(params, ',').len() > 1),
        Variant::Functional {
            root: inner_root,
            value: Some(val),
            modifier: None,
        } if inner_root == "supports" => {
            let (_, formatted) = format_raw_supports_for_expansion(val);
            split_top_level(&formatted, ',').len() > 1
        }
        Variant::Functional {
            root: inner_root,
            value: Some(_),
            modifier: Some(m),
        } if matches!(inner_root.as_str(), "@" | "@min" | "@max") => {
            split_top_level(&m.value, ',').len() > 1
        }
        _ => false,
    }
}

/// 对应 Tailwind 4.3.5 `Compounds.Never`：禁止内建 `*`/`**`、伪元素、`starting`、含双冒号伪元素的任意变体，
/// 以及非 `@media`/`@supports`/`@container` 的任意 `@` 规则被复合变体包裹；按注册顺序，仅断点组之前注册的
/// 内建静态变体（如 `before`/`after`/`backdrop`）会被同名 `--breakpoint-*` 覆写为 `@media` 断点并参与复合，
/// 断点组之后注册的 `starting` 等始终保留内建语义；遗留单冒号伪元素（`:before`/`:after`/`:first-line`/`:first-letter`）
/// 与 Tailwind 一致留待 `CapabilityMatrix::CURRENT` 由 `zenui_css::selector` 闭默认拒绝。
pub(crate) fn variant_cannot_compound(mut v: &Variant, lookup: VariantThresholdLookup<'_>) -> bool {
    while let Variant::Compound { variant, .. } = v {
        v = variant.as_ref();
    }
    match v {
        Variant::Static { root } => {
            lookup.is_builtin_static(root)
                && matches!(
                    root.as_str(),
                    "*" | "**"
                        | "first-letter"
                        | "first-line"
                        | "marker"
                        | "selection"
                        | "file"
                        | "placeholder"
                        | "backdrop"
                        | "details-content"
                        | "before"
                        | "after"
                        | "starting"
                )
        }
        Variant::Arbitrary { selector, .. } => {
            if selector.starts_with('@') {
                return compoundable_at_rule_params(selector).is_none();
            }
            // Tailwind 4.3.5 `Compounds.Never` 只检测双冒号 `::` 伪元素；遗留单冒号伪元素
            //（如 `not-[&:before]`、`group-[&:before]`）在 Tailwind 词法层保持可复合，并在
            // `CapabilityMatrix::CURRENT` 阶段统一按受限选择器/伪元素门禁拒绝。
            selector_tokens_have_pseudo_element(selector)
        }
        Variant::Compound { .. } | Variant::Functional { .. } => false,
    }
}

fn variant_compound_depth(mut v: &Variant) -> usize {
    let mut depth = 0usize;
    while let Variant::Compound { variant, .. } = v {
        depth += 1;
        v = variant.as_ref();
    }
    depth
}

fn variant_uses_root(mut v: &Variant, name: &str) -> bool {
    while let Variant::Compound { root, variant, .. } = v {
        if root == name {
            return true;
        }
        v = variant.as_ref();
    }
    match v {
        Variant::Static { root } | Variant::Functional { root, .. } => root == name,
        Variant::Compound { .. } | Variant::Arbitrary { .. } => false,
    }
}

/// 保持插入顺序的变体解析缓存（既避免 `HashMap` 遍历非确定性，又维护 `Arc` 对象身份）。
struct VariantCache {
    entries: Vec<(String, Option<Arc<Variant>>)>,
    index: HashMap<String, usize>,
    ptr_index: HashMap<usize, usize>,
    invalid_count: usize,
    max_entries: usize,
}

impl VariantCache {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
            ptr_index: HashMap::new(),
            invalid_count: 0,
            max_entries: MAX_CACHED_VARIANTS,
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn invalidate_for_static_variant(&mut self, name: &str) {
        let prefix_dash = format!("{name}-");
        let prefix_slash = format!("{name}/");
        let suffix_dash = format!("-{name}");
        let mid_dash = format!("-{name}-");
        let mid_slash = format!("-{name}/");
        self.entries.retain(|(raw, v)| {
            let Some(parsed) = v.as_deref() else {
                return false;
            };
            !variant_uses_root(parsed, name)
                && raw != name
                && !raw.starts_with(&prefix_dash)
                && !raw.starts_with(&prefix_slash)
                && !raw.ends_with(&suffix_dash)
                && !raw.contains(&mid_dash)
                && !raw.contains(&mid_slash)
                && !(name == "@" && raw.starts_with('@'))
        });
        self.invalid_count = 0;
        self.index.clear();
        self.ptr_index.clear();
        for (i, (k, v)) in self.entries.iter().enumerate() {
            self.index.insert(k.clone(), i);
            if let Some(arc) = v {
                self.ptr_index.insert(Arc::as_ptr(arc) as usize, i);
            }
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
            depth,
            &mut |reg, inner_raw, inner_depth| self.parse_depth(reg, inner_raw, inner_depth),
        )
        .map(Arc::new);
        match &parsed {
            Some(arc) => {
                // 缓存达到容量上限后不再继续入池（守住内存上界），但仍返回解析结果，
                // 避免把合法变体误判为 `unknown` 造成静默丢失。
                if self.entries.len() < self.max_entries {
                    let idx = self.entries.len();
                    self.ptr_index.insert(Arc::as_ptr(arc) as usize, idx);
                    self.entries.push((raw.to_owned(), parsed.clone()));
                    self.index.insert(raw.to_owned(), idx);
                }
            }
            None => {
                if depth == 0
                    && self.entries.len() < self.max_entries
                    && self.invalid_count < MAX_CACHED_INVALID_VARIANTS
                {
                    self.invalid_count += 1;
                    let idx = self.entries.len();
                    self.entries.push((raw.to_owned(), None));
                    self.index.insert(raw.to_owned(), idx);
                }
            }
        }
        parsed
    }

    fn get_arc(&self, raw: &str) -> Option<(usize, Arc<Variant>)> {
        let &idx = self.index.get(raw)?;
        Some((idx, Arc::clone(self.entries[idx].1.as_ref()?)))
    }

    fn ptr_id(&self, v: &Variant) -> Option<usize> {
        self.ptr_index
            .get(&(std::ptr::from_ref(v) as usize))
            .copied()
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
    over_budget_utilities: HashSet<String>,
    variant_cache: VariantCache,
    overflow_variant: Option<Arc<Variant>>,
    cached_variant_order: Option<CachedVariantOrder>,
    next_cache_generation: u64,
    pub(crate) omit_zenui_color_defaults: bool,
    pub(crate) enable_zenui_extensions: bool,
}

struct CachedVariantOrder {
    generation: u64,
    parsed_count: usize,
    order: HashMap<Variant, usize>,
    raw_order: HashMap<String, usize>,
}

impl Default for DesignSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl DesignSystem {
    fn from_theme(theme: ThemeLookup) -> Self {
        let mut variants = VariantRegistry::new();
        variants.set_breakpoints(theme.breakpoints());
        variants.set_containers(theme.containers());
        Self {
            variants,
            theme,
            custom_utilities: HashMap::new(),
            over_budget_utilities: HashSet::new(),
            variant_cache: VariantCache::new(),
            overflow_variant: None,
            cached_variant_order: None,
            next_cache_generation: 1,
            omit_zenui_color_defaults: false,
            enable_zenui_extensions: false,
        }
    }

    /// 使用钉住的 Tailwind 4.3.5 默认主题与完整变体注册表构造。
    pub fn new() -> Self {
        Self::from_theme(ThemeLookup::from_default_theme())
    }

    /// 使用自定义主题变量表构造（完全替换默认主题，例如 `sort.test.ts` 的精简主题）。
    pub fn with_theme(pairs: &[(&str, &str)]) -> Self {
        Self::from_theme(ThemeLookup::from_pairs(pairs))
    }

    /// 在默认 Tailwind 4.3.5 主题之上叠加常规 `@theme` 变量覆盖（引用方式为 `var(--...)`）。
    pub fn with_theme_overrides(overrides: &[(&str, &str)]) -> Self {
        Self::from_theme(ThemeLookup::from_default_with_overrides(overrides))
    }

    /// 在默认 Tailwind 4.3.5 主题之上叠加 `@theme inline` 内联变量覆盖（引用时直接展开字面值）。
    pub fn with_theme_inline_overrides(overrides: &[(&str, &str)]) -> Self {
        Self::from_theme(ThemeLookup::from_default_with_inline_overrides(overrides))
    }

    /// 只读访问变体注册表。
    pub fn variants(&self) -> &VariantRegistry {
        &self.variants
    }

    /// 注册额外静态变体到指定 `order`（供参考向量测试注册 `zz-alpha`/`zz-beta`）。
    ///
    /// 该入口面向排序/对标测试与 [`CapabilityMatrix::FULL_CASCADE`]；自定义静态变体无内建下沉快照，
    /// 在 [`CapabilityMatrix::CURRENT`] 下按闭默认策略被拒绝（主题 `--breakpoint-*` 请通过主题构造注册）。
    pub fn register_static_variant(&mut self, name: impl Into<String>, order: u16) {
        let name = name.into();
        self.variants.register_static(name.clone(), order);
        self.variant_cache.invalidate_for_static_variant(&name);
        self.overflow_variant = None;
        self.cached_variant_order = None;
    }

    /// 注册自定义静态工具类（供参考向量测试注册 `probe-*` 工具）。
    ///
    /// 若传入的 AST 嵌套超过 64 层或总节点数超过 4,096，则拒绝入库并标记为超预算，
    /// 随后调用 `lower_candidates` / `lower_candidates_checked` 引用该类名时返回结构化错误。
    pub fn register_static_utility(&mut self, name: impl Into<String>, nodes: Vec<AstNode>) {
        let name = name.into();
        if !AstNode::within_bounds(
            &nodes,
            MAX_CUSTOM_UTILITY_AST_DEPTH,
            MAX_CUSTOM_UTILITY_AST_NODES,
        ) {
            self.custom_utilities.remove(&name);
            self.over_budget_utilities.insert(name);
            return;
        }
        self.over_budget_utilities.remove(&name);
        self.custom_utilities.insert(name, nodes);
    }

    pub(crate) fn find_over_budget_candidate<'a>(&self, classes: &[&'a str]) -> Option<&'a str> {
        if self.over_budget_utilities.is_empty() {
            return None;
        }
        for &raw in classes {
            let parts = split_top_level(raw, ':');
            let Some(&base_raw) = parts.last() else {
                continue;
            };
            let trimmed = base_raw
                .strip_prefix('!')
                .or_else(|| base_raw.strip_suffix('!'))
                .unwrap_or(base_raw);
            if self.over_budget_utilities.contains(trimmed) {
                return Some(raw);
            }
        }
        None
    }

    /// 解析并缓存变体（相同输入返回同一指针，满足 `Variants.compare` 的身份比较语义；
    /// 缓存饱和时改走临时解析而不静默丢弃合法变体）。
    pub fn parse_variant(&mut self, raw: &str) -> Option<&Variant> {
        let parsed = self.variant_cache.parse(&self.variants, raw)?;
        if let Some(&idx) = self.variant_cache.index.get(raw) {
            self.variant_cache.entries[idx].1.as_deref()
        } else {
            self.overflow_variant = Some(parsed);
            self.overflow_variant.as_deref()
        }
    }

    /// 解析一条候选类名，并把遇到的变体登记到缓存以供 [`Self::get_variant_order`] 排位。
    pub fn parse_candidate(&mut self, raw: &str) -> Option<Candidate> {
        if raw.is_empty() {
            return None;
        }
        let parts = split_top_level(raw, ':');
        let (&base_raw, variant_strs) = parts.split_last()?;
        if variant_strs.len() > MAX_VARIANT_STACK {
            return None;
        }

        // 对齐 Tailwind 4.3.5 `fi()`：从右向左逐段解析变体，遇到非法变体立即短路返回 `None`
        // （保证 `variant_cache` 插入顺序与名次完全同构，且不缓存左侧未达变体）；
        // 全部合法后反转为书写顺序（从外到内）存入公开 `Candidate.variants`。
        let mut parsed_variants = Vec::with_capacity(variant_strs.len());
        for &v_raw in variant_strs.iter().rev() {
            let v = self.variant_cache.parse(&self.variants, v_raw)?;
            parsed_variants.push((*v).clone());
        }
        parsed_variants.reverse();

        let (utility, important) = parse_candidate_utility(base_raw)?;
        // 确保有效工具存在（未知类名在 `parseCandidate` 阶段返回空）。
        if compile_utility_emissions(
            &self.theme,
            &self.custom_utilities,
            &utility,
            self.enable_zenui_extensions,
        )
        .is_empty()
        {
            return None;
        }
        Some(Candidate {
            raw: raw.to_owned(),
            variants: parsed_variants,
            utility,
            important,
        })
    }

    fn ensure_variant_order(&mut self) -> &CachedVariantOrder {
        let current_size = self.variant_cache.len();
        let hit = self
            .cached_variant_order
            .as_ref()
            .is_some_and(|c| c.parsed_count == current_size);
        if !hit {
            let mut ptr_ids = HashMap::with_capacity(self.variant_cache.entries.len());
            let mut ptrs: Vec<(&str, Option<&Variant>)> =
                Vec::with_capacity(self.variant_cache.entries.len());
            for (idx, (raw, opt)) in self.variant_cache.entries.iter().enumerate() {
                let var_ref = opt.as_deref();
                if let Some(v) = var_ref {
                    ptr_ids.insert(std::ptr::from_ref(v), idx);
                }
                ptrs.push((raw.as_str(), var_ref));
            }
            let registry = &self.variants;
            // `total_cmp_for_sort` 用 `ptr_ids` 为非反对称分支建立严格弱序，既保证 `slice::sort_by`
            // 在任意输入下无 panic，又使复合变体在同文本异指针内层上保留插入顺序、不再错误穿透到修饰符。
            ptrs.sort_by(|&(_, a), &(_, z)| registry.total_cmp_for_sort(a, z, &ptr_ids));

            let mut order = HashMap::new();
            let mut raw_order = HashMap::new();
            let mut prev: Option<&Variant> = None;
            let mut index = 0usize;
            for (raw_var, item) in ptrs {
                let Some(variant) = item else {
                    continue;
                };
                if let Some(p) = prev
                    && registry.compare(Some(p), Some(variant)) != 0
                {
                    index += 1;
                }
                raw_order.insert(raw_var.to_owned(), index);
                order.entry(variant.clone()).or_insert(index);
                prev = Some(variant);
            }

            let generation = self.next_cache_generation;
            self.next_cache_generation += 1;
            self.cached_variant_order = Some(CachedVariantOrder {
                generation,
                parsed_count: current_size,
                order,
                raw_order,
            });
        }
        self.cached_variant_order
            .as_ref()
            .expect("cached_variant_order was just populated")
    }

    /// 计算或复用已解析变体的名次表（对应 `variant-rank.tsv` 全部 13 步）。
    ///
    /// 返回 `(cache_generation, &rank_map)`：当 `variant_cache` 大小未变时直接命中
    /// 缓存并返回同一个 `cache_generation`。注意本接口以结构化 [`Variant`] 为键；若需
    /// 为归一化后文本相等的不同任意变体保留独立实例名次，请使用 [`Self::get_variant_order_by_raw`]。
    pub fn get_variant_order(&mut self) -> (u64, &HashMap<Variant, usize>) {
        let cached = self.ensure_variant_order();
        (cached.generation, &cached.order)
    }

    /// 按原始变体拼写返回已解析变体的名次表（保留归一化等价任意变体的实例身份）。
    pub fn get_variant_order_by_raw(&mut self) -> (u64, &HashMap<String, usize>) {
        let cached = self.ensure_variant_order();
        (cached.generation, &cached.raw_order)
    }

    /// 检查候选变体链在当前主题下是否全部可编译（例如 `min-foo:p-1`、`group-supports-*:p-1`、`group-*:p-1` 产空规则）。
    fn variant_is_compilable(&self, v: &Variant) -> bool {
        self.variant_is_compilable_in(v, false)
    }

    fn variant_is_compilable_in(&self, v: &Variant, allows_relative: bool) -> bool {
        match v {
            Variant::Static { root } => self
                .variants
                .get(root)
                .is_some_and(|r| r.kind == crate::tables::variant_order::VariantKind::Static),
            Variant::Arbitrary { relative, .. } => !*relative || allows_relative,
            Variant::Functional { root, .. } if root == "min" || root == "max" => {
                self.variants.resolve_breakpoint_str(v).is_some()
            }
            Variant::Functional { root, .. } if root == "@" || root == "@min" || root == "@max" => {
                self.variants.resolve_container_str(v).is_some()
            }
            Variant::Functional {
                root,
                value,
                modifier,
            } if root == "data" || root == "aria" => {
                let (Some(val), None) = (value.as_ref(), modifier.as_ref()) else {
                    return false;
                };
                let selector = format_data_or_aria_attr_selector(root, val);
                is_valid_tailwind_attr_selector(&selector)
            }
            Variant::Functional {
                root,
                value,
                modifier,
            } if matches!(
                root.as_str(),
                "nth" | "nth-last" | "nth-of-type" | "nth-last-of-type"
            ) =>
            {
                let (Some(val), None) = (value.as_ref(), modifier.as_ref()) else {
                    return false;
                };
                val.kind == VariantValueKind::Arbitrary || is_canonical_non_negative_int(&val.value)
            }
            Variant::Functional {
                root,
                value,
                modifier,
            } if root == "supports" => value.is_some() && modifier.is_none(),
            Variant::Functional { .. } => false,
            Variant::Compound {
                root,
                variant,
                modifier,
            } => {
                // `parse_variant` 已把 `not`/`has`/`in` 的修饰符透传给内层变体；此处保留
                // `modifier.is_some()` 守卫，防程序直接构造的 `Variant::Compound` 绕过校验。
                let reg_lookup = VariantThresholdLookup::Registry(&self.variants);
                if (modifier.is_some() && matches!(root.as_str(), "not" | "has" | "in"))
                    || variant_cannot_compound(variant, reg_lookup)
                    || variant_has_not_over_hover(variant, reg_lookup)
                    || not_rejects_comma_at_rule(root, variant)
                {
                    return false;
                }
                if matches!(root.as_str(), "group" | "peer" | "has" | "in")
                    && variant_wraps_at_rule(variant, reg_lookup)
                {
                    return false;
                }
                self.variant_is_compilable_in(variant, matches!(root.as_str(), "has" | "in"))
            }
        }
    }

    /// 解析并展开单条候选类名为 1:N [`CompiledCandidate`]。
    ///
    /// 非法变体、未知工具、缺失主题断点（如 `min-foo:p-1`）或变体 at-rule 前奏中无法解析的
    /// 主题函数（如 `[@media(width>=--theme(--missing))]:p-4`）返回 `None`。
    /// 与 Tailwind 4.3.5 `compileAstNodes` 一致：每条发射分别先按工具主体计算 `property_sort`，
    /// 再应用 `!important`（跳过 `AtRoot`）。
    ///
    /// 对 `before:`/`after:` 变体，在扁平发射模型中将 `@property --tw-content` 与非
    /// `!important` 的 `content: var(--tw-content)` 提升去重（若主体已显式携带相同节点则不重复插
    /// 入，而 `before:content-["x"]!` 保留非 `!important` 的变体 `content` 与 `!important` 主体
    /// 声明两条记录）。
    pub fn compile_candidate(&mut self, raw: &str) -> Option<CompiledCandidate> {
        let mut candidate = self.parse_candidate(raw)?;
        if !candidate
            .variants
            .iter()
            .all(|v| self.variant_is_compilable(v))
        {
            return None;
        }
        let has_overflow_variant = self.variant_cache.entries.len()
            >= self.variant_cache.max_entries
            && !candidate.variants.is_empty()
            && {
                let parts = split_top_level(raw, ':');
                parts[..parts.len().saturating_sub(1)]
                    .iter()
                    .any(|&v_raw| !self.variant_cache.index.contains_key(v_raw))
            };
        let mut expanded_variants = Vec::with_capacity(candidate.variants.len());
        let mut lowered_at_rules = Vec::with_capacity(candidate.variants.len());
        let reg_lookup = VariantThresholdLookup::Registry(&self.variants);
        for v in &candidate.variants {
            let lowered = lower_variant_at_rule(v, reg_lookup, Some(&self.theme)).ok()?;
            expanded_variants.push(apply_non_negated_display_expansion(
                v,
                lowered.as_ref(),
                &self.theme,
            ));
            lowered_at_rules.push(lowered);
        }
        candidate.variants = expanded_variants;
        let raw_emissions = compile_utility_emissions(
            &self.theme,
            &self.custom_utilities,
            &candidate.utility,
            self.enable_zenui_extensions,
        );
        let has_before_or_after = candidate.variants.iter().any(|v| {
            matches!(
                v,
                Variant::Static { root }
                    if (root == "before" || root == "after")
                        && self.variants.is_builtin_static(root)
            )
        });
        let mut emissions = Vec::with_capacity(raw_emissions.len());
        let mut injected_pseudo_content = Vec::with_capacity(raw_emissions.len());
        for raw_em in raw_emissions {
            if raw_em.nodes.is_empty() {
                continue;
            }
            let property_sort = compute_property_sort(&raw_em.nodes);
            let mut nodes = raw_em.nodes;
            if candidate.important {
                mark_nodes_important(&mut nodes);
            }
            let mut injected = false;
            if has_before_or_after {
                if !ast_registers_tw_property(&nodes, "--tw-content") {
                    nodes.insert(0, crate::properties::at_root_properties(&["--tw-content"]));
                }
                if !ast_declares_non_important_tw_content(&nodes) {
                    let insert_at = nodes
                        .iter()
                        .position(|n| !matches!(n, AstNode::AtRoot { .. }))
                        .unwrap_or(nodes.len());
                    nodes.insert(insert_at, AstNode::decl("content", "var(--tw-content)"));
                    injected = true;
                }
            }
            emissions.push(CompiledEmission {
                root: raw_em.root,
                nodes,
                property_sort,
            });
            injected_pseudo_content.push(injected);
        }
        if emissions.is_empty() {
            return None;
        }
        let resolved_thresholds = ResolvedVariantThresholds::collect_from(
            &candidate.variants,
            &self.variants,
            lowered_at_rules,
        );
        Some(CompiledCandidate {
            raw: raw.to_owned(),
            candidate,
            emissions,
            injected_pseudo_content,
            resolved_thresholds,
            has_overflow_variant,
        })
    }

    /// 编译并按 [`CapabilityMatrix`] 校验单条候选类名。
    ///
    /// 若候选携带在 `matrix` 下静态求值为 `false` 的 `@supports` 变体，返回 `Ok(Some(compiled))`
    /// 且将其 `emissions` 静态裁剪为空（[`CompiledCandidate::supports_active`] 返回 `false`），
    /// 与未知类名（`Ok(None)`）及受拒能力（`Err(CapabilityError)`）明确区分。
    ///
    /// # Errors
    ///
    /// 候选编译成功但活动分支违反能力矩阵（例如 `inline-flex`、`backdrop-blur-sm`）时
    /// 返回 [`CapabilityError`]；未知类名（如非 Tailwind class hook）返回 `Ok(None)`。
    pub fn compile_checked(
        &mut self,
        raw: &str,
        matrix: CapabilityMatrix,
    ) -> Result<Option<CompiledCandidate>, CapabilityError> {
        if self.find_over_budget_candidate(&[raw]).is_some() {
            return Err(over_budget_ast_capability_error(raw));
        }
        let Some(mut compiled) = self.compile_candidate(raw) else {
            return Ok(None);
        };
        compiled.check_capability(matrix)?;
        compiled.prune_inactive_supports_for_current(matrix);
        Ok(Some(compiled))
    }

    fn compute_batch_variant_order(
        &self,
        batch_raws: &[&str],
        compiled_list: &[CompiledCandidate],
    ) -> HashMap<String, usize> {
        struct BatchPool<'a> {
            registry: &'a VariantRegistry,
            cache: &'a VariantCache,
            entries: Vec<(String, Arc<Variant>)>,
            index: HashMap<String, usize>,
            ptr_ids: HashMap<*const Variant, usize>,
        }
        impl BatchPool<'_> {
            fn record_cached_chain(&mut self, mut cur: &Variant) {
                loop {
                    if let Some(id) = self.cache.ptr_id(cur) {
                        self.ptr_ids.insert(std::ptr::from_ref(cur), id);
                    }
                    match cur {
                        Variant::Compound { variant, .. } => cur = variant.as_ref(),
                        _ => break,
                    }
                }
            }

            fn resolve(&mut self, raw: &str, depth: usize) -> Option<Arc<Variant>> {
                if depth > MAX_COMPOUND_DEPTH {
                    return None;
                }
                if let Some((_, arc)) = self.cache.get_arc(raw) {
                    if depth + variant_compound_depth(&arc) > MAX_COMPOUND_DEPTH {
                        return None;
                    }
                    self.record_cached_chain(&arc);
                    return Some(arc);
                }
                if let Some(&b_idx) = self.index.get(raw) {
                    let arc = Arc::clone(&self.entries[b_idx].1);
                    if depth + variant_compound_depth(&arc) > MAX_COMPOUND_DEPTH {
                        return None;
                    }
                    return Some(arc);
                }
                let parsed = parse_variant_with_resolver(
                    self.registry,
                    raw,
                    depth,
                    &mut |_, inner_raw, inner_depth| self.resolve(inner_raw, inner_depth),
                )
                .map(Arc::new)?;
                let id = self.cache.entries.len() + self.entries.len();
                self.ptr_ids.insert(Arc::as_ptr(&parsed), id);
                let b_idx = self.entries.len();
                self.entries.push((raw.to_owned(), Arc::clone(&parsed)));
                self.index.insert(raw.to_owned(), b_idx);
                Some(parsed)
            }
        }

        let mut pool = BatchPool {
            registry: &self.variants,
            cache: &self.variant_cache,
            entries: Vec::new(),
            index: HashMap::new(),
            ptr_ids: HashMap::new(),
        };
        // 第一遍按 `parse_candidate` 精确顺序预热全部去重输入候选（含未知/跳过候选与右到左非法变体短路），
        // 保持饱和缓存下的身份序号与未饱和 Tailwind 4.3.5 `variant_cache` 完整一致。
        for &raw in batch_raws {
            if raw.is_empty() {
                continue;
            }
            let parts = split_top_level(raw, ':');
            let variant_strs = &parts[..parts.len().saturating_sub(1)];
            if variant_strs.len() > MAX_VARIANT_STACK {
                continue;
            }
            for &raw_v in variant_strs.iter().rev() {
                if pool.resolve(raw_v, 0).is_none() {
                    break;
                }
            }
        }
        let mut top_seen: HashSet<String> = HashSet::new();
        let mut top_items: Vec<(String, Arc<Variant>)> = Vec::new();
        for compiled in compiled_list {
            let parts = split_top_level(&compiled.raw, ':');
            for &raw_v in parts[..parts.len().saturating_sub(1)].iter().rev() {
                if let Some(arc) = pool.resolve(raw_v, 0)
                    && top_seen.insert(raw_v.to_owned())
                {
                    top_items.push((raw_v.to_owned(), arc));
                }
            }
        }
        let mut ptrs: Vec<(&str, Option<&Variant>)> = Vec::with_capacity(top_items.len());
        for (raw_v, arc) in &top_items {
            ptrs.push((raw_v.as_str(), Some(arc.as_ref())));
        }
        let registry = &self.variants;
        ptrs.sort_by(|&(_, a), &(_, z)| registry.total_cmp_for_sort(a, z, &pool.ptr_ids));
        let mut raw_order = HashMap::with_capacity(ptrs.len());
        let mut prev: Option<&Variant> = None;
        let mut index = 0usize;
        for (raw_var, item) in ptrs {
            let Some(variant) = item else {
                continue;
            };
            if let Some(p) = prev
                && registry.compare(Some(p), Some(variant)) != 0
            {
                index += 1;
            }
            raw_order.insert(raw_var.to_owned(), index);
            prev = Some(variant);
        }
        raw_order
    }

    /// 内部共享的整表全局发射排序实现（对应 Tailwind 4.3.5 `compileCandidates`），
    /// 同时保留每条发射是否合成注入 `content: var(--tw-content)` 的平行标志位。
    fn sort_compiled_emissions_with_flags(
        &mut self,
        batch_raws: &[&str],
        compiled_list: Vec<CompiledCandidate>,
    ) -> (Vec<OrderedEmission>, Vec<bool>) {
        // 与 `variant-mask` 判定表一致：仅当有效去重候选数 > 1 时查 variantOrderMap。
        let variant_order_map: Option<HashMap<String, usize>> = if compiled_list.len() > 1 {
            let has_overflow = compiled_list.iter().any(|c| c.has_overflow_variant);
            if has_overflow {
                Some(self.compute_batch_variant_order(batch_raws, &compiled_list))
            } else {
                Some(self.ensure_variant_order().raw_order.clone())
            }
        } else {
            None
        };

        let mut pairs: Vec<(OrderedEmission, bool)> = Vec::new();
        for compiled in compiled_list {
            let mut mask = VariantMask::empty();
            if let Some(ref map) = variant_order_map {
                let parts = split_top_level(&compiled.raw, ':');
                for &raw_v in &parts[..parts.len().saturating_sub(1)] {
                    if let Some(&rank) = map.get(raw_v) {
                        mask.set_bit(rank);
                    }
                }
            }
            for (emission, injected) in compiled
                .emissions
                .into_iter()
                .zip(compiled.injected_pseudo_content)
            {
                let sort_key = RuleSortKey {
                    variant_mask: mask.clone(),
                    properties: emission.property_sort,
                    candidate: compiled.raw.clone(),
                };
                pairs.push((
                    OrderedEmission {
                        raw: compiled.raw.clone(),
                        variants: compiled.candidate.variants.clone(),
                        important: compiled.candidate.important,
                        root: emission.root,
                        sort_key,
                        nodes: emission.nodes,
                    },
                    injected,
                ));
            }
        }
        pairs.sort_by(|(a, _), (z, _)| compare_rule_sort(&a.sort_key, &z.sort_key));
        pairs.into_iter().unzip()
    }

    fn sort_compiled_emissions(
        &mut self,
        batch_raws: &[&str],
        compiled_list: Vec<CompiledCandidate>,
    ) -> Vec<OrderedEmission> {
        self.sort_compiled_emissions_with_flags(batch_raws, compiled_list)
            .0
    }

    /// 编译一组候选类名并按 Tailwind 4.3.5 `compileCandidates` 规则做发射级全局排序。
    ///
    /// 同一候选的多条发射可与其他候选自由交错，未知或不可编译类名被忽略。
    pub fn compile_candidates(&mut self, classes: &[&str]) -> Vec<OrderedEmission> {
        let mut seen = std::collections::HashSet::with_capacity(classes.len());
        let mut batch_raws = Vec::with_capacity(classes.len());
        let mut compiled_list = Vec::new();
        for &raw in classes {
            if seen.insert(raw) {
                batch_raws.push(raw);
                if let Some(compiled) = self.compile_candidate(raw) {
                    compiled_list.push(compiled);
                }
            }
        }
        self.sort_compiled_emissions(&batch_raws, compiled_list)
    }

    /// 编译并按 [`CapabilityMatrix`] 校验一组候选类名，返回全局排序后的活动发射列表。
    ///
    /// 死 `@supports` 分支会被静态裁剪掉，不进入输出序列；未知类名（如 class hook）被忽略。
    ///
    /// # Errors
    ///
    /// 任一活动候选违反能力矩阵时返回 [`CapabilityError`]。
    pub fn compile_candidates_checked(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
    ) -> Result<Vec<OrderedEmission>, CapabilityError> {
        if let Some(bad) = self.find_over_budget_candidate(classes) {
            return Err(over_budget_ast_capability_error(bad));
        }
        let collected = self
            .collect_sorted_emissions_with_thresholds(classes, Some(matrix))
            .map_err(|(raw, err)| map_lower_err_to_capability(&raw, err))?;
        check_ordered_emissions(
            &collected.ordered,
            &collected.injected_pseudo_content,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
            matrix,
        )
        .map_err(|(raw, err)| map_lower_err_to_capability(&raw, err))?;
        Ok(collected.ordered)
    }

    /// 计算一组候选类名的 Tailwind 4.3.5 级联顺序（对应 `DesignSystem.getClassOrder`）。
    ///
    /// 未知类名或产空规则的候选返回 `None`；有效候选按全局发射排序后的首次出现位置
    /// 分配升序名次 `Some(rank)`。
    pub fn get_class_order(&mut self, classes: &[&str]) -> Vec<(String, Option<usize>)> {
        let ordered = self.compile_candidates(classes);
        let mut ranks: HashMap<&str, usize> = HashMap::new();
        let mut next_rank = 0usize;
        for emission in &ordered {
            ranks.entry(emission.raw.as_str()).or_insert_with(|| {
                let rank = next_rank;
                next_rank += 1;
                rank
            });
        }
        classes
            .iter()
            .map(|&raw| (raw.to_owned(), ranks.get(raw).copied()))
            .collect()
    }

    /// 供下沉桥接模块与批级检查复用：收集去重后的有序发射、对应变体阈值快照与未知类名列表。
    pub(crate) fn collect_sorted_emissions_with_thresholds(
        &mut self,
        classes: &[&str],
        matrix: Option<CapabilityMatrix>,
    ) -> Result<CollectedEmissions, (String, LowerError)> {
        let mut seen = std::collections::HashSet::with_capacity(classes.len());
        let mut batch_raws = Vec::with_capacity(classes.len());
        let mut compiled_list = Vec::new();
        let mut thresholds = HashMap::new();
        let mut unknown = Vec::new();
        let current_matrix = matrix.filter(|m| m.profile() == CapabilityProfile::Current);
        for &raw in classes {
            if !seen.insert(raw) {
                continue;
            }
            batch_raws.push(raw);
            let compiled = match current_matrix {
                Some(m) => {
                    if let Some(mut c) = self.compile_candidate(raw) {
                        let active = c
                            .check_frontend_capability_current(m)
                            .map_err(|err| (c.raw.clone(), err))?;
                        if active
                            && c.emissions
                                .iter()
                                .any(|e| ast_contains_at_supports(&e.nodes))
                        {
                            check_compiled_candidate_lowered(
                                &c.raw,
                                &c.candidate.variants,
                                &c.emissions,
                                &c.injected_pseudo_content,
                                &c.resolved_thresholds,
                                m,
                            )
                            .map_err(|err| (c.raw.clone(), err))?;
                        }
                        c.prune_inactive_supports_for_current(m);
                        Some(c)
                    } else {
                        None
                    }
                }
                None => self.compile_candidate(raw),
            };
            match compiled {
                Some(c) => {
                    if !c.emissions.is_empty() {
                        thresholds.insert(c.raw.clone(), c.resolved_thresholds.clone());
                        compiled_list.push(c);
                    }
                }
                None => unknown.push(raw.to_owned()),
            }
        }
        let (ordered, injected_pseudo_content) =
            self.sort_compiled_emissions_with_flags(&batch_raws, compiled_list);
        Ok(CollectedEmissions {
            ordered,
            injected_pseudo_content,
            thresholds,
            unknown,
        })
    }

    pub(crate) fn theme_lookup(&self) -> &ThemeLookup {
        &self.theme
    }

    #[cfg(test)]
    pub(crate) fn set_variant_cache_limit_for_test(&mut self, limit: usize) {
        self.variant_cache.max_entries = limit;
    }
}

#[cfg(test)]
#[path = "utility_tests.rs"]
mod tests;
