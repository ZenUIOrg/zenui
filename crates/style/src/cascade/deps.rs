//! 选择器依赖分析、结构匹配咨询记录与树级关系位集索引。
//!
//! 职责划分：
//! - **Parse 阶段（两阶段，不读主题/环境）**：[`StagedRelationCompounds::stage_rule`] 从
//!   [`SelectorList`] 与 [`RuleCondition`] 提取纯局部关系复合选择器与每规则依赖摘要，
//!   提交后产出 [`RuleRelationPlan`] 缓存在 [`CompiledRule`](super::sheet::CompiledRule) 上；
//! - **Resolve 阶段**：[`MatchDepRecorder`] 记录结构匹配器咨询过的非主体节点形成反向依赖边；
//!   [`TreeRelationFacts`] 为单棵 [`ElementTree`](super::facts::ElementTree) 维护
//!   `own`、`ancestors`（含自底向上子树剪枝掩码）、`children`/`descendants` 计数与
//!   `preceding`/`following` 分段有序下标，所有匹配均复用 [`super::matcher`] 的单一纯局部求值函数，
//!   杜绝双份实现分叉。

use std::collections::{BTreeSet, HashMap};

use zenui_css_ir::parser::RuleCondition;
use zenui_css_ir::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, PseudoElement, SelectorList,
    SimpleSelector,
};

#[path = "deps_topology.rs"]
mod deps_topology;

use super::facts::{NodeFacts, NodeId, PseudoStateFlags, TreeNode};
use super::facts_index::ClassIndex;
use super::matcher::pseudo_state_flag;
use super::relation::{
    CompoundId, InternedCompoundEntry, MAX_INTERNED_RELATION_COMPOUNDS, RelationBitset,
    try_canonicalize_local_compound,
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
///
/// 8 条关系轴位集按 `axis_mask` 经 popcount 下标紧凑存放于稀疏切片中：
/// 无关系位集的常规规则/节点仅占 32 字节且零堆分配，单轴（如 `dark:`）仅分配 40 字节堆槽。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelationDeps {
    /// 主体自身读取的伪类状态位（`:hover`/`:active`/`:focus`/`:checked` 等）。
    pub self_states: PseudoStateFlags,
    /// 按 `RelationAxis as u8` 严格升序存放的非空关系轴位集（长度恒等于 `axis_mask.count_ones()`）。
    axes: Box<[RelationBitset]>,
    /// 是否包含需要结构匹配器记录咨询节点反向边的复杂选择器（多组合符链、`:nth-*`、`:empty` 等）。
    pub has_structural_selectors: bool,
    /// 是否包含 `@container` 条件规则。
    pub has_container_queries: bool,
    /// 是否声明了兄弟关系选择器（`+`、`~`、`peer-*`、`:has(+)`、`:has(~)`），
    /// 供窗口化 `For` 挂载期诊断跨未挂载行关系。
    pub has_sibling_relation_selectors: bool,
    /// 是否声明了依赖同父兄弟位置的选择器（`:first-child`/`:last-child`/`:only-child`/`:nth-*`/`:*-of-type`）。
    pub has_sibling_position_selectors: bool,
    /// 是否声明了无法经位集回答的复杂 `:has(...)` 选择器（供拓扑增删精确标脏祖先链）。
    pub has_complex_has_selectors: bool,
    /// 第 `axis as u8` 位置 1 当且仅当 `axes` 中存在对应非空位集（供 O(1) 零解引用快筛）。
    axis_mask: u8,
}

const EMPTY_RELATION_BITSET: RelationBitset = RelationBitset::EMPTY;

const _: () = assert!(std::mem::size_of::<RelationDeps>() <= 32);

impl RelationDeps {
    #[inline]
    const fn axis_bit(axis: RelationAxis) -> u8 {
        1_u8 << (axis as u8)
    }

    #[inline]
    const fn axis_slot(&self, axis: RelationAxis) -> Option<usize> {
        let bit = Self::axis_bit(axis);
        if (self.axis_mask & bit) == 0 {
            return None;
        }
        Some((self.axis_mask & (bit - 1)).count_ones() as usize)
    }

    #[inline]
    fn axis_bits(&self, axis: RelationAxis) -> &RelationBitset {
        match self.axis_slot(axis) {
            Some(idx) => &self.axes[idx],
            None => &EMPTY_RELATION_BITSET,
        }
    }

