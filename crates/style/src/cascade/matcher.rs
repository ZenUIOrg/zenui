//! CSS Selectors Level 4 选择器匹配引擎（含独立节点/整树一致性与防 DoS 步数/记忆化上界）。
//!
//! 条件规则（`@media` / `@container` / `@supports` / `@starting-style`）求值位于
//! [`super::matcher_conditions`] 并由此模块统一重导出。

use std::collections::HashSet;
use std::sync::OnceLock;

use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass, PseudoElement,
    RelativeSelector, SelectorList, SimpleSelector, TextDirection,
};

use super::capability::CapabilityMatrix;
use super::deps::{MatchDepRecorder, RelationAxis, RuleRelationPlan};
use super::facts::{
    ElementTree, Environment, Facts, FactsInner, NodeFacts, NodeId, PseudoStateFlags,
    standalone_has_class,
};
use super::facts_index::{ClassIndex, has_class_for_node, single_node_contenteditable};
pub(crate) use super::matcher_attr::attr_matches_node;
use super::matcher_attr::lang_matches_rfc4647;
pub(crate) use super::matcher_conditions::conditions_active_with_deps;
use super::sheet::CascadeSpecificity;
use super::types::{CascadeDirection, CascadePseudoElement};

/// 单次选择器匹配允许的最大节点访问/回溯步数，防止极端深树或病态组合符链引发 DoS。
const MAX_MATCH_STEPS: usize = 65_536;

struct MatchBudget {
    remaining: usize,
    exhausted: bool,
}

impl MatchBudget {
    const fn new() -> Self {
        Self {
            remaining: MAX_MATCH_STEPS,
            exhausted: false,
        }
    }

    fn take_step(&mut self) -> bool {
        if self.remaining == 0 {
            self.exhausted = true;
            return false;
        }
        self.remaining -= 1;
        true
    }
}

struct MatchCtx<'a> {
    budget: MatchBudget,
    plan: Option<&'a RuleRelationPlan>,
    recorder: Option<&'a mut MatchDepRecorder>,
    subject_node: Option<NodeId>,
    in_structural: bool,
}

impl<'a> MatchCtx<'a> {
    fn new(
        plan: Option<&'a RuleRelationPlan>,
        recorder: Option<&'a mut MatchDepRecorder>,
        subject_node: Option<NodeId>,
    ) -> Self {
        Self {
            budget: MatchBudget::new(),
            plan,
            recorder,
            subject_node,
            in_structural: false,
        }
    }

    #[inline]
    fn take_step(&mut self) -> bool {
        if self.budget.take_step() {
            true
        } else {
            if let Some(rec) = self.recorder.as_deref_mut() {
                rec.mark_budget_exhausted();
            }
            false
        }
    }

    #[inline]
    const fn exhausted(&self) -> bool {
        self.budget.exhausted
    }

    #[inline]
    fn record(&mut self, id: NodeId) {
        if self.subject_node != Some(id)
            && let Some(rec) = self.recorder.as_deref_mut()
        {
            rec.record(id);
        }
    }

    #[inline]
    fn can_use_bitset(&self, node: NodeId) -> bool {
        self.plan.is_some() && !self.in_structural && self.subject_node == Some(node)
    }

    #[inline]
    fn with_structural<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.in_structural;
        self.in_structural = true;
        let out = f(self);
        self.in_structural = prev;
        out
    }
}

/// 匹配选择器列表，返回所有实际命中分支中的最高特异性（未命中返回 `None`）。
///
/// 全部逗号分支共享同一个 [`MatchBudget`]，防止超大分支数绕过单次匹配步数上限。
#[allow(dead_code)]
pub(crate) fn match_selector_list(
    list: &SelectorList,
    facts: &Facts,
    env: &Environment,
) -> Option<CascadeSpecificity> {
    match_selector_list_inner(list, None, facts, env, None, None)
}

/// 结合预分析 [`RuleRelationPlan`] 匹配选择器列表：单组合符与纯局部 `:has(...)`
/// 走树级关系位集 O(1) 判定，复杂结构分支通过 [`MatchDepRecorder`] 收集咨询节点反向依赖边；
/// 传入 `spec_overrides` 时按分支下标覆写 W3C 特异性（供剪枝后的 `:is(...)` 保持原始特异性）。
pub(crate) fn match_selector_list_with_plan(
    list: &SelectorList,
    plan: &RuleRelationPlan,
    facts: &Facts,
    env: &Environment,
    spec_overrides: Option<&[CascadeSpecificity]>,
    recorder: Option<&mut MatchDepRecorder>,
) -> Option<CascadeSpecificity> {
    match_selector_list_inner(list, Some(plan), facts, env, spec_overrides, recorder)
}

fn match_selector_list_inner(
    list: &SelectorList,
    plan: Option<&RuleRelationPlan>,
    facts: &Facts,
    env: &Environment,
    spec_overrides: Option<&[CascadeSpecificity]>,
    recorder: Option<&mut MatchDepRecorder>,
) -> Option<CascadeSpecificity> {
    let mut best: Option<CascadeSpecificity> = None;
    let subject_node = match &facts.inner {
        FactsInner::InTree { node, .. } => Some(*node),
        FactsInner::Standalone { .. } => None,
    };
    let mut ctx = MatchCtx::new(plan, recorder, subject_node);
    for (idx, sel) in list.selectors.iter().enumerate() {
        if ctx.exhausted() {
            break;
        }
        if match_complex_for_subject(sel, facts, env, &mut ctx) && !ctx.exhausted() {
            let spec = spec_overrides
                .and_then(|specs| specs.get(idx).copied())
                .unwrap_or_else(|| CascadeSpecificity::from_css(sel.specificity()));
            best = Some(best.map_or(spec, |prev| prev.max(spec)));
        }
    }
    best
}

