//! 选择器依赖分析、结构匹配咨询记录与树级关系位集索引。
//!
//! 职责划分：
//! - **Parse 阶段（两阶段，不读主题/环境）**：[`prepare_rule_relation_plan`] 从
//!   [`SelectorList`] 与 [`RuleCondition`] 提取纯局部关系复合选择器与每规则依赖摘要，
//!   提交后产出 [`RuleRelationPlan`] 缓存在 [`CompiledRule`](super::sheet::CompiledRule) 上；
//! - **Resolve 阶段**：[`MatchDepRecorder`] 记录结构匹配器咨询过的非主体节点形成反向依赖边；
//!   [`TreeRelationFacts`] 为单棵 [`ElementTree`](super::facts::ElementTree) 维护
//!   `own`、`ancestors`（含自底向上子树剪枝掩码）、`children`/`descendants` 计数与
//!   `preceding`/`following` 分段有序下标，所有匹配均复用 [`super::matcher`] 的单一纯局部求值函数，
//!   杜绝双份实现分叉。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use zenui_css::parser::RuleCondition;
use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, PseudoElement, SelectorList,
    SimpleSelector,
};

use super::facts::{Environment, NodeFacts, NodeId, PseudoStateFlags, TreeNode};
use super::facts_index::{ClassIndex, TreeIndex};
use super::matcher::{
    attr_matches_node, element_matches_tag, match_local_compound, pseudo_state_flag,
};
use super::relation::{
    CompoundId, InternedCompoundEntry, MAX_INTERNED_RELATION_COMPOUNDS, RelationBitset,
    snapshot_active_compounds, try_canonicalize_local_compound,
};

/// 单复合选择器可经位集 O(1) 回答的八条关系轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RelationAxis {
    /// 直接父节点（`A > B`）。
    Parent,
    /// 任意严格祖先（`A B`、`group-*`、`**:`、`in-*`）。
    Ancestor,
    /// 紧邻前序兄弟（`A + B`）。
    PrevSibling,
    /// 任意前序兄弟（`A ~ B`、`peer-*`）。
    Preceding,
    /// 任意直接子节点（`:has(> C)`）。
    Child,
    /// 任意严格后代（`:has(C)`）。
    Descendant,
    /// 紧邻后序兄弟（`:has(+ C)`）。
    NextSibling,
    /// 任意后序兄弟（`:has(~ C)`）。
    Following,
}

/// 规则、样式表或节点汇总后的关系与状态依赖位（Tier-1 纯度，不暴露 `zenui-css` 类型）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelationDeps {
    /// 主体自身读取的伪类状态位（`:hover`/`:active`/`:focus`/`:checked` 等）。
    pub self_states: PseudoStateFlags,
    /// 直接父节点复合位（`A > B`）。
    pub parent_bits: RelationBitset,
    /// 祖先复合位（`A B`）。
    pub ancestor_bits: RelationBitset,
    /// 相邻前序兄弟复合位（`A + B`）。
    pub prev_sibling_bits: RelationBitset,
    /// 通用前序兄弟复合位（`A ~ B`）。
    pub preceding_bits: RelationBitset,
    /// 直接子节点复合位（`:has(> C)`）。
    pub child_bits: RelationBitset,
    /// 后代复合位（`:has(C)`）。
    pub descendant_bits: RelationBitset,
    /// 相邻后序兄弟复合位（`:has(+ C)`）。
    pub next_sibling_bits: RelationBitset,
    /// 通用后序兄弟复合位（`:has(~ C)`）。
    pub following_bits: RelationBitset,
    /// 是否包含需要结构匹配器记录咨询节点反向边的复杂选择器（多组合符链、`:nth-*`、`:empty` 等）。
    pub has_structural_selectors: bool,
    /// 是否包含 `@container` 条件规则。
    pub has_container_queries: bool,
    /// 是否声明了兄弟关系选择器（`+`、`~`、`peer-*`、`:has(+)`、`:has(~)`），
    /// 供窗口化 `For` 挂载期诊断跨未挂载行关系。
    pub has_sibling_relation_selectors: bool,
}

impl RelationDeps {
    /// 按位合并另一份依赖摘要。
    pub fn union_with(&mut self, other: &Self) {
        self.self_states = self.self_states.union(other.self_states);
        self.parent_bits.union_with(&other.parent_bits);
        self.ancestor_bits.union_with(&other.ancestor_bits);
        self.prev_sibling_bits.union_with(&other.prev_sibling_bits);
        self.preceding_bits.union_with(&other.preceding_bits);
        self.child_bits.union_with(&other.child_bits);
        self.descendant_bits.union_with(&other.descendant_bits);
        self.next_sibling_bits.union_with(&other.next_sibling_bits);
        self.following_bits.union_with(&other.following_bits);
        self.has_structural_selectors |= other.has_structural_selectors;
        self.has_container_queries |= other.has_container_queries;
        self.has_sibling_relation_selectors |= other.has_sibling_relation_selectors;
    }

    /// 汇总八条关系轴引用的全部 [`CompoundId`] 位集。
    pub fn all_relation_compounds(&self) -> RelationBitset {
        let mut out = RelationBitset::EMPTY;
        out.union_with(&self.parent_bits);
        out.union_with(&self.ancestor_bits);
        out.union_with(&self.prev_sibling_bits);
        out.union_with(&self.preceding_bits);
        out.union_with(&self.child_bits);
        out.union_with(&self.descendant_bits);
        out.union_with(&self.next_sibling_bits);
        out.union_with(&self.following_bits);
        out
    }

    /// 检查指定关系轴是否订阅了 `id`。
    #[inline]
    pub(crate) fn contains_axis(&self, axis: RelationAxis, id: CompoundId) -> bool {
        match axis {
            RelationAxis::Parent => self.parent_bits.contains(id),
            RelationAxis::Ancestor => self.ancestor_bits.contains(id),
            RelationAxis::PrevSibling => self.prev_sibling_bits.contains(id),
            RelationAxis::Preceding => self.preceding_bits.contains(id),
            RelationAxis::Child => self.child_bits.contains(id),
            RelationAxis::Descendant => self.descendant_bits.contains(id),
            RelationAxis::NextSibling => self.next_sibling_bits.contains(id),
            RelationAxis::Following => self.following_bits.contains(id),
        }
    }

    /// 向指定关系轴登记一个复合选择器位。
    pub(crate) fn insert_axis(&mut self, axis: RelationAxis, id: CompoundId) {
        let bits = match axis {
            RelationAxis::Parent => &mut self.parent_bits,
            RelationAxis::Ancestor => &mut self.ancestor_bits,
            RelationAxis::PrevSibling => &mut self.prev_sibling_bits,
            RelationAxis::Preceding => &mut self.preceding_bits,
            RelationAxis::Child => &mut self.child_bits,
            RelationAxis::Descendant => &mut self.descendant_bits,
            RelationAxis::NextSibling => &mut self.next_sibling_bits,
            RelationAxis::Following => &mut self.following_bits,
        };
        bits.insert(id);
    }
}

/// Phase 1（零全局锁）单表本地关系复合选择器去重与容量护栏。
///
/// 全部样式表构建路径与只读 dry-run 校验路径共用本结构体，确保单表
/// [`MAX_INTERNED_RELATION_COMPOUNDS`] 上限具有单一事实来源且超限时原子回滚。
#[derive(Clone, Debug, Default)]
pub(crate) struct StagedRelationCompounds {
    compounds: Vec<CompoundSelector>,
    index: HashMap<CompoundSelector, usize>,
}