    /// 直接父节点复合位（`A > B`）。
    #[inline]
    pub fn parent_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::Parent)
    }

    /// 祖先复合位（`A B`）。
    #[inline]
    pub fn ancestor_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::Ancestor)
    }

    /// 相邻前序兄弟复合位（`A + B`）。
    #[inline]
    pub fn prev_sibling_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::PrevSibling)
    }

    /// 通用前序兄弟复合位（`A ~ B`）。
    #[inline]
    pub fn preceding_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::Preceding)
    }

    /// 直接子节点复合位（`:has(> C)`）。
    #[inline]
    pub fn child_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::Child)
    }

    /// 后代复合位（`:has(C)`）。
    #[inline]
    pub fn descendant_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::Descendant)
    }

    /// 相邻后序兄弟复合位（`:has(+ C)`）。
    #[inline]
    pub fn next_sibling_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::NextSibling)
    }

    /// 通用后序兄弟复合位（`:has(~ C)`）。
    #[inline]
    pub fn following_bits(&self) -> &RelationBitset {
        self.axis_bits(RelationAxis::Following)
    }

    /// O(1) 检查是否订阅了相邻兄弟位（`prev_sibling_bits` 或 `next_sibling_bits`）。
    #[inline]
    pub const fn has_adjacent_sibling_bits(&self) -> bool {
        (self.axis_mask
            & (Self::axis_bit(RelationAxis::PrevSibling)
                | Self::axis_bit(RelationAxis::NextSibling)))
            != 0
    }

    /// O(1) 检查是否订阅了通用兄弟位（`preceding_bits` 或 `following_bits`）。
    #[inline]
    pub const fn has_general_sibling_bits(&self) -> bool {
        (self.axis_mask
            & (Self::axis_bit(RelationAxis::Preceding) | Self::axis_bit(RelationAxis::Following)))
            != 0
    }

    /// 按位合并另一份依赖摘要。
    pub fn union_with(&mut self, other: &Self) {
        self.self_states = self.self_states.union(other.self_states);
        self.has_structural_selectors |= other.has_structural_selectors;
        self.has_container_queries |= other.has_container_queries;
        self.has_sibling_relation_selectors |= other.has_sibling_relation_selectors;
        self.has_sibling_position_selectors |= other.has_sibling_position_selectors;
        self.has_complex_has_selectors |= other.has_complex_has_selectors;

        if other.axis_mask == 0 {
            return;
        }
        if self.axis_mask == 0 {
            self.axis_mask = other.axis_mask;
            self.axes = other.axes.clone();
            return;
        }
        if (self.axis_mask & other.axis_mask) == other.axis_mask {
            let mut m = other.axis_mask;
            let mut oi = 0usize;
            while m != 0 {
                let tz = m.trailing_zeros() as u8;
                let bit = 1_u8 << tz;
                let si = (self.axis_mask & (bit - 1)).count_ones() as usize;
                self.axes[si].union_with(&other.axes[oi]);
                oi += 1;
                m &= m - 1;
            }
            return;
        }
        let merged_mask = self.axis_mask | other.axis_mask;
        let mut merged = Vec::with_capacity(merged_mask.count_ones() as usize);
        let mut m = merged_mask;
        let mut si = 0usize;
        let mut oi = 0usize;
        while m != 0 {
            let tz = m.trailing_zeros() as u8;
            let bit = 1_u8 << tz;
            let in_self = (self.axis_mask & bit) != 0;
            let in_other = (other.axis_mask & bit) != 0;
            match (in_self, in_other) {
                (true, true) => {
                    let mut bs = self.axes[si].clone();
                    bs.union_with(&other.axes[oi]);
                    merged.push(bs);
                    si += 1;
                    oi += 1;
                }
                (true, false) => {
                    merged.push(self.axes[si].clone());
                    si += 1;
                }
                (false, true) => {
                    merged.push(other.axes[oi].clone());
                    oi += 1;
                }
                (false, false) => unreachable!("bit comes from merged_mask"),
            }
            m &= m - 1;
        }
        self.axes = merged.into_boxed_slice();
        self.axis_mask = merged_mask;
    }

    /// 汇总八条关系轴引用的全部 [`CompoundId`] 位集。
    pub fn all_relation_compounds(&self) -> RelationBitset {
        let mut out = RelationBitset::EMPTY;
        for bits in &self.axes {
            out.union_with(bits);
        }
        out
    }

    /// 检查指定关系轴是否订阅了 `id`。
    #[inline]
    pub(crate) fn contains_axis(&self, axis: RelationAxis, id: CompoundId) -> bool {
        self.axis_slot(axis)
            .is_some_and(|idx| self.axes[idx].contains(id))
    }

    /// 向指定关系轴登记一个复合选择器位。
    pub(crate) fn insert_axis(&mut self, axis: RelationAxis, id: CompoundId) {
        let bit = Self::axis_bit(axis);
        let slot = (self.axis_mask & (bit - 1)).count_ones() as usize;
        if (self.axis_mask & bit) != 0 {
            self.axes[slot].insert(id);
            return;
        }
        let mut next = Vec::with_capacity(self.axes.len() + 1);
        next.extend_from_slice(&self.axes[..slot]);
        let mut bs = RelationBitset::EMPTY;
        bs.insert(id);
        next.push(bs);
        next.extend_from_slice(&self.axes[slot..]);
        self.axes = next.into_boxed_slice();
        self.axis_mask |= bit;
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
        #[cfg(feature = "runtime-css")]
        {
            self.stage_rule_inner(selector, conditions, match_subject_directly, None)
        }
        #[cfg(not(feature = "runtime-css"))]
        {
            self.stage_rule_inner(selector, conditions, match_subject_directly)
        }
    }

    /// 带内存预算检查的规则关系暂存：规范化克隆与入表前先记账，超限时立即中止并回滚。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn stage_rule_budgeted(
        &mut self,
        selector: &SelectorList,
        conditions: &[std::sync::Arc<RuleCondition>],
        match_subject_directly: bool,
        reader: &mut super::blob_codec::BlobReader<'_>,
    ) -> Result<PreparedRuleRelationPlan, super::sheet::SheetParseError> {
        self.stage_rule_inner(selector, conditions, match_subject_directly, Some(reader))
    }

    fn stage_rule_inner(
        &mut self,
        selector: &SelectorList,
        conditions: &[std::sync::Arc<RuleCondition>],
        match_subject_directly: bool,
        #[cfg(feature = "runtime-css")] mut reader: Option<&mut super::blob_codec::BlobReader<'_>>,
    ) -> Result<PreparedRuleRelationPlan, super::sheet::SheetParseError> {
        let saved_len = self.checkpoint();
        let (plan, budget_err) = {
            let mut sink = PrepareDepsSink {
                plan: PreparedRuleRelationPlan::default(),
                staged_compounds: &mut self.compounds,
                staged_index: &mut self.index,
                #[cfg(feature = "runtime-css")]
                reader: reader.as_deref_mut(),
                #[cfg(not(feature = "runtime-css"))]
                reader: std::marker::PhantomData,
                budget_err: None,
            };
            analyze_selector_list_core(
                selector,
                conditions,
                match_subject_directly,
                None,
                &mut sink,
            );
            (sink.plan, sink.budget_err)
        };
        if let Some(err) = budget_err {
            self.rollback(saved_len);
            return Err(err);
        }
        #[cfg(feature = "runtime-css")]
        if let Some(r) = reader
            && let Err(err) = r.charge_bytes(plan.estimated_commit_bytes(&self.compounds))
        {
            self.rollback(saved_len);
            return Err(err);
        }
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
    has_sibling_position_selectors: bool,
    has_complex_has_selectors: bool,
    has_filterable_subbranches: bool,
}