/// 纯局部复合选择器单一求值入口（供 [`TreeRelationFacts`](super::deps::TreeRelationFacts)
/// 与选择器引擎共享，杜绝双份实现分叉）。
pub(crate) fn match_local_compound(
    compound: &CompoundSelector,
    node: &NodeFacts,
    class_index: Option<&ClassIndex>,
    _env: &Environment,
) -> bool {
    let mut budget = MatchBudget::new();
    match_local_compound_budget(compound, node, class_index, &mut budget) && !budget.exhausted
}

fn match_local_compound_budget(
    compound: &CompoundSelector,
    node: &NodeFacts,
    class_index: Option<&ClassIndex>,
    budget: &mut MatchBudget,
) -> bool {
    if !budget.take_step() || !element_matches_tag(compound.element.as_ref(), &node.tag) {
        return false;
    }
    compound.simples.iter().all(|simple| {
        if !budget.take_step() {
            return false;
        }
        match simple {
            SimpleSelector::Nesting => false,
            SimpleSelector::Class(c) => has_class_for_node(node, class_index, c),
            SimpleSelector::Id(id) => node.effective_id() == Some(id.as_str()),
            SimpleSelector::Attribute(attr) => attr_matches_node(attr, node),
            SimpleSelector::PseudoClass(pc) => match pc {
                PseudoClass::Not(list) => {
                    let any = list.iter().any(|c| {
                        c.tail.is_empty()
                            && match_local_compound_budget(&c.head, node, class_index, budget)
                    });
                    !budget.exhausted && !any
                }
                PseudoClass::Is(list) | PseudoClass::Where(list) => list.iter().any(|c| {
                    c.tail.is_empty()
                        && match_local_compound_budget(&c.head, node, class_index, budget)
                }),
                PseudoClass::HostSelector(inner) => {
                    node.states.contains(PseudoStateFlags::HOST)
                        && match_local_compound_budget(inner, node, class_index, budget)
                }
                PseudoClass::AnyLink => node_is_hyperlink(node),
                PseudoClass::Link => {
                    node_is_hyperlink(node) && !node.states.contains(PseudoStateFlags::VISITED)
                }
                PseudoClass::Defined => node_is_defined(node),
                PseudoClass::Vendor(_) => false,
                other => pseudo_state_flag(other).is_some_and(|flag| node.states.contains(flag)),
            },
        }
    })
}

fn match_complex_for_subject(
    sel: &ComplexSelector,
    facts: &Facts,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    let subject = sel.subject();
    if !pseudo_element_matches(subject.pseudo_element.as_ref(), facts.pseudo_element) {
        return false;
    }
    match &facts.inner {
        FactsInner::Standalone { node, class_index } => {
            if !sel.tail.is_empty() {
                return false;
            }
            match_compound_standalone(&sel.head, node, class_index, env, &mut ctx.budget)
        }
        FactsInner::InTree { tree, node } => {
            match_complex_in_tree(sel, tree, *node, env, true, ctx)
        }
    }
}

fn pseudo_element_matches(
    sel_pe: Option<&PseudoElement>,
    target_pe: Option<CascadePseudoElement>,
) -> bool {
    matches!(
        (sel_pe, target_pe),
        (None, None)
            | (
                Some(PseudoElement::Before),
                Some(CascadePseudoElement::Before)
            )
            | (
                Some(PseudoElement::After),
                Some(CascadePseudoElement::After)
            )
            | (
                Some(PseudoElement::Placeholder),
                Some(CascadePseudoElement::Placeholder)
            )
            | (
                Some(PseudoElement::Selection),
                Some(CascadePseudoElement::Selection)
            )
    )
}

fn match_complex_in_tree(
    sel: &ComplexSelector,
    tree: &ElementTree,
    node: NodeId,
    env: &Environment,
    allow_subject_pseudo_element: bool,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    if !ctx.take_step() {
        return false;
    }
    if sel.tail.is_empty() {
        if !allow_subject_pseudo_element && sel.head.pseudo_element.is_some() {
            return false;
        }
        return match_compound_in_tree(&sel.head, tree, node, env, ctx);
    }
    let last_idx = sel.tail.len() - 1;
    let (_, last_compound) = &sel.tail[last_idx];
    if !allow_subject_pseudo_element && last_compound.pseudo_element.is_some() {
        return false;
    }
    if !match_compound_in_tree(last_compound, tree, node, env, ctx) {
        return false;
    }
    if sel.tail.len() == 1
        && ctx.can_use_bitset(node)
        && let Some(rf) = tree.relation_facts()
        && let Some(cid) = ctx.plan.and_then(|p| p.lookup_compound_id(&sel.head))
    {
        let axis = match sel.tail[0].0 {
            Combinator::Child => RelationAxis::Parent,
            Combinator::Descendant => RelationAxis::Ancestor,
            Combinator::NextSibling => RelationAxis::PrevSibling,
            Combinator::SubsequentSibling => RelationAxis::Preceding,
        };
        if let Some(matched) = rf.matches_axis(&tree.nodes, node, axis, cid) {
            return matched;
        }
    }
    let mut failed = HashSet::new();
    ctx.with_structural(|ctx| {
        match_combinator_chain(sel, last_idx, tree, node, env, ctx, &mut failed)
    })
}