impl StagedRelationCompounds {
    /// 记录当前暂存表长度，供跨多条规则的批提交失败时原子回滚。
    pub(crate) fn checkpoint(&self) -> usize {
        self.compounds.len()
    }

    /// 原子撤销 `saved` 之后新增的全部暂存复合选择器。
    pub(crate) fn rollback(&mut self, saved: usize) {
        for comp in self.compounds.drain(saved..) {
            self.index.remove(&comp);
        }
    }

    /// 分析单条规则的关系依赖并将新增纯局部复合选择器暂存到本地表；超出 4,096 上限时原子回滚。
    pub(crate) fn stage_rule(
        &mut self,
        selector: &SelectorList,
        conditions: &[std::sync::Arc<RuleCondition>],
        match_subject_directly: bool,
    ) -> Result<PreparedRuleRelationPlan, super::sheet::SheetParseError> {
        let saved_len = self.checkpoint();
        let plan = prepare_rule_relation_plan(
            selector,
            conditions,
            match_subject_directly,
            &mut self.compounds,
            &mut self.index,
        );
        if self.compounds.len() > MAX_INTERNED_RELATION_COMPOUNDS {
            self.rollback(saved_len);
            return Err(super::sheet::SheetParseError::RelationCapacity {
                limit: MAX_INTERNED_RELATION_COMPOUNDS,
            });
        }
        Ok(plan)
    }

    pub(crate) fn as_slice(&self) -> &[CompoundSelector] {
        &self.compounds
    }
}

/// Phase 1（无全局锁）暂存的单条规则关系计划；提交批驻留后转为 [`RuleRelationPlan`]。
#[derive(Clone, Debug, Default)]
pub(crate) struct PreparedRuleRelationPlan {
    self_states: PseudoStateFlags,
    staged_axes: Vec<(RelationAxis, usize)>,
    has_structural_selectors: bool,
    has_container_queries: bool,
    has_sibling_relation_selectors: bool,
    has_filterable_subbranches: bool,
}

impl PreparedRuleRelationPlan {
    /// 结合批提交产出的 [`CompoundId`] 切片生成最终不可变 [`RuleRelationPlan`]。
    pub(crate) fn commit(
        self,
        committed_ids: &[CompoundId],
        staged_compounds: &[CompoundSelector],
    ) -> RuleRelationPlan {
        let mut deps = RelationDeps {
            self_states: self.self_states,
            has_structural_selectors: self.has_structural_selectors,
            has_container_queries: self.has_container_queries,
            has_sibling_relation_selectors: self.has_sibling_relation_selectors,
            ..RelationDeps::default()
        };
        let mut compound_lookup: HashMap<CompoundSelector, CompoundId> = HashMap::new();
        for (axis, staged_idx) in self.staged_axes {
            let cid = committed_ids[staged_idx];
            deps.insert_axis(axis, cid);
            compound_lookup
                .entry(staged_compounds[staged_idx].clone())
                .or_insert(cid);
        }
        RuleRelationPlan {
            deps,
            has_filterable_subbranches: self.has_filterable_subbranches,
            compound_lookup,
        }
    }
}

/// 缓存在每条 [`CompiledRule`](super::sheet::CompiledRule) 上的只读关系依赖计划。
#[derive(Clone, Debug, Default)]
pub(crate) struct RuleRelationPlan {
    pub(crate) deps: RelationDeps,
    /// 规则包含可按节点静态主体细粒度剪枝的子分支或回环自重入路径；为 `false` 时走 O(1) 并集快路径。
    pub(crate) has_filterable_subbranches: bool,
    /// 本规则引用的规范纯局部复合选择器到已驻留 [`CompoundId`] 的 O(1) 映射（零锁查询）。
    compound_lookup: HashMap<CompoundSelector, CompoundId>,
}

impl RuleRelationPlan {
    /// 零锁查询纯局部复合选择器对应的 [`CompoundId`]；非纯局部选择器恒返回 `None`。
    pub(crate) fn lookup_compound_id(&self, comp: &CompoundSelector) -> Option<CompoundId> {
        if self.compound_lookup.is_empty() {
            return None;
        }
        let canonical = try_canonicalize_local_compound(comp)?;
        self.compound_lookup.get(&canonical).copied()
    }

    /// 针对具体节点的静态事实重跑统一分析器，将本规则对该节点的精确有效依赖合并入 `out`。
    pub(crate) fn collect_effective_deps_for_node(
        &self,
        selector: &SelectorList,
        conditions: &[std::sync::Arc<RuleCondition>],
        node: &NodeFacts,
        class_index: Option<&ClassIndex>,
        out: &mut RelationDeps,
    ) {
        let mut sink = QueryDepsSink {
            lookup: &self.compound_lookup,
            out,
        };
        analyze_selector_list_core(
            selector,
            conditions,
            false,
            Some((node, class_index)),
            &mut sink,
        );
    }
}

trait DepsSink {
    fn add_self_states(&mut self, states: PseudoStateFlags);
    fn mark_structural(&mut self);
    fn mark_container_queries(&mut self);
    fn mark_sibling_relation(&mut self);
    fn mark_filterable_subbranches(&mut self);
    fn add_axis_compound(&mut self, axis: RelationAxis, canonical: CompoundSelector);
}

struct PrepareDepsSink<'a> {
    plan: PreparedRuleRelationPlan,
    staged_compounds: &'a mut Vec<CompoundSelector>,
    staged_index: &'a mut HashMap<CompoundSelector, usize>,
}

impl DepsSink for PrepareDepsSink<'_> {
    fn add_self_states(&mut self, states: PseudoStateFlags) {
        self.plan.self_states = self.plan.self_states.union(states);
    }

    fn mark_structural(&mut self) {
        self.plan.has_structural_selectors = true;
    }

    fn mark_container_queries(&mut self) {
        self.plan.has_container_queries = true;
    }

    fn mark_sibling_relation(&mut self) {
        self.plan.has_sibling_relation_selectors = true;
    }

    fn mark_filterable_subbranches(&mut self) {
        self.plan.has_filterable_subbranches = true;
    }

    fn add_axis_compound(&mut self, axis: RelationAxis, canonical: CompoundSelector) {
        let idx = intern_canonical_compound(canonical, self.staged_compounds, self.staged_index);
        self.plan.staged_axes.push((axis, idx));
    }
}

struct QueryDepsSink<'a> {
    lookup: &'a HashMap<CompoundSelector, CompoundId>,
    out: &'a mut RelationDeps,
}

impl DepsSink for QueryDepsSink<'_> {
    fn add_self_states(&mut self, states: PseudoStateFlags) {
        self.out.self_states = self.out.self_states.union(states);
    }

    fn mark_structural(&mut self) {
        self.out.has_structural_selectors = true;
    }

    fn mark_container_queries(&mut self) {
        self.out.has_container_queries = true;
    }

    fn mark_sibling_relation(&mut self) {
        self.out.has_sibling_relation_selectors = true;
    }

    fn mark_filterable_subbranches(&mut self) {}

    fn add_axis_compound(&mut self, axis: RelationAxis, canonical: CompoundSelector) {
        if let Some(&cid) = self.lookup.get(&canonical) {
            self.out.insert_axis(axis, cid);
        } else {
            // 剪枝后的复合选择器未在原计划中驻留时回退到结构依赖，与 matcher 的结构匹配回退对齐。
            self.out.has_structural_selectors = true;
        }
    }
}