impl PreparedRuleRelationPlan {
    /// 估算 Phase 2 [`Self::commit`] 将为本条规则新物化的关系位集与 `compound_lookup` 堆字节数，
    /// 供 `blob_decode` 在 Phase 1 零锁阶段计入解码内存预算。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn estimated_commit_bytes(&self, staged_compounds: &[CompoundSelector]) -> usize {
        if self.staged_axes.is_empty() {
            return 0;
        }
        let mut seen_axes = 0_u8;
        let mut seen_indices = BTreeSet::new();
        let mut bytes = std::mem::size_of::<HashMap<CompoundSelector, CompoundId>>();
        for &(axis, staged_idx) in &self.staged_axes {
            seen_axes |= RelationDeps::axis_bit(axis);
            if seen_indices.insert(staged_idx) {
                bytes = bytes
                    .saturating_add(super::sheet_descendant::compound_ast_bytes(
                        &staged_compounds[staged_idx],
                    ))
                    .saturating_add(std::mem::size_of::<(CompoundSelector, CompoundId)>())
                    .saturating_add(16);
            }
        }
        bytes.saturating_add(
            (seen_axes.count_ones() as usize).saturating_mul(std::mem::size_of::<RelationBitset>()),
        )
    }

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
            has_sibling_position_selectors: self.has_sibling_position_selectors,
            has_complex_has_selectors: self.has_complex_has_selectors,
            ..RelationDeps::default()
        };
        let mut compound_lookup: Option<Box<HashMap<CompoundSelector, CompoundId>>> = None;
        for (axis, staged_idx) in self.staged_axes {
            let cid = committed_ids[staged_idx];
            deps.insert_axis(axis, cid);
            let map = compound_lookup.get_or_insert_with(|| Box::new(HashMap::new()));
            let comp = &staged_compounds[staged_idx];
            if !map.contains_key(comp) {
                map.insert(comp.clone(), cid);
            }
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
    /// 本规则引用的规范纯局部复合选择器到已驻留 [`CompoundId`] 的 O(1) 映射（零锁查询；无关系轴时零分配）。
    /// 90%+ 规则无关系轴，装箱可将每条 `CompiledRule` 的内联占位从 48 B 降至 8 B 并保留 O(1) 最坏复杂度。
    #[allow(clippy::box_collection)]
    compound_lookup: Option<Box<HashMap<CompoundSelector, CompoundId>>>,
}