fn match_combinator_chain(
    sel: &ComplexSelector,
    tail_idx: usize,
    tree: &ElementTree,
    right_node: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
    failed: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if !ctx.take_step() || failed.contains(&(tail_idx, right_node)) {
        return false;
    }
    let combinator = sel.tail[tail_idx].0;
    let left_compound = if tail_idx == 0 {
        &sel.head
    } else {
        &sel.tail[tail_idx - 1].1
    };
    if left_compound.pseudo_element.is_some() {
        return false;
    }
    let mut check_left = |candidate: NodeId, ctx: &mut MatchCtx<'_>| -> bool {
        if !match_compound_in_tree(left_compound, tree, candidate, env, ctx) {
            return false;
        }
        if tail_idx == 0 {
            true
        } else {
            match_combinator_chain(sel, tail_idx - 1, tree, candidate, env, ctx, failed)
        }
    };
    let matched = match combinator {
        Combinator::Child => tree.parent(right_node).is_some_and(|p| check_left(p, ctx)),
        Combinator::Descendant => {
            let mut cursor = tree.parent(right_node);
            let mut found = false;
            while let Some(ancestor) = cursor {
                if !ctx.take_step() {
                    break;
                }
                if check_left(ancestor, ctx) {
                    found = true;
                    break;
                }
                cursor = tree.parent(ancestor);
            }
            found
        }
        Combinator::NextSibling => tree
            .tree_node(right_node)
            .and_then(|n| n.prev_sibling)
            .is_some_and(|s| check_left(s, ctx)),
        Combinator::SubsequentSibling => {
            let mut cursor = tree.tree_node(right_node).and_then(|n| n.prev_sibling);
            let mut found = false;
            while let Some(sib) = cursor {
                if !ctx.take_step() {
                    break;
                }
                if check_left(sib, ctx) {
                    found = true;
                    break;
                }
                cursor = tree.tree_node(sib).and_then(|n| n.prev_sibling);
            }
            found
        }
    };
    if !matched {
        failed.insert((tail_idx, right_node));
    }
    matched
}

fn match_compound_standalone(
    compound: &CompoundSelector,
    node: &NodeFacts,
    class_index: &OnceLock<Option<ClassIndex>>,
    env: &Environment,
    budget: &mut MatchBudget,
) -> bool {
    if !budget.take_step() {
        return false;
    }
    if !element_matches_tag(compound.element.as_ref(), &node.tag) {
        return false;
    }
    compound
        .simples
        .iter()
        .all(|s| match_simple_standalone(s, node, class_index, env, budget))
}

fn match_simple_standalone(
    simple: &SimpleSelector,
    node: &NodeFacts,
    class_index: &OnceLock<Option<ClassIndex>>,
    env: &Environment,
    budget: &mut MatchBudget,
) -> bool {
    if !budget.take_step() {
        return false;
    }
    match simple {
        SimpleSelector::Nesting => false,
        SimpleSelector::Class(c) => standalone_has_class(node, class_index, c),
        SimpleSelector::Id(id) => node.effective_id() == Some(id.as_str()),
        SimpleSelector::Attribute(attr) => attr_matches_node(attr, node),
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Dir(dir) => {
                let resolved = resolve_single_node_direction(node).unwrap_or(env.direction);
                dir_matches(*dir, resolved)
            }
            PseudoClass::Not(list) => {
                let any_matched = list.iter().any(|c| {
                    c.tail.is_empty()
                        && match_compound_standalone(&c.head, node, class_index, env, budget)
                });
                if budget.exhausted {
                    return false;
                }
                !any_matched
            }
            PseudoClass::Is(list) | PseudoClass::Where(list) => list.iter().any(|c| {
                c.tail.is_empty()
                    && match_compound_standalone(&c.head, node, class_index, env, budget)
            }),
            PseudoClass::Has(_) => false,
            PseudoClass::Empty => !node.has_text_content,
            PseudoClass::FirstChild
            | PseudoClass::LastChild
            | PseudoClass::OnlyChild
            | PseudoClass::FirstOfType
            | PseudoClass::LastOfType
            | PseudoClass::OnlyOfType => true,
            PseudoClass::NthChild(ab)
            | PseudoClass::NthLastChild(ab)
            | PseudoClass::NthOfType(ab)
            | PseudoClass::NthLastOfType(ab) => ab.matches(1),
            PseudoClass::NthChildOf(ab, filter) | PseudoClass::NthLastChildOf(ab, filter) => {
                ab.matches(1)
                    && filter.iter().any(|c| {
                        c.tail.is_empty()
                            && match_compound_standalone(&c.head, node, class_index, env, budget)
                    })
            }
            PseudoClass::Scope => true,
            PseudoClass::Lang(ranges) => resolve_single_node_lang(node)
                .is_some_and(|lang| ranges.iter().any(|r| lang_matches_rfc4647(lang, r))),
            PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
                node.states.contains(PseudoStateFlags::HOST)
                    && match_compound_standalone(inner, node, class_index, env, budget)
            }
            PseudoClass::AnyLink => node_is_hyperlink(node),
            PseudoClass::Link => {
                node_is_hyperlink(node) && !node.states.contains(PseudoStateFlags::VISITED)
            }
            PseudoClass::ReadWrite => {
                if env.capability == CapabilityMatrix::FULL_CASCADE {
                    node_is_read_write(
                        node,
                        single_node_contenteditable(node).unwrap_or(false),
                        false,
                    )
                } else {
                    node.states.contains(PseudoStateFlags::READ_WRITE)
                }
            }
            PseudoClass::ReadOnly => {
                if env.capability == CapabilityMatrix::FULL_CASCADE {
                    !node_is_read_write(
                        node,
                        single_node_contenteditable(node).unwrap_or(false),
                        false,
                    )
                } else {
                    node.states.contains(PseudoStateFlags::READ_ONLY)
                }
            }
            PseudoClass::Defined => node_is_defined(node),
            PseudoClass::Vendor(_) => false,
            other => pseudo_state_flag(other).is_some_and(|flag| node.states.contains(flag)),
        },
    }
}