/// Phase 1 规则分析：提取全部纯局部关系复合选择器（追加并去重到 `staged_compounds`），不锁任何全局池。
pub(crate) fn prepare_rule_relation_plan(
    selector: &SelectorList,
    conditions: &[std::sync::Arc<RuleCondition>],
    match_subject_directly: bool,
    staged_compounds: &mut Vec<CompoundSelector>,
    staged_index: &mut HashMap<CompoundSelector, usize>,
) -> PreparedRuleRelationPlan {
    let mut sink = PrepareDepsSink {
        plan: PreparedRuleRelationPlan::default(),
        staged_compounds,
        staged_index,
    };
    analyze_selector_list_core(
        selector,
        conditions,
        match_subject_directly,
        None,
        &mut sink,
    );
    sink.plan
}

fn intern_canonical_compound(
    canonical: CompoundSelector,
    staged_compounds: &mut Vec<CompoundSelector>,
    staged_index: &mut HashMap<CompoundSelector, usize>,
) -> usize {
    if let Some(&idx) = staged_index.get(&canonical) {
        return idx;
    }
    let idx = staged_compounds.len();
    staged_index.insert(canonical.clone(), idx);
    staged_compounds.push(canonical);
    idx
}

/// 与结构匹配器同源的单伪类直接状态依赖集合（供 `Subject` 与 `SelfReentry` 共享）。
fn direct_pseudo_state_deps(pc: &PseudoClass) -> PseudoStateFlags {
    match pc {
        PseudoClass::AnyLink | PseudoClass::Link => {
            PseudoStateFlags::LINK.union(PseudoStateFlags::VISITED)
        }
        PseudoClass::Defined => PseudoStateFlags::DEFINED,
        PseudoClass::ReadOnly | PseudoClass::ReadWrite => PseudoStateFlags::READ_ONLY
            .union(PseudoStateFlags::READ_WRITE)
            .union(PseudoStateFlags::DISABLED),
        PseudoClass::Scope => PseudoStateFlags::SCOPE.union(PseudoStateFlags::ROOT),
        PseudoClass::HostSelector(_) | PseudoClass::HostContext(_) => PseudoStateFlags::HOST,
        other => pseudo_state_flag(other).unwrap_or(PseudoStateFlags::EMPTY),
    }
}

#[derive(Clone, Copy)]
enum AnalyzeMode {
    /// 当前复合选择器直接在主体节点求值。
    Subject,
    /// 当前复合选择器位于主体之前的非主体祖先/前序兄弟，仅在遇到 `:has()` 或 `:nth-*-child(... of S)` 时可能回环命中主体。
    NonSubjectBackward,
    /// 当前复合选择器位于主体 `:has(...)` 内的严格后代/后序兄弟，仅在遇到反向组合符、`:host-context()`、
    /// `:nth-*-child(... of S)` 或读祖先状态的 `:scope`/`:read-only`/`:read-write` 时可能回环命中主体。
    NonSubjectForward,
    /// 方向已发生反转、可能重新命中主体；静态匹配主体时并入自身状态位，并无条件展开内层嵌套伪类。
    SelfReentry,
}