const _: () = assert!(std::mem::size_of::<RuleRelationPlan>() <= 48);

impl RuleRelationPlan {
    /// 零锁查询纯局部复合选择器对应的 [`CompoundId`]；非纯局部选择器恒返回 `None`。
    pub(crate) fn lookup_compound_id(&self, comp: &CompoundSelector) -> Option<CompoundId> {
        let lookup = self.compound_lookup.as_deref()?;
        if lookup.is_empty() {
            return None;
        }
        let canonical = try_canonicalize_local_compound(comp)?;
        lookup.get(&canonical).copied()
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
            lookup: self.compound_lookup.as_deref(),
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
    fn aborted(&self) -> bool {
        false
    }
    fn check_canonicalize_transient(&mut self, _comp: &CompoundSelector) -> bool {
        true
    }
    fn add_self_states(&mut self, states: PseudoStateFlags);
    fn mark_structural(&mut self);
    fn mark_container_queries(&mut self);
    fn mark_sibling_relation(&mut self);
    fn mark_sibling_position(&mut self);
    fn mark_complex_has(&mut self);
    fn mark_filterable_subbranches(&mut self);
    fn add_axis_compound(&mut self, axis: RelationAxis, canonical: CompoundSelector);
}

#[cfg(feature = "runtime-css")]
type DepsBudgetReader<'b, 'c> = Option<&'b mut super::blob_codec::BlobReader<'c>>;
#[cfg(not(feature = "runtime-css"))]
type DepsBudgetReader<'b, 'c> = std::marker::PhantomData<(&'b (), &'c ())>;

struct PrepareDepsSink<'a, 'b, 'c> {
    plan: PreparedRuleRelationPlan,
    staged_compounds: &'a mut Vec<CompoundSelector>,
    staged_index: &'a mut HashMap<CompoundSelector, usize>,
    reader: DepsBudgetReader<'b, 'c>,
    budget_err: Option<super::sheet::SheetParseError>,
}