fn record_ancestors(tree: &ElementTree, node_id: NodeId, ctx: &mut MatchCtx<'_>) {
    if ctx.recorder.is_none() {
        return;
    }
    let mut ancestor = tree.parent(node_id);
    while let Some(a) = ancestor {
        ctx.record(a);
        ancestor = tree.parent(a);
    }
}

fn match_compound_in_tree(
    compound: &CompoundSelector,
    tree: &ElementTree,
    node_id: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    if !ctx.take_step() {
        return false;
    }
    ctx.record(node_id);
    let Some(t_node) = tree.tree_node(node_id) else {
        return false;
    };
    if !element_matches_tag(compound.element.as_ref(), &t_node.facts.tag) {
        return false;
    }
    compound
        .simples
        .iter()
        .all(|s| match_simple_in_tree(s, tree, node_id, env, ctx))
}

fn match_simple_in_tree(
    simple: &SimpleSelector,
    tree: &ElementTree,
    node_id: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    if !ctx.take_step() {
        return false;
    }
    let Some(t_node) = tree.tree_node(node_id) else {
        return false;
    };
    let node = &t_node.facts;
    match simple {
        SimpleSelector::Nesting => false,
        SimpleSelector::Class(c) => tree.tree_index().has_class(node_id, node, c),
        SimpleSelector::Id(id) => node.effective_id() == Some(id.as_str()),
        SimpleSelector::Attribute(attr) => attr_matches_node(attr, node),
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Dir(dir) => {
                if !ctx.take_step() {
                    return false;
                }
                record_ancestors(tree, node_id, ctx);
                let resolved = resolve_node_direction(tree, node_id, env.direction);
                dir_matches(*dir, resolved)
            }
            PseudoClass::Not(list) => {
                let any_matched = list
                    .iter()
                    .any(|c| match_complex_in_tree(c, tree, node_id, env, false, ctx));
                // 步数预算耗尽时必须 fail-closed，绝不因取反翻转为假阳性命中。
                if ctx.exhausted() {
                    return false;
                }
                !any_matched
            }
            PseudoClass::Is(list) | PseudoClass::Where(list) => list
                .iter()
                .any(|c| match_complex_in_tree(c, tree, node_id, env, false, ctx)),
            PseudoClass::Has(rels) => rels.iter().any(|rel| {
                if ctx.can_use_bitset(node_id)
                    && rel.selector.tail.is_empty()
                    && let Some(rf) = tree.relation_facts()
                    && let Some(cid) = ctx
                        .plan
                        .and_then(|p| p.lookup_compound_id(&rel.selector.head))
                {
                    let axis = match rel.leading.unwrap_or(Combinator::Descendant) {
                        Combinator::Child => RelationAxis::Child,
                        Combinator::Descendant => RelationAxis::Descendant,
                        Combinator::NextSibling => RelationAxis::NextSibling,
                        Combinator::SubsequentSibling => RelationAxis::Following,
                    };
                    if let Some(matched) = rf.matches_axis(&tree.nodes, node_id, axis, cid) {
                        return matched;
                    }
                }
                ctx.with_structural(|ctx| match_relative_has(rel, tree, node_id, env, ctx))
            }),
            PseudoClass::Empty => {
                !t_node
                    .children
                    .iter()
                    .any(|&child| !tree.is_synthetic_spacer(child))
                    && !node.has_text_content
            }
            PseudoClass::FirstChild => {
                ctx.take_step() && child_index_1based(tree, node_id) == Some(1)
            }
            PseudoClass::LastChild => {
                ctx.take_step()
                    && child_position(tree, node_id).is_some_and(|(idx, total)| idx == total)
            }
            PseudoClass::OnlyChild => {
                ctx.take_step()
                    && child_position(tree, node_id).is_some_and(|(_, total)| total == 1)
            }
            PseudoClass::FirstOfType => {
                ctx.take_step() && type_index_from_start(tree, node_id) == Some(1)
            }
            PseudoClass::LastOfType => {
                ctx.take_step() && type_index_from_end(tree, node_id) == Some(1)
            }
            PseudoClass::OnlyOfType => {
                ctx.take_step()
                    && type_index_from_start(tree, node_id) == Some(1)
                    && type_index_from_end(tree, node_id) == Some(1)
            }
            PseudoClass::NthChild(ab) => {
                ctx.take_step()
                    && child_index_1based(tree, node_id).is_some_and(|idx| ab.matches(idx))
            }
            PseudoClass::NthChildOf(ab, filter) => ctx
                .with_structural(|ctx| filtered_child_position(tree, node_id, filter, env, ctx))
                .is_some_and(|(idx, _)| ab.matches(idx)),
            PseudoClass::NthLastChild(ab) => {
                ctx.take_step()
                    && child_position(tree, node_id)
                        .is_some_and(|(idx, total)| ab.matches(total - idx + 1))
            }
            PseudoClass::NthLastChildOf(ab, filter) => ctx
                .with_structural(|ctx| filtered_child_position(tree, node_id, filter, env, ctx))
                .is_some_and(|(idx, total)| ab.matches(total - idx + 1)),
            PseudoClass::NthOfType(ab) => {
                ctx.take_step()
                    && type_index_from_start(tree, node_id).is_some_and(|idx| ab.matches(idx))
            }
            PseudoClass::NthLastOfType(ab) => {
                ctx.take_step()
                    && type_index_from_end(tree, node_id).is_some_and(|idx| ab.matches(idx))
            }
            PseudoClass::Root => {
                (!tree.is_detached_subtree() && t_node.parent.is_none())
                    || node.states.contains(PseudoStateFlags::ROOT)
            }
            PseudoClass::Scope => {
                if !ctx.take_step() {
                    return false;
                }
                record_ancestors(tree, node_id, ctx);
                node.states.contains(PseudoStateFlags::SCOPE)
                    || (!ancestor_chain_has_scope(tree, node_id)
                        && ((!tree.is_detached_subtree() && t_node.parent.is_none())
                            || node.states.contains(PseudoStateFlags::ROOT)))
            }
            PseudoClass::Lang(ranges) => {
                if !ctx.take_step() {
                    return false;
                }
                record_ancestors(tree, node_id, ctx);
                resolve_node_lang(tree, node_id)
                    .is_some_and(|lang| ranges.iter().any(|r| lang_matches_rfc4647(lang, r)))
            }
            PseudoClass::HostSelector(inner) => {
                node.states.contains(PseudoStateFlags::HOST)
                    && match_compound_in_tree(inner, tree, node_id, env, ctx)
            }
            PseudoClass::HostContext(inner) => {
                if !node.states.contains(PseudoStateFlags::HOST) {
                    return false;
                }
                ctx.with_structural(|ctx| {
                    let mut cursor = Some(node_id);
                    while let Some(cur) = cursor {
                        if !ctx.take_step() {
                            return false;
                        }
                        if match_compound_in_tree(inner, tree, cur, env, ctx) {
                            return true;
                        }
                        cursor = tree.parent(cur);
                    }
                    false
                })
            }
            PseudoClass::AnyLink => node_is_hyperlink(node),
            PseudoClass::Link => {
                node_is_hyperlink(node) && !node.states.contains(PseudoStateFlags::VISITED)
            }
            PseudoClass::ReadWrite => {
                if env.capability == CapabilityMatrix::FULL_CASCADE {
                    record_ancestors(tree, node_id, ctx);
                    let idx = tree.tree_index();
                    node_is_read_write(
                        node,
                        idx.resolved_contenteditable(node_id),
                        idx.disabled_by_fieldset(node_id),
                    )
                } else {
                    node.states.contains(PseudoStateFlags::READ_WRITE)
                }
            }
            PseudoClass::ReadOnly => {
                if env.capability == CapabilityMatrix::FULL_CASCADE {
                    record_ancestors(tree, node_id, ctx);
                    let idx = tree.tree_index();
                    !node_is_read_write(
                        node,
                        idx.resolved_contenteditable(node_id),
                        idx.disabled_by_fieldset(node_id),
                    )
                } else {
                    node.states.contains(PseudoStateFlags::READ_ONLY)
                }
            }
            PseudoClass::Defined => node_is_defined(node),
            PseudoClass::Vendor(_) => false,
            other => pseudo_state_flag(other).is_some_and(|flag| node.states.contains(flag)),
        },
    }
}