enum WorkItem<'a> {
    Complex(&'a ComplexSelector, AnalyzeMode),
    Compound(&'a CompoundSelector, AnalyzeMode),
}

/// 统一显式栈选择器依赖分析器：同时驱动 Phase 1 计划构建（无剪枝）与逐节点精细过滤。
///
/// 不变量：凡翻转主体节点任一 `PseudoStateFlags` 位可改变规则匹配结果的伪类/条件（含经非主体 `:has()`、
/// `:nth-*-child(... of S)`、`:host-context()` 或 `:has()` 内反向组合符回环重入主体），
/// 均必然纳入该节点的 `self_states`；纯单向无回环关系规则（如 `.group:hover .row`、`.card:has(> .badge:hover)`）
/// 则保持 `self_states` 为空，避免悬停热路径产生多余重解析。
#[inline]
fn is_sibling_combinator(comb: Combinator) -> bool {
    matches!(
        comb,
        Combinator::NextSibling | Combinator::SubsequentSibling
    )
}

#[inline]
fn has_sibling_combinator(tail: &[(Combinator, CompoundSelector)]) -> bool {
    tail.iter().any(|&(c, _)| is_sibling_combinator(c))
}

fn presence_attr_state_flag(name: &str) -> PseudoStateFlags {
    if name.eq_ignore_ascii_case("data-starting-style") {
        PseudoStateFlags::PRESENCE_STARTING_STYLE
    } else if name.eq_ignore_ascii_case("data-ending-style") {
        PseudoStateFlags::PRESENCE_ENDING_STYLE
    } else if name.eq_ignore_ascii_case("data-entering") {
        PseudoStateFlags::PRESENCE_ENTERING
    } else if name.eq_ignore_ascii_case("data-exiting") {
        PseudoStateFlags::PRESENCE_EXITING
    } else {
        PseudoStateFlags::EMPTY
    }
}

fn analyze_selector_list_core(
    selector: &SelectorList,
    conditions: &[std::sync::Arc<RuleCondition>],
    match_subject_directly: bool,
    filter_node: Option<(&NodeFacts, Option<&ClassIndex>)>,
    sink: &mut impl DepsSink,
) {
    let has_container_queries = conditions
        .iter()
        .any(|c| matches!(c.as_ref(), RuleCondition::Container(_)));
    let has_starting_style = conditions
        .iter()
        .any(|c| matches!(c.as_ref(), RuleCondition::StartingStyle));
    if match_subject_directly {
        if has_container_queries {
            sink.mark_container_queries();
        }
        if has_starting_style {
            sink.add_self_states(PseudoStateFlags::STARTING_STYLE);
        }
        return;
    }
    if selector.selectors.len() > 1 {
        sink.mark_filterable_subbranches();
    }
    let mut any_branch_matched = false;
    let mut stack: Vec<WorkItem<'_>> = Vec::with_capacity(selector.selectors.len() * 2);
    for complex in selector.selectors.iter().rev() {
        stack.push(WorkItem::Complex(complex, AnalyzeMode::Subject));
    }

    while let Some(item) = stack.pop() {
        match item {
            WorkItem::Complex(complex, AnalyzeMode::Subject) => {
                if matches!(
                    complex.subject().pseudo_element.as_ref(),
                    Some(pe)
                        if !matches!(
                            pe,
                            PseudoElement::Before
                                | PseudoElement::After
                                | PseudoElement::Placeholder
                                | PseudoElement::Selection
                        )
                ) {
                    continue;
                }
                if let Some((node, ci)) = filter_node
                    && !compound_static_may_match(complex.subject(), node, ci)
                {
                    continue;
                }
                any_branch_matched = true;
                if !complex.tail.is_empty() {
                    if has_sibling_combinator(&complex.tail) {
                        sink.mark_sibling_relation();
                    }
                    if complex.tail.len() == 1
                        && let Some(canonical) = try_canonicalize_local_compound(&complex.head)
                    {
                        let axis = match complex.tail[0].0 {
                            Combinator::Child => RelationAxis::Parent,
                            Combinator::Descendant => RelationAxis::Ancestor,
                            Combinator::NextSibling => RelationAxis::PrevSibling,
                            Combinator::SubsequentSibling => RelationAxis::Preceding,
                        };
                        sink.add_axis_compound(axis, canonical);
                    } else {
                        sink.mark_structural();
                        stack.push(WorkItem::Compound(
                            &complex.head,
                            AnalyzeMode::NonSubjectBackward,
                        ));
                        stack.extend(
                            complex.tail[..complex.tail.len() - 1].iter().map(|(_, m)| {
                                WorkItem::Compound(m, AnalyzeMode::NonSubjectBackward)
                            }),
                        );
                    }
                }
                stack.push(WorkItem::Compound(complex.subject(), AnalyzeMode::Subject));
            }
            WorkItem::Complex(
                complex,
                mode @ (AnalyzeMode::NonSubjectBackward | AnalyzeMode::SelfReentry),
            ) => {
                if has_sibling_combinator(&complex.tail) {
                    sink.mark_sibling_relation();
                }
                stack.push(WorkItem::Compound(&complex.head, mode));
                stack.extend(
                    complex
                        .tail
                        .iter()
                        .map(|(_, c)| WorkItem::Compound(c, mode)),
                );
            }
            WorkItem::Complex(complex, AnalyzeMode::NonSubjectForward) => {
                if has_sibling_combinator(&complex.tail) {
                    sink.mark_sibling_relation();
                }
                stack.push(WorkItem::Compound(
                    complex.subject(),
                    AnalyzeMode::NonSubjectForward,
                ));
                if !complex.tail.is_empty() {
                    sink.mark_filterable_subbranches();
                    stack.push(WorkItem::Compound(&complex.head, AnalyzeMode::SelfReentry));
                    stack.extend(
                        complex.tail[..complex.tail.len() - 1]
                            .iter()
                            .map(|(_, mid)| WorkItem::Compound(mid, AnalyzeMode::SelfReentry)),
                    );
                }
            }
            WorkItem::Compound(comp, AnalyzeMode::Subject) => {
                for simple in &comp.simples {
                    if let SimpleSelector::Attribute(attr) = simple {
                        let flag = presence_attr_state_flag(&attr.name);
                        if !flag.is_empty() {
                            sink.add_self_states(flag);
                        }
                        continue;
                    }
                    let SimpleSelector::PseudoClass(pc) = simple else {
                        continue;
                    };
                    match pc {
                        PseudoClass::Is(list) | PseudoClass::Where(list) => {
                            if list.len() > 1 {
                                sink.mark_filterable_subbranches();
                            }
                            for branch in list {
                                stack.push(WorkItem::Complex(branch, AnalyzeMode::Subject));
                            }
                        }
                        PseudoClass::Not(list) => {
                            if !list.is_empty() {
                                sink.mark_filterable_subbranches();
                            }
                            for branch in list {
                                stack.push(WorkItem::Complex(branch, AnalyzeMode::Subject));
                            }
                        }
                        PseudoClass::Has(rels) => {
                            for rel in rels {
                                let leading = rel.leading.unwrap_or(Combinator::Descendant);
                                if is_sibling_combinator(leading)
                                    || has_sibling_combinator(&rel.selector.tail)
                                {
                                    sink.mark_sibling_relation();
                                }
                                if rel.selector.tail.is_empty()
                                    && let Some(canonical) =
                                        try_canonicalize_local_compound(&rel.selector.head)
                                {
                                    let axis = match leading {
                                        Combinator::Child => RelationAxis::Child,
                                        Combinator::Descendant => RelationAxis::Descendant,
                                        Combinator::NextSibling => RelationAxis::NextSibling,
                                        Combinator::SubsequentSibling => RelationAxis::Following,
                                    };
                                    sink.add_axis_compound(axis, canonical);
                                } else {
                                    sink.mark_structural();
                                    stack.push(WorkItem::Compound(
                                        &rel.selector.head,
                                        AnalyzeMode::NonSubjectForward,
                                    ));
                                    stack.extend(rel.selector.tail.iter().map(|(_, c)| {
                                        WorkItem::Compound(c, AnalyzeMode::NonSubjectForward)
                                    }));
                                }
                            }
                        }
                        PseudoClass::HostSelector(inner) => {
                            sink.add_self_states(PseudoStateFlags::HOST);
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::Subject));
                        }
                        PseudoClass::HostContext(inner) => {
                            sink.mark_structural();
                            sink.mark_filterable_subbranches();
                            sink.add_self_states(PseudoStateFlags::HOST);
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::SelfReentry));
                        }
                        PseudoClass::NthChildOf(_, filter)
                        | PseudoClass::NthLastChildOf(_, filter) => {
                            sink.mark_structural();
                            sink.mark_filterable_subbranches();
                            stack.extend(
                                filter
                                    .iter()
                                    .map(|b| WorkItem::Complex(b, AnalyzeMode::SelfReentry)),
                            );
                        }
                        PseudoClass::Empty
                        | PseudoClass::Scope
                        | PseudoClass::Root
                        | PseudoClass::Dir(_)
                        | PseudoClass::Lang(_)
                        | PseudoClass::ReadOnly
                        | PseudoClass::ReadWrite
                        | PseudoClass::FirstChild
                        | PseudoClass::LastChild
                        | PseudoClass::OnlyChild
                        | PseudoClass::FirstOfType
                        | PseudoClass::LastOfType
                        | PseudoClass::OnlyOfType
                        | PseudoClass::NthChild(_)
                        | PseudoClass::NthLastChild(_)
                        | PseudoClass::NthOfType(_)
                        | PseudoClass::NthLastOfType(_) => {
                            sink.mark_structural();
                            sink.add_self_states(direct_pseudo_state_deps(pc));
                        }
                        other => {
                            sink.add_self_states(direct_pseudo_state_deps(other));
                        }
                    }
                }
            }
            WorkItem::Compound(
                comp,
                mode @ (AnalyzeMode::NonSubjectBackward | AnalyzeMode::SelfReentry),
            ) => {
                let is_reentry = matches!(mode, AnalyzeMode::SelfReentry);
                let local_may_hit_subject = is_reentry
                    && filter_node
                        .is_none_or(|(node, ci)| compound_static_may_match(comp, node, ci));
                for simple in &comp.simples {
                    if let SimpleSelector::Attribute(attr) = simple {
                        let flag = presence_attr_state_flag(&attr.name);
                        if !flag.is_empty() && (!is_reentry || local_may_hit_subject) {
                            sink.add_self_states(flag);
                        }
                        continue;
                    }
                    let SimpleSelector::PseudoClass(pc) = simple else {
                        continue;
                    };
                    if is_reentry {
                        if local_may_hit_subject {
                            sink.add_self_states(direct_pseudo_state_deps(pc));
                        } else if matches!(pc, PseudoClass::Scope) {
                            sink.add_self_states(PseudoStateFlags::SCOPE);
                        } else if matches!(pc, PseudoClass::ReadOnly | PseudoClass::ReadWrite) {
                            sink.add_self_states(PseudoStateFlags::DISABLED);
                        }
                    }
                    match pc {
                        PseudoClass::Has(rels) => {
                            if !is_reentry {
                                sink.mark_filterable_subbranches();
                            }
                            for rel in rels {
                                if is_sibling_combinator(
                                    rel.leading.unwrap_or(Combinator::Descendant),
                                ) {
                                    sink.mark_sibling_relation();
                                }
                                stack.push(WorkItem::Complex(
                                    &rel.selector,
                                    AnalyzeMode::SelfReentry,
                                ));
                            }
                        }
                        PseudoClass::NthChildOf(_, filter)
                        | PseudoClass::NthLastChildOf(_, filter) => {
                            if !is_reentry {
                                sink.mark_filterable_subbranches();
                            }
                            stack.extend(
                                filter
                                    .iter()
                                    .map(|b| WorkItem::Complex(b, AnalyzeMode::SelfReentry)),
                            );
                        }
                        PseudoClass::Is(list)
                        | PseudoClass::Where(list)
                        | PseudoClass::Not(list) => {
                            stack.extend(list.iter().map(|b| WorkItem::Complex(b, mode)));
                        }
                        PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
                            stack.push(WorkItem::Compound(inner, mode));
                        }
                        _ => {}
                    }
                }
            }
            WorkItem::Compound(comp, AnalyzeMode::NonSubjectForward) => {
                for simple in &comp.simples {
                    let SimpleSelector::PseudoClass(pc) = simple else {
                        continue;
                    };
                    match pc {
                        PseudoClass::Is(list)
                        | PseudoClass::Where(list)
                        | PseudoClass::Not(list) => {
                            stack.extend(
                                list.iter()
                                    .map(|b| WorkItem::Complex(b, AnalyzeMode::NonSubjectForward)),
                            );
                        }
                        PseudoClass::Has(rels) => {
                            for rel in rels {
                                if is_sibling_combinator(
                                    rel.leading.unwrap_or(Combinator::Descendant),
                                ) || has_sibling_combinator(&rel.selector.tail)
                                {
                                    sink.mark_sibling_relation();
                                }
                                stack.push(WorkItem::Compound(
                                    &rel.selector.head,
                                    AnalyzeMode::NonSubjectForward,
                                ));
                                stack.extend(rel.selector.tail.iter().map(|(_, c)| {
                                    WorkItem::Compound(c, AnalyzeMode::NonSubjectForward)
                                }));
                            }
                        }
                        PseudoClass::HostSelector(inner) => {
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::NonSubjectForward));
                        }
                        PseudoClass::HostContext(inner) => {
                            sink.mark_filterable_subbranches();
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::SelfReentry));
                        }
                        PseudoClass::NthChildOf(_, filter)
                        | PseudoClass::NthLastChildOf(_, filter) => {
                            sink.mark_filterable_subbranches();
                            stack.extend(
                                filter
                                    .iter()
                                    .map(|b| WorkItem::Complex(b, AnalyzeMode::SelfReentry)),
                            );
                        }
                        PseudoClass::Scope => sink.add_self_states(PseudoStateFlags::SCOPE),
                        PseudoClass::ReadOnly | PseudoClass::ReadWrite => {
                            sink.add_self_states(PseudoStateFlags::DISABLED);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if has_container_queries && (filter_node.is_none() || any_branch_matched) {
        sink.mark_container_queries();
    }
    if has_starting_style && (filter_node.is_none() || any_branch_matched) {
        sink.add_self_states(PseudoStateFlags::STARTING_STYLE);
    }
}