impl DepsSink for PrepareDepsSink<'_, '_, '_> {
    fn aborted(&self) -> bool {
        self.budget_err.is_some()
    }

    fn check_canonicalize_transient(&mut self, comp: &CompoundSelector) -> bool {
        if self.budget_err.is_some() {
            return false;
        }
        let Some(bytes) = super::sheet_descendant::compound_ast_bytes_within(
            comp,
            super::relation::MAX_INTERNED_RELATION_COMPOUND_BYTES,
        ) else {
            return false;
        };
        #[cfg(feature = "runtime-css")]
        if let Some(r) = self.reader.as_deref()
            && let Err(err) = r.check_transient_bytes(bytes)
        {
            self.budget_err = Some(err);
            return false;
        }
        #[cfg(not(feature = "runtime-css"))]
        let _ = (bytes, &self.reader);
        true
    }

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
    fn mark_sibling_position(&mut self) {
        self.plan.has_sibling_position_selectors = true;
    }
    fn mark_complex_has(&mut self) {
        self.plan.has_complex_has_selectors = true;
    }

    fn mark_filterable_subbranches(&mut self) {
        self.plan.has_filterable_subbranches = true;
    }

    fn add_axis_compound(&mut self, axis: RelationAxis, canonical: CompoundSelector) {
        if self.budget_err.is_some() {
            return;
        }
        let idx = if let Some(&existing) = self.staged_index.get(&canonical) {
            existing
        } else {
            #[cfg(feature = "runtime-css")]
            if let Some(r) = self.reader.as_deref_mut() {
                // 记账 3×：暂存 Vec 副本 + 暂存索引键副本 + Phase 2 全局关系池共享 `Arc<CompoundSelector>`。
                let bytes =
                    super::sheet_descendant::compound_ast_bytes(&canonical).saturating_mul(3);
                if let Err(err) = r.charge_bytes(bytes) {
                    self.budget_err = Some(err);
                    return;
                }
            }
            let idx = self.staged_compounds.len();
            self.staged_index.insert(canonical.clone(), idx);
            self.staged_compounds.push(canonical);
            idx
        };
        self.plan.staged_axes.push((axis, idx));
    }
}