/// 锚定 `:has(rel)` 为 `[:scope] <leading_or_descendant> <rel.selector>`，
/// 使用显式迭代栈与步数预算遍历，避免深树栈溢出与组合符回溯爆炸。
fn match_relative_has(
    rel: &RelativeSelector,
    tree: &ElementTree,
    anchor: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    let leading = rel.leading.unwrap_or(Combinator::Descendant);
    let mut candidates = Vec::new();
    match leading {
        Combinator::Child => {
            for &child in tree.children(anchor) {
                if tree.is_synthetic_spacer(child) {
                    continue;
                }
                if !ctx.take_step() {
                    break;
                }
                collect_chain_targets(&rel.selector, tree, child, env, ctx, &mut candidates);
                if !candidates.is_empty() {
                    return true;
                }
            }
        }
        Combinator::Descendant => {
            collect_descendants_iterative(tree, anchor, ctx, &mut candidates);
            let mut failed = HashSet::new();
            return candidates.into_iter().any(|desc| {
                match_complex_anchored_at(
                    &rel.selector,
                    leading,
                    anchor,
                    tree,
                    desc,
                    env,
                    ctx,
                    &mut failed,
                )
            });
        }
        Combinator::NextSibling => {
            if let Some(next) = tree.tree_node(anchor).and_then(|n| n.next_sibling) {
                collect_chain_targets(&rel.selector, tree, next, env, ctx, &mut candidates);
            }
        }
        Combinator::SubsequentSibling => {
            let mut sib = tree.tree_node(anchor).and_then(|n| n.next_sibling);
            while let Some(s) = sib {
                if !ctx.take_step() {
                    break;
                }
                collect_chain_targets(&rel.selector, tree, s, env, ctx, &mut candidates);
                if !candidates.is_empty() {
                    return true;
                }
                sib = tree.tree_node(s).and_then(|n| n.next_sibling);
            }
        }
    }
    !candidates.is_empty()
}

/// 迭代收集后代节点（显式栈 + 步数预算，自动跳过合成 spacer，杜绝深树递归栈溢出）。
fn collect_descendants_iterative(
    tree: &ElementTree,
    root: NodeId,
    ctx: &mut MatchCtx<'_>,
    out: &mut Vec<NodeId>,
) {
    let mut stack: Vec<NodeId> = Vec::new();
    for &child in tree.children(root).iter().rev() {
        if !tree.is_synthetic_spacer(child) {
            stack.push(child);
        }
    }
    while let Some(curr) = stack.pop() {
        if !ctx.take_step() {
            break;
        }
        out.push(curr);
        for &child in tree.children(curr).iter().rev() {
            if !tree.is_synthetic_spacer(child) {
                stack.push(child);
            }
        }
    }
}

fn collect_chain_targets(
    sel: &ComplexSelector,
    tree: &ElementTree,
    head_candidate: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
    out: &mut Vec<NodeId>,
) {
    if !ctx.take_step() || !match_compound_in_tree(&sel.head, tree, head_candidate, env, ctx) {
        return;
    }
    if sel.tail.is_empty() {
        out.push(head_candidate);
        return;
    }
    let mut visited = HashSet::new();
    advance_forward(sel, 0, tree, head_candidate, env, ctx, &mut visited, out);
}