/// 静态主体过滤：仅依据节点不随悬停/按下/焦点改变的静态事实（tag、`#id`、`.class`、`[attr]`），
/// 保守判定选择器列表是否可能命中 `node`。
///
/// 凡涉及 `:not(...)` 或非静态伪类均保守返回 `true`，绝不产生假阴性漏订阅；
/// 对共享组件 `css!` 作用域表的无关兄弟节点（例如 `.group:hover .badge` 面对 `.row`）
/// 可精准剪除无关订阅，避免整组件兄弟被错误唤醒。
pub(crate) fn selector_list_static_subject_may_match(
    list: &SelectorList,
    node: &NodeFacts,
    class_index: Option<&ClassIndex>,
) -> bool {
    list.selectors
        .iter()
        .any(|complex| compound_static_may_match(complex.subject(), node, class_index))
}

fn compound_static_may_match(
    comp: &CompoundSelector,
    node: &NodeFacts,
    class_index: Option<&ClassIndex>,
) -> bool {
    if !element_matches_tag(comp.element.as_ref(), &node.tag) {
        return false;
    }
    for simple in &comp.simples {
        match simple {
            SimpleSelector::Nesting => return false,
            SimpleSelector::Class(c) => {
                if !super::facts_index::has_class_for_node(node, class_index, c) {
                    return false;
                }
            }
            SimpleSelector::Id(id) => {
                if node.effective_id() != Some(id.as_str()) {
                    return false;
                }
            }
            SimpleSelector::Attribute(attr) => {
                if !presence_attr_state_flag(&attr.name).is_empty() {
                    continue;
                }
                if !attr_matches_node(attr, node) {
                    return false;
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::Is(list) | PseudoClass::Where(list)) => {
                if list.is_empty()
                    || !list
                        .iter()
                        .any(|c| compound_static_may_match(c.subject(), node, class_index))
                {
                    return false;
                }
            }
            // `:not(...)`、`:has(...)` 与全部伪类保持保守通过，绝不假阴性跳过。
            SimpleSelector::PseudoClass(_) => {}
        }
    }
    true
}

/// 结构匹配器咨询节点记录器：记录本次求值实际读取过事实的非主体节点，形成精确反向依赖边。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchDepRecorder {
    consulted: Vec<NodeId>,
    budget_exhausted: bool,
}

impl MatchDepRecorder {
    /// 创建空的依赖记录器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录匹配过程中实际咨询过的节点。
    #[inline]
    pub(crate) fn record(&mut self, id: NodeId) {
        self.consulted.push(id);
    }

    /// 标记单次匹配触发了步数上限（调用方须对本节点采取保守失效策略）。
    #[inline]
    pub(crate) fn mark_budget_exhausted(&mut self) {
        self.budget_exhausted = true;
    }

    /// 是否曾触发匹配步数上限。
    pub const fn budget_exhausted(&self) -> bool {
        self.budget_exhausted
    }

    /// 返回排序去重且排除 `subject` 自身后的咨询节点列表（确定性顺序）。
    pub fn into_consulted_excluding(mut self, subject: NodeId) -> (Vec<NodeId>, bool) {
        self.consulted.retain(|&id| id != subject);
        self.consulted.sort_unstable();
        self.consulted.dedup();
        (self.consulted, self.budget_exhausted)
    }

    /// 借用视图：返回当前累积的原始咨询节点切片（供单元测试核查）。
    pub fn raw_consulted(&self) -> &[NodeId] {
        &self.consulted
    }
}

/// 节点在所属父级分段兄弟链中的坐标 `(parent, segment, ordinal)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct SiblingCoord {
    parent: Option<NodeId>,
    segment: u32,
    ordinal: usize,
}

/// 单棵 [`ElementTree`](super::facts::ElementTree) 的增量关系事实位集索引。
///
/// 仅在树内存在至少一个关系位集订阅时分配；`ElementTree::node_mut` 自动清空本索引，
/// 而保留场景的 `set_interaction_states` 与本索引同步增量更新，确保零陈旧命中。
/// 兄弟分段键：`(父节点, 分段号, 复合选择器位)`。
type SiblingBucketKey = (Option<NodeId>, u32, CompoundId);