struct QueryDepsSink<'a> {
    lookup: Option<&'a HashMap<CompoundSelector, CompoundId>>,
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

    fn mark_sibling_position(&mut self) {
        self.out.has_sibling_position_selectors = true;
    }

    fn mark_complex_has(&mut self) {
        self.out.has_complex_has_selectors = true;
    }

    fn mark_filterable_subbranches(&mut self) {}

    fn add_axis_compound(&mut self, axis: RelationAxis, canonical: CompoundSelector) {
        if let Some(&cid) = self.lookup.and_then(|map| map.get(&canonical)) {
            self.out.insert_axis(axis, cid);
        } else {
            // 剪枝后的复合选择器未在原计划中驻留时回退到结构依赖，与 matcher 的结构匹配回退对齐。
            self.out.has_structural_selectors = true;
            if matches!(axis, RelationAxis::Child | RelationAxis::Descendant) {
                self.out.has_complex_has_selectors = true;
            }
        }
    }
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
    ComplexSlice(&'a [ComplexSelector], AnalyzeMode),
    TailSlice(&'a [(Combinator, CompoundSelector)], AnalyzeMode),
    Compound(&'a CompoundSelector, AnalyzeMode),
    SimpleSlice {
        simples: &'a [SimpleSelector],
        mode: AnalyzeMode,
        local_may_hit_subject: bool,
    },
    HasRelSlice {
        rels: &'a [zenui_css_ir::selector::RelativeSelector],
        mode: AnalyzeMode,
    },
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

/// 宿主或渲染器可在快照外就地注入的属性：不得按建树初值做静态剪枝，
/// 否则后续经 `ElementTree::set_node_attr` 写入后将漏掉 `@container` 重置与交互状态依赖。
#[inline]
fn is_runtime_injected_attr(name: &str) -> bool {
    !presence_attr_state_flag(name).is_empty()
        || name.eq_ignore_ascii_case("data-drag-over")
        || name.eq_ignore_ascii_case("data-side")
        || name.eq_ignore_ascii_case("data-align")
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
    let mut stack: Vec<WorkItem<'_>> = Vec::new();
    if !selector.selectors.is_empty() {
        stack.push(WorkItem::ComplexSlice(
            &selector.selectors,
            AnalyzeMode::Subject,
        ));
    }

    while let Some(item) = stack.pop() {
        if sink.aborted() {
            return;
        }
        match item {
            WorkItem::ComplexSlice(slice, mode) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(WorkItem::ComplexSlice(rest, mode));
                    }
                    stack.push(WorkItem::Complex(first, mode));
                }
            }
            WorkItem::TailSlice(slice, mode) => {
                if let Some(((_, comp), rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(WorkItem::TailSlice(rest, mode));
                    }
                    stack.push(WorkItem::Compound(comp, mode));
                }
            }
            WorkItem::HasRelSlice { rels, mode } => {
                if let Some((rel, rest)) = rels.split_first() {
                    if !rest.is_empty() {
                        stack.push(WorkItem::HasRelSlice { rels: rest, mode });
                    }
                    match mode {
                        AnalyzeMode::Subject => {
                            let leading = rel.leading.unwrap_or(Combinator::Descendant);
                            if is_sibling_combinator(leading)
                                || has_sibling_combinator(&rel.selector.tail)
                            {
                                sink.mark_sibling_relation();
                            }
                            if rel.selector.tail.is_empty()
                                && sink.check_canonicalize_transient(&rel.selector.head)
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
                            } else if !sink.aborted() {
                                sink.mark_structural();
                                sink.mark_complex_has();
                                if !rel.selector.tail.is_empty() {
                                    stack.push(WorkItem::TailSlice(
                                        &rel.selector.tail,
                                        AnalyzeMode::NonSubjectForward,
                                    ));
                                }
                                stack.push(WorkItem::Compound(
                                    &rel.selector.head,
                                    AnalyzeMode::NonSubjectForward,
                                ));
                            }
                        }
                        AnalyzeMode::NonSubjectBackward | AnalyzeMode::SelfReentry => {
                            if is_sibling_combinator(rel.leading.unwrap_or(Combinator::Descendant))
                            {
                                sink.mark_sibling_relation();
                            }
                            stack.push(WorkItem::Complex(&rel.selector, AnalyzeMode::SelfReentry));
                        }
                        AnalyzeMode::NonSubjectForward => {
                            if is_sibling_combinator(rel.leading.unwrap_or(Combinator::Descendant))
                                || has_sibling_combinator(&rel.selector.tail)
                            {
                                sink.mark_sibling_relation();
                            }
                            if !rel.selector.tail.is_empty() {
                                stack.push(WorkItem::TailSlice(
                                    &rel.selector.tail,
                                    AnalyzeMode::NonSubjectForward,
                                ));
                            }
                            stack.push(WorkItem::Compound(
                                &rel.selector.head,
                                AnalyzeMode::NonSubjectForward,
                            ));
                        }
                    }
                }
            }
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
                        && sink.check_canonicalize_transient(&complex.head)
                        && let Some(canonical) = try_canonicalize_local_compound(&complex.head)
                    {
                        let axis = match complex.tail[0].0 {
                            Combinator::Child => RelationAxis::Parent,
                            Combinator::Descendant => RelationAxis::Ancestor,
                            Combinator::NextSibling => RelationAxis::PrevSibling,
                            Combinator::SubsequentSibling => RelationAxis::Preceding,
                        };
                        sink.add_axis_compound(axis, canonical);
                    } else if !sink.aborted() {
                        sink.mark_structural();
                        let mids = &complex.tail[..complex.tail.len() - 1];
                        if !mids.is_empty() {
                            stack.push(WorkItem::TailSlice(mids, AnalyzeMode::NonSubjectBackward));
                        }
                        stack.push(WorkItem::Compound(
                            &complex.head,
                            AnalyzeMode::NonSubjectBackward,
                        ));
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
                if !complex.tail.is_empty() {
                    stack.push(WorkItem::TailSlice(&complex.tail, mode));
                }
                stack.push(WorkItem::Compound(&complex.head, mode));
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
                    let mids = &complex.tail[..complex.tail.len() - 1];
                    if !mids.is_empty() {
                        stack.push(WorkItem::TailSlice(mids, AnalyzeMode::SelfReentry));
                    }
                    stack.push(WorkItem::Compound(&complex.head, AnalyzeMode::SelfReentry));
                }
            }
            WorkItem::Compound(comp, mode) => {
                if comp.simples.is_empty() {
                    continue;
                }
                let local_may_hit_subject = matches!(mode, AnalyzeMode::SelfReentry)
                    && filter_node
                        .is_none_or(|(node, ci)| compound_static_may_match(comp, node, ci));
                stack.push(WorkItem::SimpleSlice {
                    simples: &comp.simples,
                    mode,
                    local_may_hit_subject,
                });
            }
            WorkItem::SimpleSlice {
                mut simples,
                mode: AnalyzeMode::Subject,
                ..
            } => {
                while let Some((simple, rest)) = simples.split_first() {
                    simples = rest;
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
                            if !list.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::Subject,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack.push(WorkItem::ComplexSlice(list, AnalyzeMode::Subject));
                                break;
                            }
                        }
                        PseudoClass::Not(list) => {
                            if !list.is_empty() {
                                sink.mark_filterable_subbranches();
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::Subject,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack.push(WorkItem::ComplexSlice(list, AnalyzeMode::Subject));
                                break;
                            }
                        }
                        PseudoClass::Has(rels) => {
                            if !rels.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::Subject,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack.push(WorkItem::HasRelSlice {
                                    rels,
                                    mode: AnalyzeMode::Subject,
                                });
                                break;
                            }
                        }
                        PseudoClass::HostSelector(inner) => {
                            sink.add_self_states(PseudoStateFlags::HOST);
                            if !simples.is_empty() {
                                stack.push(WorkItem::SimpleSlice {
                                    simples,
                                    mode: AnalyzeMode::Subject,
                                    local_may_hit_subject: false,
                                });
                            }
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::Subject));
                            break;
                        }
                        PseudoClass::HostContext(inner) => {
                            sink.mark_structural();
                            sink.mark_filterable_subbranches();
                            sink.add_self_states(PseudoStateFlags::HOST);
                            if !simples.is_empty() {
                                stack.push(WorkItem::SimpleSlice {
                                    simples,
                                    mode: AnalyzeMode::Subject,
                                    local_may_hit_subject: false,
                                });
                            }
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::SelfReentry));
                            break;
                        }
                        PseudoClass::NthChildOf(_, filter)
                        | PseudoClass::NthLastChildOf(_, filter) => {
                            sink.mark_structural();
                            sink.mark_sibling_position();
                            sink.mark_sibling_relation();
                            sink.mark_filterable_subbranches();
                            if !filter.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::Subject,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack
                                    .push(WorkItem::ComplexSlice(filter, AnalyzeMode::SelfReentry));
                                break;
                            }
                        }
                        PseudoClass::FirstChild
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
                            sink.mark_sibling_position();
                            sink.add_self_states(direct_pseudo_state_deps(pc));
                        }
                        PseudoClass::Empty
                        | PseudoClass::Scope
                        | PseudoClass::Root
                        | PseudoClass::Dir(_)
                        | PseudoClass::Lang(_)
                        | PseudoClass::ReadOnly
                        | PseudoClass::ReadWrite => {
                            sink.mark_structural();
                            sink.add_self_states(direct_pseudo_state_deps(pc));
                        }
                        other => {
                            sink.add_self_states(direct_pseudo_state_deps(other));
                        }
                    }
                }
            }
            WorkItem::SimpleSlice {
                mut simples,
                mode: mode @ (AnalyzeMode::NonSubjectBackward | AnalyzeMode::SelfReentry),
                local_may_hit_subject,
            } => {
                let is_reentry = matches!(mode, AnalyzeMode::SelfReentry);
                while let Some((simple, rest)) = simples.split_first() {
                    simples = rest;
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
                            sink.mark_complex_has();
                            if !rels.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode,
                                        local_may_hit_subject,
                                    });
                                }
                                stack.push(WorkItem::HasRelSlice { rels, mode });
                                break;
                            }
                        }
                        PseudoClass::NthChildOf(_, filter)
                        | PseudoClass::NthLastChildOf(_, filter) => {
                            if !is_reentry {
                                sink.mark_filterable_subbranches();
                            }
                            sink.mark_sibling_position();
                            sink.mark_sibling_relation();
                            if !filter.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode,
                                        local_may_hit_subject,
                                    });
                                }
                                stack
                                    .push(WorkItem::ComplexSlice(filter, AnalyzeMode::SelfReentry));
                                break;
                            }
                        }
                        PseudoClass::FirstChild
                        | PseudoClass::LastChild
                        | PseudoClass::OnlyChild
                        | PseudoClass::FirstOfType
                        | PseudoClass::LastOfType
                        | PseudoClass::OnlyOfType
                        | PseudoClass::NthChild(_)
                        | PseudoClass::NthLastChild(_)
                        | PseudoClass::NthOfType(_)
                        | PseudoClass::NthLastOfType(_) => {
                            sink.mark_sibling_position();
                        }
                        PseudoClass::Is(list)
                        | PseudoClass::Where(list)
                        | PseudoClass::Not(list) => {
                            if !list.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode,
                                        local_may_hit_subject,
                                    });
                                }
                                stack.push(WorkItem::ComplexSlice(list, mode));
                                break;
                            }
                        }
                        PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
                            if !simples.is_empty() {
                                stack.push(WorkItem::SimpleSlice {
                                    simples,
                                    mode,
                                    local_may_hit_subject,
                                });
                            }
                            stack.push(WorkItem::Compound(inner, mode));
                            break;
                        }
                        _ => {}
                    }
                }
            }
            WorkItem::SimpleSlice {
                mut simples,
                mode: AnalyzeMode::NonSubjectForward,
                ..
            } => {
                while let Some((simple, rest)) = simples.split_first() {
                    simples = rest;
                    let SimpleSelector::PseudoClass(pc) = simple else {
                        continue;
                    };
                    match pc {
                        PseudoClass::Is(list)
                        | PseudoClass::Where(list)
                        | PseudoClass::Not(list) => {
                            if !list.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::NonSubjectForward,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack.push(WorkItem::ComplexSlice(
                                    list,
                                    AnalyzeMode::NonSubjectForward,
                                ));
                                break;
                            }
                        }
                        PseudoClass::Has(rels) => {
                            sink.mark_complex_has();
                            if !rels.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::NonSubjectForward,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack.push(WorkItem::HasRelSlice {
                                    rels,
                                    mode: AnalyzeMode::NonSubjectForward,
                                });
                                break;
                            }
                        }
                        PseudoClass::NthChildOf(_, filter)
                        | PseudoClass::NthLastChildOf(_, filter) => {
                            sink.mark_sibling_position();
                            sink.mark_sibling_relation();
                            sink.mark_filterable_subbranches();
                            if !filter.is_empty() {
                                if !simples.is_empty() {
                                    stack.push(WorkItem::SimpleSlice {
                                        simples,
                                        mode: AnalyzeMode::NonSubjectForward,
                                        local_may_hit_subject: false,
                                    });
                                }
                                stack
                                    .push(WorkItem::ComplexSlice(filter, AnalyzeMode::SelfReentry));
                                break;
                            }
                        }
                        PseudoClass::FirstChild
                        | PseudoClass::LastChild
                        | PseudoClass::OnlyChild
                        | PseudoClass::FirstOfType
                        | PseudoClass::LastOfType
                        | PseudoClass::OnlyOfType
                        | PseudoClass::NthChild(_)
                        | PseudoClass::NthLastChild(_)
                        | PseudoClass::NthOfType(_)
                        | PseudoClass::NthLastOfType(_) => {
                            sink.mark_sibling_position();
                        }
                        PseudoClass::HostSelector(inner) => {
                            if !simples.is_empty() {
                                stack.push(WorkItem::SimpleSlice {
                                    simples,
                                    mode: AnalyzeMode::NonSubjectForward,
                                    local_may_hit_subject: false,
                                });
                            }
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::NonSubjectForward));
                            break;
                        }
                        PseudoClass::HostContext(inner) => {
                            sink.mark_filterable_subbranches();
                            if !simples.is_empty() {
                                stack.push(WorkItem::SimpleSlice {
                                    simples,
                                    mode: AnalyzeMode::NonSubjectForward,
                                    local_may_hit_subject: false,
                                });
                            }
                            stack.push(WorkItem::Compound(inner, AnalyzeMode::SelfReentry));
                            break;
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

use self::deps_topology::compound_static_may_match;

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
    child_counts: Vec<Vec<(CompoundId, u32)>>,
    /// 仅对 `tree_descendant_deps` 内的位维护每节点严格后代命中计数（O(depth) 增量更新）。
    descendant_counts: Vec<Vec<(CompoundId, u32)>>,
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
    /// 每个父节点当前在 `segment_tracked_bits` 中登记过的分段号集合（供 O(1) 增量清理单父节点兄弟桶）。
    parent_tracked_segments: HashMap<NodeId, Vec<u32>>,
}

impl TreeRelationFacts {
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
        let tn = nodes.get(node.index()).filter(|n| n.alive)?;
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
                .is_some_and(|m| m.binary_search_by_key(&cid, |&(k, _)| k).is_ok()),
            RelationAxis::Descendant => self
                .descendant_counts
                .get(node.index())
                .is_some_and(|m| m.binary_search_by_key(&cid, |&(k, _)| k).is_ok()),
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

    /// 读取节点的有效关系依赖摘要。
    #[inline]
    pub(crate) fn node_deps(&self, id: NodeId) -> Option<&RelationDeps> {
        self.node_deps.get(id.index())
    }
}