#[allow(clippy::too_many_arguments)]
fn advance_forward(
    sel: &ComplexSelector,
    tail_idx: usize,
    tree: &ElementTree,
    current: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
    visited: &mut HashSet<(usize, NodeId)>,
    out: &mut Vec<NodeId>,
) {
    if !ctx.take_step() || !visited.insert((tail_idx, current)) {
        return;
    }
    let (comb, compound) = &sel.tail[tail_idx];
    let mut next_nodes = Vec::new();
    match comb {
        Combinator::Child => {
            next_nodes.extend(
                tree.children(current)
                    .iter()
                    .copied()
                    .filter(|&c| !tree.is_synthetic_spacer(c)),
            );
        }
        Combinator::Descendant => {
            collect_descendants_iterative(tree, current, ctx, &mut next_nodes);
        }
        Combinator::NextSibling => {
            if let Some(n) = tree.tree_node(current).and_then(|t| t.next_sibling) {
                next_nodes.push(n);
            }
        }
        Combinator::SubsequentSibling => {
            let mut s = tree.tree_node(current).and_then(|t| t.next_sibling);
            while let Some(id) = s {
                if !ctx.take_step() {
                    break;
                }
                next_nodes.push(id);
                s = tree.tree_node(id).and_then(|t| t.next_sibling);
            }
        }
    }
    for cand in next_nodes {
        if !ctx.take_step() {
            return;
        }
        if !match_compound_in_tree(compound, tree, cand, env, ctx) {
            continue;
        }
        if tail_idx + 1 == sel.tail.len() {
            out.push(cand);
            return;
        }
        advance_forward(sel, tail_idx + 1, tree, cand, env, ctx, visited, out);
        if !out.is_empty() {
            return;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn match_complex_anchored_at(
    sel: &ComplexSelector,
    leading: Combinator,
    anchor: NodeId,
    tree: &ElementTree,
    subject: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
    failed: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if !ctx.take_step() || !match_compound_in_tree(sel.subject(), tree, subject, env, ctx) {
        return false;
    }
    if sel.tail.is_empty() {
        return is_related_to_anchor(leading, anchor, tree, subject, ctx);
    }
    match_chain_to_anchor(
        sel,
        sel.tail.len() - 1,
        leading,
        anchor,
        tree,
        subject,
        env,
        ctx,
        failed,
    )
}

#[allow(clippy::too_many_arguments)]
fn match_chain_to_anchor(
    sel: &ComplexSelector,
    tail_idx: usize,
    leading: Combinator,
    anchor: NodeId,
    tree: &ElementTree,
    right_node: NodeId,
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
    failed: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if !ctx.take_step() || failed.contains(&(tail_idx, right_node)) {
        return false;
    }
    let combinator = sel.tail[tail_idx].0;
    let left_compound = if tail_idx == 0 {
        &sel.head
    } else {
        &sel.tail[tail_idx - 1].1
    };
    let mut check_left = |candidate: NodeId, ctx: &mut MatchCtx<'_>| -> bool {
        if !match_compound_in_tree(left_compound, tree, candidate, env, ctx) {
            return false;
        }
        if tail_idx == 0 {
            is_related_to_anchor(leading, anchor, tree, candidate, ctx)
        } else {
            match_chain_to_anchor(
                sel,
                tail_idx - 1,
                leading,
                anchor,
                tree,
                candidate,
                env,
                ctx,
                failed,
            )
        }
    };
    let matched = match combinator {
        Combinator::Child => tree.parent(right_node).is_some_and(|p| check_left(p, ctx)),
        Combinator::Descendant => {
            let mut c = tree.parent(right_node);
            let mut found = false;
            while let Some(ancestor) = c {
                if ancestor == anchor || !ctx.take_step() {
                    break;
                }
                if check_left(ancestor, ctx) {
                    found = true;
                    break;
                }
                c = tree.parent(ancestor);
            }
            found
        }
        Combinator::NextSibling => tree
            .tree_node(right_node)
            .and_then(|n| n.prev_sibling)
            .is_some_and(|s| check_left(s, ctx)),
        Combinator::SubsequentSibling => {
            let mut c = tree.tree_node(right_node).and_then(|n| n.prev_sibling);
            let mut found = false;
            while let Some(sib) = c {
                if !ctx.take_step() {
                    break;
                }
                if check_left(sib, ctx) {
                    found = true;
                    break;
                }
                c = tree.tree_node(sib).and_then(|n| n.prev_sibling);
            }
            found
        }
    };
    if !matched {
        failed.insert((tail_idx, right_node));
    }
    matched
}

fn is_related_to_anchor(
    leading: Combinator,
    anchor: NodeId,
    tree: &ElementTree,
    node: NodeId,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    match leading {
        Combinator::Child => tree.parent(node) == Some(anchor),
        Combinator::Descendant => {
            let mut c = tree.parent(node);
            while let Some(ancestor) = c {
                if !ctx.take_step() {
                    return false;
                }
                if ancestor == anchor {
                    return true;
                }
                c = tree.parent(ancestor);
            }
            false
        }
        Combinator::NextSibling => {
            tree.tree_node(anchor).and_then(|n| n.next_sibling) == Some(node)
        }
        Combinator::SubsequentSibling => {
            let mut s = tree.tree_node(anchor).and_then(|n| n.next_sibling);
            while let Some(sib) = s {
                if !ctx.take_step() {
                    return false;
                }
                if sib == node {
                    return true;
                }
                s = tree.tree_node(sib).and_then(|n| n.next_sibling);
            }
            false
        }
    }
}

fn ancestor_chain_has_scope(tree: &ElementTree, node_id: NodeId) -> bool {
    tree.tree_index().has_scope_chain(node_id)
}

fn node_lang_attr(node: &NodeFacts) -> Option<&str> {
    node.raw_attr("lang")
}

fn resolve_single_node_lang(node: &NodeFacts) -> Option<&str> {
    node_lang_attr(node).filter(|s| !s.is_empty())
}

fn resolve_node_lang(tree: &ElementTree, node_id: NodeId) -> Option<&str> {
    let lang_node = tree.tree_index().resolved_lang_node(node_id)?;
    tree.node(lang_node).and_then(node_lang_attr)
}

/// 从节点事实（`NodeFacts.direction` 或 HTML `dir` 属性）读取书写方向提示；
/// 当 `walk_ancestors` 为 `true` 时，对树内节点沿祖先链向上查找（与 `:dir()` 语义一致）。
pub(crate) fn resolve_facts_direction_hint(
    facts: &Facts,
    walk_ancestors: bool,
) -> Option<CascadeDirection> {
    match &facts.inner {
        FactsInner::Standalone { node, .. } => resolve_single_node_direction(node),
        FactsInner::InTree { tree, node } => {
            if !walk_ancestors {
                return tree
                    .tree_node(*node)
                    .and_then(|t| resolve_single_node_direction(&t.facts));
            }
            tree.tree_index().resolved_dir(*node)
        }
    }
}

pub(crate) fn element_matches_tag(sel: Option<&ElementSelector>, tag: &str) -> bool {
    match sel {
        None | Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal) => true,
        Some(ElementSelector::Tag(t) | ElementSelector::AnyNamespaceTag(t)) => {
            t.eq_ignore_ascii_case(tag)
        }
        Some(ElementSelector::NoNamespaceUniversal | ElementSelector::NoNamespaceTag(_)) => false,
    }
}

fn dir_matches(expected: TextDirection, actual: CascadeDirection) -> bool {
    matches!(
        (expected, actual),
        (TextDirection::Ltr, CascadeDirection::Ltr) | (TextDirection::Rtl, CascadeDirection::Rtl)
    )
}

fn resolve_single_node_direction(node: &NodeFacts) -> Option<CascadeDirection> {
    if let Some(dir) = node.direction {
        return Some(dir);
    }
    let attr_dir = node.raw_attr("dir")?;
    if attr_dir.eq_ignore_ascii_case("rtl") {
        Some(CascadeDirection::Rtl)
    } else if attr_dir.eq_ignore_ascii_case("ltr") {
        Some(CascadeDirection::Ltr)
    } else {
        None
    }
}

fn resolve_node_direction(
    tree: &ElementTree,
    node_id: NodeId,
    default_dir: CascadeDirection,
) -> CascadeDirection {
    tree.tree_index()
        .resolved_dir(node_id)
        .unwrap_or(default_dir)
}

fn child_index_1based(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
    child_position(tree, node_id).map(|(idx, _)| idx)
}

fn child_position(tree: &ElementTree, node_id: NodeId) -> Option<(usize, usize)> {
    let tn = tree.tree_node(node_id)?;
    if let Some(logical) = tn.logical_position {
        return Some((logical.index_1based, logical.total));
    }
    if tn.parent.is_none() {
        return (!tree.is_detached_subtree()).then_some((1, 1));
    }
    tree.tree_index().author_child_position(node_id)
}

fn filtered_child_position(
    tree: &ElementTree,
    node_id: NodeId,
    filter: &[ComplexSelector],
    env: &Environment,
    ctx: &mut MatchCtx<'_>,
) -> Option<(usize, usize)> {
    let self_matches = filter
        .iter()
        .any(|c| match_complex_in_tree(c, tree, node_id, env, false, ctx));
    if ctx.exhausted() || !self_matches {
        return None;
    }
    let Some(parent) = tree.parent(node_id) else {
        return (!tree.is_detached_subtree()).then_some((1, 1));
    };
    let mut idx = 0usize;
    let mut total = 0usize;
    for &sib in tree.children(parent) {
        if tree.is_synthetic_spacer(sib) {
            continue;
        }
        if !ctx.take_step() {
            return None;
        }
        let matches = if sib == node_id {
            true
        } else {
            filter
                .iter()
                .any(|c| match_complex_in_tree(c, tree, sib, env, false, ctx))
        };
        if ctx.exhausted() {
            return None;
        }
        if matches {
            total += 1;
            if sib == node_id {
                idx = total;
            }
        }
    }
    if ctx.exhausted() {
        return None;
    }
    (idx > 0).then_some((idx, total))
}

/// 返回节点自起端起的 1-based 同标签顺位；存在逻辑位置覆盖时绝不回退物理挂载窗口序号。
fn type_index_from_start(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
    let tn = tree.tree_node(node_id)?;
    if let Some(pos) = tn.logical_position {
        return pos.of_type_from_start;
    }
    if tn.parent.is_none() && tree.is_detached_subtree() {
        return None;
    }
    tree.tree_index().type_position(node_id).map(|(idx, _)| idx)
}

/// 返回节点自末端起的 1-based 同标签倒序位；存在逻辑位置覆盖时绝不回退物理挂载窗口序号。
fn type_index_from_end(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
    let tn = tree.tree_node(node_id)?;
    if let Some(pos) = tn.logical_position {
        return pos.of_type_from_end;
    }
    if tn.parent.is_none() && tree.is_detached_subtree() {
        return None;
    }
    tree.tree_index()
        .type_position(node_id)
        .map(|(idx, total)| total - idx + 1)
}

pub(crate) fn pseudo_state_flag(pc: &PseudoClass) -> Option<PseudoStateFlags> {
    match pc {
        PseudoClass::Hover => Some(PseudoStateFlags::HOVER),
        PseudoClass::Focus => Some(PseudoStateFlags::FOCUS),
        PseudoClass::FocusVisible => Some(PseudoStateFlags::FOCUS_VISIBLE),
        PseudoClass::FocusWithin => Some(PseudoStateFlags::FOCUS_WITHIN),
        PseudoClass::Active => Some(PseudoStateFlags::ACTIVE),
        PseudoClass::Disabled => Some(PseudoStateFlags::DISABLED),
        PseudoClass::Enabled => Some(PseudoStateFlags::ENABLED),
        PseudoClass::Checked => Some(PseudoStateFlags::CHECKED),
        PseudoClass::Indeterminate => Some(PseudoStateFlags::INDETERMINATE),
        PseudoClass::PlaceholderShown => Some(PseudoStateFlags::PLACEHOLDER_SHOWN),
        PseudoClass::Autofill => Some(PseudoStateFlags::AUTOFILL),
        PseudoClass::Optional => Some(PseudoStateFlags::OPTIONAL),
        PseudoClass::Required => Some(PseudoStateFlags::REQUIRED),
        PseudoClass::Valid => Some(PseudoStateFlags::VALID),
        PseudoClass::Invalid => Some(PseudoStateFlags::INVALID),
        PseudoClass::UserValid => Some(PseudoStateFlags::USER_VALID),
        PseudoClass::UserInvalid => Some(PseudoStateFlags::USER_INVALID),
        PseudoClass::InRange => Some(PseudoStateFlags::IN_RANGE),
        PseudoClass::OutOfRange => Some(PseudoStateFlags::OUT_OF_RANGE),
        PseudoClass::ReadOnly => Some(PseudoStateFlags::READ_ONLY),
        PseudoClass::ReadWrite => Some(PseudoStateFlags::READ_WRITE),
        PseudoClass::Target => Some(PseudoStateFlags::TARGET),
        PseudoClass::Link => Some(PseudoStateFlags::LINK),
        PseudoClass::Visited => Some(PseudoStateFlags::VISITED),
        PseudoClass::Inert => Some(PseudoStateFlags::INERT),
        PseudoClass::Open => Some(PseudoStateFlags::OPEN),
        PseudoClass::PopoverOpen => Some(PseudoStateFlags::POPOVER_OPEN),
        PseudoClass::Defined => Some(PseudoStateFlags::DEFINED),
        PseudoClass::Modal => Some(PseudoStateFlags::MODAL),
        PseudoClass::Fullscreen => Some(PseudoStateFlags::FULLSCREEN),
        PseudoClass::Default => Some(PseudoStateFlags::DEFAULT_STATE),
        PseudoClass::Host => Some(PseudoStateFlags::HOST),
        PseudoClass::Scope => Some(PseudoStateFlags::SCOPE),
        PseudoClass::Root => Some(PseudoStateFlags::ROOT),
        _ => None,
    }
}

/// HTML 超链接判定：`<a href>`、`<area href>` 或显式 `LINK`/`VISITED` 状态位（`<link href>` 不属于超链接）。
fn node_is_hyperlink(node: &NodeFacts) -> bool {
    if node.states.contains(PseudoStateFlags::LINK)
        || node.states.contains(PseudoStateFlags::VISITED)
    {
        return true;
    }
    (node.tag.eq_ignore_ascii_case("a") || node.tag.eq_ignore_ascii_case("area"))
        && node.raw_attr("href").is_some()
}

/// HTML `:read-write` 判定（`:read-only` 在 `FULL_CASCADE` 下严格为其逻辑补集）。
///
/// `<input>` 与 `<textarea>` 的可编辑性仅由自身类型、`readonly` 与禁用状态决定，不回落到 `contenteditable`。
fn node_is_read_write(
    node: &NodeFacts,
    resolved_contenteditable: bool,
    disabled_by_fieldset: bool,
) -> bool {
    if node.states.contains(PseudoStateFlags::READ_WRITE) {
        return true;
    }
    if node.states.contains(PseudoStateFlags::READ_ONLY) {
        return false;
    }
    let is_disabled = disabled_by_fieldset
        || node.raw_attr("disabled").is_some()
        || node.states.contains(PseudoStateFlags::DISABLED);
    if node.tag.eq_ignore_ascii_case("input") {
        let non_editable_type = node.raw_attr("type").is_some_and(|ty| {
            ty.eq_ignore_ascii_case("checkbox")
                || ty.eq_ignore_ascii_case("radio")
                || ty.eq_ignore_ascii_case("button")
                || ty.eq_ignore_ascii_case("submit")
                || ty.eq_ignore_ascii_case("reset")
                || ty.eq_ignore_ascii_case("image")
                || ty.eq_ignore_ascii_case("hidden")
                || ty.eq_ignore_ascii_case("file")
                || ty.eq_ignore_ascii_case("range")
                || ty.eq_ignore_ascii_case("color")
        });
        return !non_editable_type && !is_disabled && node.raw_attr("readonly").is_none();
    }
    if node.tag.eq_ignore_ascii_case("textarea") {
        return !is_disabled && node.raw_attr("readonly").is_none();
    }
    resolved_contenteditable
}

/// HTML `:defined` 判定：非自定义元素标签（含 8 个保留带连字符 MathML/SVG 标签）默认已定义，
/// 潜在自定义元素名仅在显式置位 `PseudoStateFlags::DEFINED` 时匹配。
fn node_is_defined(node: &NodeFacts) -> bool {
    if node.states.contains(PseudoStateFlags::DEFINED) {
        return true;
    }
    let lower = node.tag.to_ascii_lowercase();
    let is_potential_custom = lower.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && lower.contains('-')
        && !matches!(
            lower.as_str(),
            "annotation-xml"
                | "color-profile"
                | "font-face"
                | "font-face-src"
                | "font-face-uri"
                | "font-face-format"
                | "font-face-name"
                | "missing-glyph"
        );
    !is_potential_custom
}