/// 按兄弟分段登记的订阅者列表（条目按分段内顺序号升序排列）。
type SiblingSubscriberMap = HashMap<SiblingBucketKey, Vec<(usize, NodeId)>>;

#[derive(Clone, Debug)]
pub(crate) struct TreeRelationFacts {
    /// 快照后的树内激活复合选择器（帧路径零全局锁）。
    active_entries: Vec<(CompoundId, InternedCompoundEntry)>,
    /// 每节点有效依赖摘要（按 `NodeId::index()` 索引）。
    node_deps: Vec<RelationDeps>,
    /// 每节点自身匹配的关系复合位集。
    own: Vec<RelationBitset>,
    /// 每节点严格祖先的 `own` 并集；树内无 `ancestor_bits` 订阅时为空 `Vec`。
    ancestors: Vec<RelationBitset>,
    /// 自底向上维护的子树 `ancestor_bits` 掩码，用于 O(1) 剪枝无关子树。
    subtree_ancestor_deps: Vec<RelationBitset>,
    /// 树内全部直接子依赖位（`:has(> C)`）。
    tree_child_deps: RelationBitset,
    /// 树内全部后代依赖位（`:has(C)`）。
    tree_descendant_deps: RelationBitset,
    /// 仅对 `tree_child_deps` 内的位维护每节点直接子命中计数（免疫高扇出父节点）。
    child_counts: Vec<BTreeMap<CompoundId, u32>>,
    /// 仅对 `tree_descendant_deps` 内的位维护每节点严格后代命中计数（O(depth) 增量更新）。
    descendant_counts: Vec<BTreeMap<CompoundId, u32>>,
    /// 每节点所属的分段作者兄弟坐标（跳过合成 spacer 且在窗口化未挂载边界分段）。
    sibling_coords: Vec<Option<SiblingCoord>>,
    /// 按 `(parent, segment)` 记录需要维护 `preceding`/`following` 下标集的位集。
    segment_tracked_bits: HashMap<(Option<NodeId>, u32), RelationBitset>,
    /// 仅对被订阅的 `(parent, segment, bit)` 维护匹配兄弟的有序下标集合。
    sibling_bit_indices: HashMap<SiblingBucketKey, BTreeSet<usize>>,
    /// 订阅 `preceding` 关系的兄弟列表（按 `ordinal` 升序）。
    preceding_subscribers: SiblingSubscriberMap,
    /// 订阅 `following` 关系的兄弟列表（按 `ordinal` 升序）。
    following_subscribers: SiblingSubscriberMap,
    /// 订阅直接父节点 `parent_bits` 的子节点列表。
    parent_subscribers: HashMap<(NodeId, CompoundId), Vec<NodeId>>,
}

impl TreeRelationFacts {
    /// 为整棵冻结拓扑树构建一次 O(N) 关系位集索引；若树内无任何关系复合位则返回 `None`（零分配）。
    pub(crate) fn build(
        nodes: &[TreeNode],
        tree_index: &TreeIndex,
        node_deps: Vec<RelationDeps>,
        env: &Environment,
    ) -> Option<Self> {
        let len = nodes.len();
        debug_assert_eq!(len, node_deps.len());

        let mut active_compounds = RelationBitset::EMPTY;
        let mut tree_ancestor_deps = RelationBitset::EMPTY;
        let mut tree_child_deps = RelationBitset::EMPTY;
        let mut tree_descendant_deps = RelationBitset::EMPTY;
        for deps in &node_deps {
            active_compounds.union_with(&deps.all_relation_compounds());
            tree_ancestor_deps.union_with(&deps.ancestor_bits);
            tree_child_deps.union_with(&deps.child_bits);
            tree_descendant_deps.union_with(&deps.descendant_bits);
        }
        if active_compounds.is_empty() {
            return None;
        }

        let active_entries = snapshot_active_compounds(&active_compounds);

        // 1. 计算每个有父作者节点的分段兄弟坐标（独立根节点 `parent == None` 不存在兄弟链，
        //    跳过合成 spacer 本身但仍为挂载在 spacer 下的非 spacer 子节点建立兄弟坐标，
        //    按 `sibling_segment` 隔离窗口化断档，与结构匹配器保持严格一致）。
        let mut sibling_coords = vec![None; len];
        for (i, node) in nodes.iter().enumerate() {
            if node.children.is_empty() {
                continue;
            }
            let mut seg_ord: HashMap<u32, usize> = HashMap::new();
            for &child in &node.children {
                let ci = child.index();
                if let Some(cn) = nodes.get(ci)
                    && !cn.synthetic_spacer
                {
                    let ord = seg_ord.entry(cn.sibling_segment).or_insert(0);
                    sibling_coords[ci] = Some(SiblingCoord {
                        parent: Some(NodeId::from_index(i)),
                        segment: cn.sibling_segment,
                        ordinal: *ord,
                    });
                    *ord += 1;
                }
            }
        }

        // 2. 登记父订阅表与分段兄弟订阅表。
        let mut segment_tracked_bits: HashMap<(Option<NodeId>, u32), RelationBitset> =
            HashMap::new();
        let mut preceding_subscribers: SiblingSubscriberMap = HashMap::new();
        let mut following_subscribers: SiblingSubscriberMap = HashMap::new();
        let mut parent_subscribers: HashMap<(NodeId, CompoundId), Vec<NodeId>> = HashMap::new();

        for (i, deps) in node_deps.iter().enumerate() {
            let id = NodeId::from_index(i);
            if !deps.parent_bits.is_empty()
                && let Some(parent) = nodes[i].parent
            {
                for bit in deps.parent_bits.iter_ones() {
                    parent_subscribers
                        .entry((parent, bit))
                        .or_default()
                        .push(id);
                }
            }
            if let Some(coord) = sibling_coords[i] {
                if !deps.preceding_bits.is_empty() {
                    let tracked = segment_tracked_bits
                        .entry((coord.parent, coord.segment))
                        .or_default();
                    tracked.union_with(&deps.preceding_bits);
                    for bit in deps.preceding_bits.iter_ones() {
                        preceding_subscribers
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .push((coord.ordinal, id));
                    }
                }
                if !deps.following_bits.is_empty() {
                    let tracked = segment_tracked_bits
                        .entry((coord.parent, coord.segment))
                        .or_default();
                    tracked.union_with(&deps.following_bits);
                    for bit in deps.following_bits.iter_ones() {
                        following_subscribers
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .push((coord.ordinal, id));
                    }
                }
            }
        }
        for list in preceding_subscribers.values_mut() {
            list.sort_unstable_by_key(|&(ord, id)| (ord, id));
        }
        for list in following_subscribers.values_mut() {
            list.sort_unstable_by_key(|&(ord, id)| (ord, id));
        }

        // 3. 自顶向下计算 `own`、`ancestors` 与兄弟分段下标集合（`parent_idx < i` 严格成立）。
        let track_ancestors = !tree_ancestor_deps.is_empty();
        let mut own = vec![RelationBitset::EMPTY; len];
        let mut ancestors = if track_ancestors {
            vec![RelationBitset::EMPTY; len]
        } else {
            Vec::new()
        };
        let mut sibling_bit_indices: HashMap<(Option<NodeId>, u32, CompoundId), BTreeSet<usize>> =
            HashMap::new();

        for (i, node) in nodes.iter().enumerate() {
            let id = NodeId::from_index(i);
            // 叶子 spacer 跳过求值；若外部调用方在 spacer 下挂接了子节点，仍计算 `own`
            // 使其子节点的 `Parent`/`Ancestor` 位集查询与结构匹配器严格一致。
            if !node.synthetic_spacer || !node.children.is_empty() {
                let class_idx = tree_index.class_index(id);
                let mut bits = RelationBitset::EMPTY;
                for (cid, entry) in &active_entries {
                    if match_local_compound(&entry.selector, &node.facts, class_idx, env) {
                        bits.insert(*cid);
                    }
                }
                if let Some(coord) = sibling_coords[i]
                    && let Some(tracked) = segment_tracked_bits.get(&(coord.parent, coord.segment))
                {
                    let matched = bits.bitand(tracked);
                    for bit in matched.iter_ones() {
                        sibling_bit_indices
                            .entry((coord.parent, coord.segment, bit))
                            .or_default()
                            .insert(coord.ordinal);
                    }
                }
                own[i] = bits;
            }
            if track_ancestors && let Some(parent) = node.parent {
                let mut ancestor = ancestors[parent.index()].clone();
                ancestor.union_with(&own[parent.index()]);
                ancestors[i] = ancestor;
            }
        }

        // 4. 自底向上计算 `subtree_ancestor_deps` 与 `child_counts`/`descendant_counts`。
        let mut subtree_ancestor_deps = if track_ancestors {
            node_deps.iter().map(|d| d.ancestor_bits.clone()).collect()
        } else {
            Vec::new()
        };
        let mut child_counts = if !tree_child_deps.is_empty() {
            vec![BTreeMap::new(); len]
        } else {
            Vec::new()
        };
        let mut descendant_counts = if !tree_descendant_deps.is_empty() {
            vec![BTreeMap::new(); len]
        } else {
            Vec::new()
        };

        for i in (0..len).rev() {
            let Some(parent) = nodes[i].parent else {
                continue;
            };
            let pi = parent.index();
            if track_ancestors {
                let child_sub = subtree_ancestor_deps[i].clone();
                subtree_ancestor_deps[pi].union_with(&child_sub);
            }
            if !tree_child_deps.is_empty() && !nodes[i].synthetic_spacer {
                let matched_child = own[i].bitand(&tree_child_deps);
                for bit in matched_child.iter_ones() {
                    *child_counts[pi].entry(bit).or_insert(0) += 1;
                }
            }
            if !tree_descendant_deps.is_empty() && !nodes[i].synthetic_spacer {
                let matched_desc = own[i].bitand(&tree_descendant_deps);
                for bit in matched_desc.iter_ones() {
                    *descendant_counts[pi].entry(bit).or_insert(0) += 1;
                }
                let child_desc: Vec<(CompoundId, u32)> =
                    descendant_counts[i].iter().map(|(&k, &v)| (k, v)).collect();
                for (bit, cnt) in child_desc {
                    *descendant_counts[pi].entry(bit).or_insert(0) += cnt;
                }
            }
        }

        Some(Self {
            active_entries,
            node_deps,
            own,
            ancestors,
            subtree_ancestor_deps,
            tree_child_deps,
            tree_descendant_deps,
            child_counts,
            descendant_counts,
            sibling_coords,
            segment_tracked_bits,
            sibling_bit_indices,
            preceding_subscribers,
            following_subscribers,
            parent_subscribers,
        })
    }

    /// O(1) 查询指定节点在目标关系轴上是否命中 `cid`。
    ///
    /// 仅当该节点确实订阅了 `(axis, cid)` 时才返回 `Some(bool)`，否则返回 `None`
    /// 让调用方无缝回退到结构匹配器，杜绝未订阅外部样式表误读剪枝槽位。
    pub(crate) fn matches_axis(
        &self,
        nodes: &[TreeNode],
        node: NodeId,
        axis: RelationAxis,
        cid: CompoundId,
    ) -> Option<bool> {
        if !self
            .node_deps
            .get(node.index())
            .is_some_and(|deps| deps.contains_axis(axis, cid))
        {
            return None;
        }
        let tn = nodes.get(node.index())?;
        let matched = match axis {
            RelationAxis::Parent => tn
                .parent
                .is_some_and(|p| self.own.get(p.index()).is_some_and(|b| b.contains(cid))),
            RelationAxis::Ancestor => self
                .ancestors
                .get(node.index())
                .is_some_and(|b| b.contains(cid)),
            RelationAxis::PrevSibling => tn
                .prev_sibling
                .is_some_and(|s| self.own.get(s.index()).is_some_and(|b| b.contains(cid))),
            RelationAxis::NextSibling => tn
                .next_sibling
                .is_some_and(|s| self.own.get(s.index()).is_some_and(|b| b.contains(cid))),
            RelationAxis::Child => self
                .child_counts
                .get(node.index())
                .and_then(|m| m.get(&cid))
                .is_some_and(|&c| c > 0),
            RelationAxis::Descendant => self
                .descendant_counts
                .get(node.index())
                .and_then(|m| m.get(&cid))
                .is_some_and(|&c| c > 0),
            RelationAxis::Preceding => self
                .sibling_coords
                .get(node.index())
                .copied()
                .flatten()
                .is_some_and(|coord| {
                    self.sibling_bit_indices
                        .get(&(coord.parent, coord.segment, cid))
                        .and_then(|set| set.first())
                        .is_some_and(|&min_ord| min_ord < coord.ordinal)
                }),
            RelationAxis::Following => self
                .sibling_coords
                .get(node.index())
                .copied()
                .flatten()
                .is_some_and(|coord| {
                    self.sibling_bit_indices
                        .get(&(coord.parent, coord.segment, cid))
                        .and_then(|set| set.last())
                        .is_some_and(|&max_ord| max_ord > coord.ordinal)
                }),
        };
        Some(matched)
    }

    /// 节点事实更新后增量同步位集并将受影响的关系依赖节点写入 `dirty_out`。
    ///
    /// - `changed_states` 非空且 `full_facts_changed == false` 时，仅重评估 `state_deps` 与
    ///   `changed_states` 有交集的激活复合选择器；
    /// - 全部八条轴均按订阅掩码剪枝，不触发全树扫描。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_node(
        &mut self,
        node_id: NodeId,
        changed_states: PseudoStateFlags,
        full_facts_changed: bool,
        nodes: &[TreeNode],
        tree_index: &TreeIndex,
        env: &Environment,
        dirty_out: &mut BTreeSet<NodeId>,
    ) {
        let idx = node_id.index();
        let Some(node) = nodes.get(idx) else {
            return;
        };
        if node.synthetic_spacer && node.children.is_empty() {
            return;
        }
        let class_idx = tree_index.class_index(node_id);
        let old_own = self.own[idx].clone();
        let mut new_own = old_own.clone();
        for (cid, entry) in &self.active_entries {
            if !full_facts_changed && (entry.state_deps.bits() & changed_states.bits()) == 0 {
                continue;
            }
            if match_local_compound(&entry.selector, &node.facts, class_idx, env) {
                new_own.insert(*cid);
            } else {
                new_own.remove(*cid);
            }
        }
        let delta = old_own.xor(&new_own);
        if delta.is_empty() {
            return;
        }
        self.own[idx] = new_own;

        // 1. 直接父节点订阅者（`A > B` / `*:`）。
        for bit in delta.iter_ones() {
            if let Some(subs) = self.parent_subscribers.get(&(node_id, bit)) {
                for &child in subs {
                    dirty_out.insert(child);
                }
            }
        }

        // 2. 后代祖先位传播（`A B` / `group-*` / `**:` / `in-*`），按 `subtree_ancestor_deps` O(1) 剪枝。
        if !self.ancestors.is_empty() {
            let mut prop_delta = RelationBitset::EMPTY;
            for bit in delta.iter_ones() {
                if !self.ancestors[idx].contains(bit) {
                    prop_delta.insert(bit);
                }
            }
            if !prop_delta.is_empty() {
                let mut stack: Vec<(NodeId, RelationBitset)> = Vec::new();
                for &child in &node.children {
                    let child_d = prop_delta.bitand(&self.subtree_ancestor_deps[child.index()]);
                    if !child_d.is_empty() {
                        stack.push((child, child_d));
                    }
                }
                while let Some((cur, d)) = stack.pop() {
                    let ci = cur.index();
                    // 更新 `ancestors[cur]` 中发生实际翻转的位。
                    for bit in d.iter_ones() {
                        if self.ancestors[ci].contains(bit) {
                            self.ancestors[ci].remove(bit);
                        } else {
                            self.ancestors[ci].insert(bit);
                        }
                    }
                    if self.node_deps[ci].ancestor_bits.intersects(&d) {
                        dirty_out.insert(cur);
                    }
                    // 若 `cur` 自身已置位某位，其后代的 `ancestors` 仍可见该位，不再向下传播该位。
                    let mut next_d = RelationBitset::EMPTY;
                    for bit in d.iter_ones() {
                        if !self.own[ci].contains(bit) {
                            next_d.insert(bit);
                        }
                    }
                    if !next_d.is_empty() {
                        for &grandchild in &nodes[ci].children {
                            let gc_d =
                                next_d.bitand(&self.subtree_ancestor_deps[grandchild.index()]);
                            if !gc_d.is_empty() {
                                stack.push((grandchild, gc_d));
                            }
                        }
                    }
                }
            }
        }

        // 3. 直接子节点计数（`:has(> C)`，O(1)）。
        if !self.tree_child_deps.is_empty()
            && !node.synthetic_spacer
            && let Some(parent) = node.parent
        {
            let pi = parent.index();
            let relevant = delta.bitand(&self.tree_child_deps);
            for bit in relevant.iter_ones() {
                let added = self.own[idx].contains(bit);
                let flipped = adjust_count(&mut self.child_counts[pi], bit, added);
                if flipped && self.node_deps[pi].child_bits.contains(bit) {
                    dirty_out.insert(parent);
                }
            }
        }

        // 4. 后代计数（`:has(C)`，沿父链 O(depth)；合成 spacer 阻断子树继续向上透传，与匹配器一致）。
        if !self.tree_descendant_deps.is_empty() && !node.synthetic_spacer {
            let relevant = delta.bitand(&self.tree_descendant_deps);
            if !relevant.is_empty() {
                let mut cursor = node.parent;
                while let Some(ancestor) = cursor {
                    let ai = ancestor.index();
                    for bit in relevant.iter_ones() {
                        let added = self.own[idx].contains(bit);
                        let flipped = adjust_count(&mut self.descendant_counts[ai], bit, added);
                        if flipped && self.node_deps[ai].descendant_bits.contains(bit) {
                            dirty_out.insert(ancestor);
                        }
                    }
                    if nodes[ai].synthetic_spacer {
                        break;
                    }
                    cursor = nodes[ai].parent;
                }
            }
        }

        // 5. 相邻兄弟（`+` 与 `:has(+ C)`，O(1)）。
        if let Some(next_sib) = node.next_sibling
            && self.node_deps[next_sib.index()]
                .prev_sibling_bits
                .intersects(&delta)
        {
            dirty_out.insert(next_sib);
        }
        if let Some(prev_sib) = node.prev_sibling
            && self.node_deps[prev_sib.index()]
                .next_sibling_bits
                .intersects(&delta)
        {
            dirty_out.insert(prev_sib);
        }

        // 6. 通用兄弟（`~`/`peer-*` 与 `:has(~ C)`，分段有序下标 O(log m)）。
        if let Some(coord) = self.sibling_coords[idx]
            && let Some(tracked) = self
                .segment_tracked_bits
                .get(&(coord.parent, coord.segment))
        {
            let relevant = delta.bitand(tracked);
            for bit in relevant.iter_ones() {
                let key = (coord.parent, coord.segment, bit);
                let set = self.sibling_bit_indices.entry(key).or_default();
                let old_min = set.first().copied();
                let old_max = set.last().copied();
                if self.own[idx].contains(bit) {
                    set.insert(coord.ordinal);
                } else {
                    set.remove(&coord.ordinal);
                }
                let new_min = set.first().copied();
                let new_max = set.last().copied();

                if old_min != new_min
                    && let Some(subs) = self.preceding_subscribers.get(&key)
                {
                    // `Preceding` 命中条件为 `min_ord < ord`；`min` 在 `a` 与 `b` 间切换时，
                    // 命中结果翻转的订阅者严格落在半开区间 `(lo, hi]`。
                    let a = old_min.unwrap_or(usize::MAX);
                    let b = new_min.unwrap_or(usize::MAX);
                    let lo = a.min(b);
                    let hi = a.max(b);
                    let start = subs.partition_point(|&(ord, _)| ord <= lo);
                    for &(ord, sub_id) in &subs[start..] {
                        if ord > hi {
                            break;
                        }
                        dirty_out.insert(sub_id);
                    }
                }
                if old_max != new_max
                    && let Some(subs) = self.following_subscribers.get(&key)
                {
                    // `Following` 命中条件为 `max_ord > ord`；`max` 在 `a` 与 `b` 间切换时，
                    // 命中结果翻转的订阅者严格落在半开区间 `[lo, hi)`。
                    let a = old_max.unwrap_or(0);
                    let b = new_max.unwrap_or(0);
                    let lo = a.min(b);
                    let hi = a.max(b);
                    let start = subs.partition_point(|&(ord, _)| ord < lo);
                    for &(ord, sub_id) in &subs[start..] {
                        if ord >= hi {
                            break;
                        }
                        dirty_out.insert(sub_id);
                    }
                }
            }
        }
    }

    /// 读取节点的有效关系依赖摘要。
    #[inline]
    pub(crate) fn node_deps(&self, id: NodeId) -> Option<&RelationDeps> {
        self.node_deps.get(id.index())
    }
}

fn adjust_count(map: &mut BTreeMap<CompoundId, u32>, bit: CompoundId, added: bool) -> bool {
    if added {
        let entry = map.entry(bit).or_insert(0);
        let was_zero = *entry == 0;
        *entry = entry.saturating_add(1);
        was_zero
    } else {
        let Some(entry) = map.get_mut(&bit) else {
            return false;
        };
        *entry = entry.saturating_sub(1);
        if *entry == 0 {
            map.remove(&bit);
            true
        } else {
            false
        }
    }
}
