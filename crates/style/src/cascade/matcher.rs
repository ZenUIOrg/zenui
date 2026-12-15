//! CSS Selectors Level 4 选择器匹配引擎（含独立节点/整树一致性与防 DoS 步数/记忆化上界）。
//!
//! 条件规则（`@media` / `@container` / `@supports` / `@starting-style`）求值位于
//! [`super::matcher_conditions`] 并由此模块统一重导出。

use std::collections::HashSet;
use std::sync::OnceLock;

use zenui_css::selector::{
    AttrCaseSensitivity, AttrMatcher, AttributeSelector, Combinator, ComplexSelector,
    CompoundSelector, ElementSelector, PseudoClass, PseudoElement, RelativeSelector, SelectorList,
    SimpleSelector, TextDirection,
};

use super::capability::CapabilityMatrix;
use super::facts::{
    ElementTree, Environment, Facts, FactsInner, NodeFacts, NodeId, PseudoStateFlags,
    standalone_has_class,
};
use super::facts_index::{ClassIndex, single_node_contenteditable};
pub(crate) use super::matcher_conditions::conditions_active;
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

/// 匹配选择器列表，返回所有实际命中分支中的最高特异性（未命中返回 `None`）。
///
/// 全部逗号分支共享同一个 [`MatchBudget`]，防止超大分支数绕过单次匹配步数上限。
pub(crate) fn match_selector_list(
    list: &SelectorList,
    facts: &Facts,
    env: &Environment,
) -> Option<CascadeSpecificity> {
    let mut best: Option<CascadeSpecificity> = None;
    let mut budget = MatchBudget::new();
    for sel in &list.selectors {
        if budget.exhausted {
            break;
        }
        if match_complex_for_subject(sel, facts, env, &mut budget) && !budget.exhausted {
            let spec = CascadeSpecificity::from_css(sel.specificity());
            best = Some(best.map_or(spec, |prev| prev.max(spec)));
        }
    }
    best
}

fn match_complex_for_subject(
    sel: &ComplexSelector,
    facts: &Facts,
    env: &Environment,
    budget: &mut MatchBudget,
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
            match_compound_standalone(&sel.head, node, class_index, env, budget)
        }
        FactsInner::InTree { tree, node } => {
            match_complex_in_tree(sel, tree, *node, env, true, budget)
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
    budget: &mut MatchBudget,
) -> bool {
    if !budget.take_step() {
        return false;
    }
    if sel.tail.is_empty() {
        if !allow_subject_pseudo_element && sel.head.pseudo_element.is_some() {
            return false;
        }
        return match_compound_in_tree(&sel.head, tree, node, env, budget);
    }
    let last_idx = sel.tail.len() - 1;
    let (_, last_compound) = &sel.tail[last_idx];
    if !allow_subject_pseudo_element && last_compound.pseudo_element.is_some() {
        return false;
    }
    if !match_compound_in_tree(last_compound, tree, node, env, budget) {
        return false;
    }
    let mut failed = HashSet::new();
    match_combinator_chain(sel, last_idx, tree, node, env, budget, &mut failed)
}

fn match_combinator_chain(
    sel: &ComplexSelector,
    tail_idx: usize,
    tree: &ElementTree,
    right_node: NodeId,
    env: &Environment,
    budget: &mut MatchBudget,
    failed: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if !budget.take_step() || failed.contains(&(tail_idx, right_node)) {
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
    let mut check_left = |candidate: NodeId, budget: &mut MatchBudget| -> bool {
        if !match_compound_in_tree(left_compound, tree, candidate, env, budget) {
            return false;
        }
        if tail_idx == 0 {
            true
        } else {
            match_combinator_chain(sel, tail_idx - 1, tree, candidate, env, budget, failed)
        }
    };
    let matched = match combinator {
        Combinator::Child => tree
            .parent(right_node)
            .is_some_and(|p| check_left(p, budget)),
        Combinator::Descendant => {
            let mut cursor = tree.parent(right_node);
            let mut found = false;
            while let Some(ancestor) = cursor {
                if !budget.take_step() {
                    break;
                }
                if check_left(ancestor, budget) {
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
            .is_some_and(|s| check_left(s, budget)),
        Combinator::SubsequentSibling => {
            let mut cursor = tree.tree_node(right_node).and_then(|n| n.prev_sibling);
            let mut found = false;
            while let Some(sib) = cursor {
                if !budget.take_step() {
                    break;
                }
                if check_left(sib, budget) {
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
    if !element_matches(compound.element.as_ref(), &node.tag) {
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
        SimpleSelector::Attribute(attr) => attr_matches(attr, node),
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
            other => state_flag_for_pseudo(other).is_some_and(|flag| node.states.contains(flag)),
        },
    }
}

fn match_compound_in_tree(
    compound: &CompoundSelector,
    tree: &ElementTree,
    node_id: NodeId,
    env: &Environment,
    budget: &mut MatchBudget,
) -> bool {
    if !budget.take_step() {
        return false;
    }
    let Some(t_node) = tree.tree_node(node_id) else {
        return false;
    };
    if !element_matches(compound.element.as_ref(), &t_node.facts.tag) {
        return false;
    }
    compound
        .simples
        .iter()
        .all(|s| match_simple_in_tree(s, tree, node_id, env, budget))
}

fn match_simple_in_tree(
    simple: &SimpleSelector,
    tree: &ElementTree,
    node_id: NodeId,
    env: &Environment,
    budget: &mut MatchBudget,
) -> bool {
    if !budget.take_step() {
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
        SimpleSelector::Attribute(attr) => attr_matches(attr, node),
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Dir(dir) => {
                if !budget.take_step() {
                    return false;
                }
                let resolved = resolve_node_direction(tree, node_id, env.direction);
                dir_matches(*dir, resolved)
            }
            PseudoClass::Not(list) => {
                let any_matched = list
                    .iter()
                    .any(|c| match_complex_in_tree(c, tree, node_id, env, false, budget));
                // 步数预算耗尽时必须 fail-closed，绝不因取反翻转为假阳性命中。
                if budget.exhausted {
                    return false;
                }
                !any_matched
            }
            PseudoClass::Is(list) | PseudoClass::Where(list) => list
                .iter()
                .any(|c| match_complex_in_tree(c, tree, node_id, env, false, budget)),
            PseudoClass::Has(rels) => rels
                .iter()
                .any(|rel| match_relative_has(rel, tree, node_id, env, budget)),
            PseudoClass::Empty => t_node.children.is_empty() && !node.has_text_content,
            PseudoClass::FirstChild => {
                budget.take_step() && child_index_1based(tree, node_id) == Some(1)
            }
            PseudoClass::LastChild => {
                if !budget.take_step() {
                    return false;
                }
                let Some((idx, total)) = child_position(tree, node_id) else {
                    return false;
                };
                idx == total
            }
            PseudoClass::OnlyChild => {
                if !budget.take_step() {
                    return false;
                }
                let Some((_, total)) = child_position(tree, node_id) else {
                    return false;
                };
                total == 1
            }
            PseudoClass::FirstOfType => {
                budget.take_step() && type_position(tree, node_id).is_some_and(|(idx, _)| idx == 1)
            }
            PseudoClass::LastOfType => {
                budget.take_step()
                    && type_position(tree, node_id).is_some_and(|(idx, total)| idx == total)
            }
            PseudoClass::OnlyOfType => {
                budget.take_step()
                    && type_position(tree, node_id).is_some_and(|(_, total)| total == 1)
            }
            PseudoClass::NthChild(ab) => {
                budget.take_step()
                    && child_index_1based(tree, node_id).is_some_and(|idx| ab.matches(idx))
            }
            PseudoClass::NthChildOf(ab, filter) => {
                filtered_child_position(tree, node_id, filter, env, budget)
                    .is_some_and(|(idx, _)| ab.matches(idx))
            }
            PseudoClass::NthLastChild(ab) => {
                budget.take_step()
                    && child_position(tree, node_id)
                        .is_some_and(|(idx, total)| ab.matches(total - idx + 1))
            }
            PseudoClass::NthLastChildOf(ab, filter) => {
                filtered_child_position(tree, node_id, filter, env, budget)
                    .is_some_and(|(idx, total)| ab.matches(total - idx + 1))
            }
            PseudoClass::NthOfType(ab) => {
                budget.take_step()
                    && type_position(tree, node_id).is_some_and(|(idx, _)| ab.matches(idx))
            }
            PseudoClass::NthLastOfType(ab) => {
                budget.take_step()
                    && type_position(tree, node_id)
                        .is_some_and(|(idx, total)| ab.matches(total - idx + 1))
            }
            PseudoClass::Root => {
                t_node.parent.is_none() || node.states.contains(PseudoStateFlags::ROOT)
            }
            PseudoClass::Scope => {
                if !budget.take_step() {
                    return false;
                }
                node.states.contains(PseudoStateFlags::SCOPE)
                    || (!ancestor_chain_has_scope(tree, node_id)
                        && (t_node.parent.is_none()
                            || node.states.contains(PseudoStateFlags::ROOT)))
            }
            PseudoClass::Lang(ranges) => {
                budget.take_step()
                    && resolve_node_lang(tree, node_id)
                        .is_some_and(|lang| ranges.iter().any(|r| lang_matches_rfc4647(lang, r)))
            }
            PseudoClass::HostSelector(inner) => {
                node.states.contains(PseudoStateFlags::HOST)
                    && match_compound_in_tree(inner, tree, node_id, env, budget)
            }
            PseudoClass::HostContext(inner) => {
                if !node.states.contains(PseudoStateFlags::HOST) {
                    return false;
                }
                let mut cursor = Some(node_id);
                while let Some(cur) = cursor {
                    if !budget.take_step() {
                        return false;
                    }
                    if match_compound_in_tree(inner, tree, cur, env, budget) {
                        return true;
                    }
                    cursor = tree.parent(cur);
                }
                false
            }
            PseudoClass::AnyLink => node_is_hyperlink(node),
            PseudoClass::Link => {
                node_is_hyperlink(node) && !node.states.contains(PseudoStateFlags::VISITED)
            }
            PseudoClass::ReadWrite => {
                if env.capability == CapabilityMatrix::FULL_CASCADE {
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
            other => state_flag_for_pseudo(other).is_some_and(|flag| node.states.contains(flag)),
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
    budget: &mut MatchBudget,
) -> bool {
    let leading = rel.leading.unwrap_or(Combinator::Descendant);
    let mut candidates = Vec::new();
    match leading {
        Combinator::Child => {
            for &child in tree.children(anchor) {
                if !budget.take_step() {
                    break;
                }
                collect_chain_targets(&rel.selector, tree, child, env, budget, &mut candidates);
                if !candidates.is_empty() {
                    return true;
                }
            }
        }
        Combinator::Descendant => {
            collect_descendants_iterative(tree, anchor, budget, &mut candidates);
            let mut failed = HashSet::new();
            return candidates.into_iter().any(|desc| {
                match_complex_anchored_at(
                    &rel.selector,
                    leading,
                    anchor,
                    tree,
                    desc,
                    env,
                    budget,
                    &mut failed,
                )
            });
        }
        Combinator::NextSibling => {
            if let Some(next) = tree.tree_node(anchor).and_then(|n| n.next_sibling) {
                collect_chain_targets(&rel.selector, tree, next, env, budget, &mut candidates);
            }
        }
        Combinator::SubsequentSibling => {
            let mut sib = tree.tree_node(anchor).and_then(|n| n.next_sibling);
            while let Some(s) = sib {
                if !budget.take_step() {
                    break;
                }
                collect_chain_targets(&rel.selector, tree, s, env, budget, &mut candidates);
                if !candidates.is_empty() {
                    return true;
                }
                sib = tree.tree_node(s).and_then(|n| n.next_sibling);
            }
        }
    }
    !candidates.is_empty()
}

/// 迭代收集后代节点（显式栈 + 步数预算，彻底杜绝深树递归栈溢出）。
fn collect_descendants_iterative(
    tree: &ElementTree,
    root: NodeId,
    budget: &mut MatchBudget,
    out: &mut Vec<NodeId>,
) {
    let mut stack: Vec<NodeId> = Vec::new();
    for &child in tree.children(root).iter().rev() {
        stack.push(child);
    }
    while let Some(curr) = stack.pop() {
        if !budget.take_step() {
            break;
        }
        out.push(curr);
        for &child in tree.children(curr).iter().rev() {
            stack.push(child);
        }
    }
}

fn collect_chain_targets(
    sel: &ComplexSelector,
    tree: &ElementTree,
    head_candidate: NodeId,
    env: &Environment,
    budget: &mut MatchBudget,
    out: &mut Vec<NodeId>,
) {
    if !budget.take_step() || !match_compound_in_tree(&sel.head, tree, head_candidate, env, budget)
    {
        return;
    }
    if sel.tail.is_empty() {
        out.push(head_candidate);
        return;
    }
    let mut visited = HashSet::new();
    advance_forward(sel, 0, tree, head_candidate, env, budget, &mut visited, out);
}

#[allow(clippy::too_many_arguments)]
fn advance_forward(
    sel: &ComplexSelector,
    tail_idx: usize,
    tree: &ElementTree,
    current: NodeId,
    env: &Environment,
    budget: &mut MatchBudget,
    visited: &mut HashSet<(usize, NodeId)>,
    out: &mut Vec<NodeId>,
) {
    if !budget.take_step() || !visited.insert((tail_idx, current)) {
        return;
    }
    let (comb, compound) = &sel.tail[tail_idx];
    let mut next_nodes = Vec::new();
    match comb {
        Combinator::Child => next_nodes.extend_from_slice(tree.children(current)),
        Combinator::Descendant => {
            collect_descendants_iterative(tree, current, budget, &mut next_nodes);
        }
        Combinator::NextSibling => {
            if let Some(n) = tree.tree_node(current).and_then(|t| t.next_sibling) {
                next_nodes.push(n);
            }
        }
        Combinator::SubsequentSibling => {
            let mut s = tree.tree_node(current).and_then(|t| t.next_sibling);
            while let Some(id) = s {
                if !budget.take_step() {
                    break;
                }
                next_nodes.push(id);
                s = tree.tree_node(id).and_then(|t| t.next_sibling);
            }
        }
    }
    for cand in next_nodes {
        if !budget.take_step() {
            return;
        }
        if !match_compound_in_tree(compound, tree, cand, env, budget) {
            continue;
        }
        if tail_idx + 1 == sel.tail.len() {
            out.push(cand);
            return;
        }
        advance_forward(sel, tail_idx + 1, tree, cand, env, budget, visited, out);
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
    budget: &mut MatchBudget,
    failed: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if !budget.take_step() || !match_compound_in_tree(sel.subject(), tree, subject, env, budget) {
        return false;
    }
    if sel.tail.is_empty() {
        return is_related_to_anchor(leading, anchor, tree, subject, budget);
    }
    match_chain_to_anchor(
        sel,
        sel.tail.len() - 1,
        leading,
        anchor,
        tree,
        subject,
        env,
        budget,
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
    budget: &mut MatchBudget,
    failed: &mut HashSet<(usize, NodeId)>,
) -> bool {
    if !budget.take_step() || failed.contains(&(tail_idx, right_node)) {
        return false;
    }
    let combinator = sel.tail[tail_idx].0;
    let left_compound = if tail_idx == 0 {
        &sel.head
    } else {
        &sel.tail[tail_idx - 1].1
    };
    let mut check_left = |candidate: NodeId, budget: &mut MatchBudget| -> bool {
        if !match_compound_in_tree(left_compound, tree, candidate, env, budget) {
            return false;
        }
        if tail_idx == 0 {
            is_related_to_anchor(leading, anchor, tree, candidate, budget)
        } else {
            match_chain_to_anchor(
                sel,
                tail_idx - 1,
                leading,
                anchor,
                tree,
                candidate,
                env,
                budget,
                failed,
            )
        }
    };
    let matched = match combinator {
        Combinator::Child => tree
            .parent(right_node)
            .is_some_and(|p| check_left(p, budget)),
        Combinator::Descendant => {
            let mut c = tree.parent(right_node);
            let mut found = false;
            while let Some(ancestor) = c {
                if ancestor == anchor || !budget.take_step() {
                    break;
                }
                if check_left(ancestor, budget) {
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
            .is_some_and(|s| check_left(s, budget)),
        Combinator::SubsequentSibling => {
            let mut c = tree.tree_node(right_node).and_then(|n| n.prev_sibling);
            let mut found = false;
            while let Some(sib) = c {
                if !budget.take_step() {
                    break;
                }
                if check_left(sib, budget) {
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
    budget: &mut MatchBudget,
) -> bool {
    match leading {
        Combinator::Child => tree.parent(node) == Some(anchor),
        Combinator::Descendant => {
            let mut c = tree.parent(node);
            while let Some(ancestor) = c {
                if !budget.take_step() {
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
                if !budget.take_step() {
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

/// 校验元素 HTML `lang` 属性值是否满足 RFC 4647 子标签语法（`1*8ALPHA *("-" 1*8ALPHANUM)`），
/// 与 Chrome 158 `:lang()` 匹配边界保持一致（无命名空间 HTML `xml:lang` 不参与 `:lang()`）。
fn is_valid_rfc4647_lang_tag(lang: &str) -> bool {
    let mut subs = lang.split('-');
    let Some(first) = subs.next() else {
        return false;
    };
    if !(1..=8).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    subs.all(|sub| (1..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// 校验 `:lang(...)` 参数是否满足 RFC 4647 扩展语言范围语法（`(1*8ALPHA / "*") *("-" (1*8ALPHANUM / "*"))`）。
fn is_valid_rfc4647_extended_range(range: &str) -> bool {
    let mut subs = range.split('-');
    let Some(first) = subs.next() else {
        return false;
    };
    if first != "*"
        && (!(1..=8).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return false;
    }
    subs.all(|sub| {
        sub == "*"
            || ((1..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
    })
}

/// 按 RFC 4647 扩展语言范围过滤算法匹配 `:lang(...)`（ASCII 大小写不敏感，支持 `*` 与子标签跳过，
/// 单字符子标签阻断跳过；不做 IANA 注册表规范化或 extlang 改写，与 Chrome 158 行为一致）。
fn lang_matches_rfc4647(lang: &str, range: &str) -> bool {
    if !is_valid_rfc4647_lang_tag(lang) || !is_valid_rfc4647_extended_range(range) {
        return false;
    }
    let lang_subs: Vec<&str> = lang.split('-').collect();
    let range_subs: Vec<&str> = range.split('-').collect();
    if lang_subs.is_empty()
        || range_subs.is_empty()
        || lang_subs[0].is_empty()
        || range_subs[0].is_empty()
    {
        return false;
    }
    if range_subs[0] != "*" && !range_subs[0].eq_ignore_ascii_case(lang_subs[0]) {
        return false;
    }
    let mut li = 1usize;
    let mut ri = 1usize;
    while ri < range_subs.len() {
        let r = range_subs[ri];
        if r == "*" {
            ri += 1;
            continue;
        }
        if li >= lang_subs.len() {
            return false;
        }
        if r.eq_ignore_ascii_case(lang_subs[li]) {
            ri += 1;
            li += 1;
        } else if lang_subs[li].len() == 1 {
            return false;
        } else {
            li += 1;
        }
    }
    true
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

fn element_matches(sel: Option<&ElementSelector>, tag: &str) -> bool {
    match sel {
        None | Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal) => true,
        Some(ElementSelector::Tag(t) | ElementSelector::AnyNamespaceTag(t)) => {
            t.eq_ignore_ascii_case(tag)
        }
        Some(ElementSelector::NoNamespaceUniversal | ElementSelector::NoNamespaceTag(_)) => false,
    }
}

/// WHATWG HTML 标准规定的 46 个默认 ASCII 大小写不敏感属性值匹配列表（显式 `s` 修饰符仍强制区分大小写）。
fn is_html_case_insensitive_attr(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "accept"
            | "accept-charset"
            | "align"
            | "alink"
            | "axis"
            | "bgcolor"
            | "charset"
            | "checked"
            | "clear"
            | "codetype"
            | "color"
            | "compact"
            | "declare"
            | "defer"
            | "dir"
            | "direction"
            | "disabled"
            | "enctype"
            | "face"
            | "frame"
            | "hreflang"
            | "http-equiv"
            | "lang"
            | "language"
            | "link"
            | "media"
            | "method"
            | "multiple"
            | "nohref"
            | "noresize"
            | "noshade"
            | "nowrap"
            | "readonly"
            | "rel"
            | "rev"
            | "rules"
            | "scope"
            | "scrolling"
            | "selected"
            | "shape"
            | "target"
            | "text"
            | "type"
            | "valign"
            | "valuetype"
            | "vlink"
    )
}

fn attr_matches(attr: &AttributeSelector, node: &NodeFacts) -> bool {
    let Some(actual) = node.attr(&attr.name) else {
        return false;
    };
    let actual = actual.as_ref();
    let Some(ref matcher) = attr.matcher else {
        return true;
    };
    let case_insensitive = match attr.case_sensitivity {
        AttrCaseSensitivity::Insensitive => true,
        AttrCaseSensitivity::Sensitive => false,
        AttrCaseSensitivity::Default => is_html_case_insensitive_attr(&attr.name),
    };
    match matcher {
        AttrMatcher::Exact(expected) => {
            if case_insensitive {
                actual.eq_ignore_ascii_case(expected)
            } else {
                actual == expected
            }
        }
        AttrMatcher::Includes(word) => {
            // CSS Selectors 4：空白分隔词仅按 5 个 ASCII 空白字节切分与判定，NBSP / U+3000 / U+000B 属合法词内字符。
            if word.is_empty() || word.bytes().any(|b| b.is_ascii_whitespace()) {
                return false;
            }
            actual.split_ascii_whitespace().any(|tok| {
                if case_insensitive {
                    tok.eq_ignore_ascii_case(word)
                } else {
                    tok == word
                }
            })
        }
        AttrMatcher::Prefix(prefix) => {
            if prefix.is_empty() {
                return false;
            }
            if case_insensitive {
                actual
                    .get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            } else {
                actual.starts_with(prefix.as_str())
            }
        }
        AttrMatcher::Suffix(suffix) => {
            if suffix.is_empty() {
                return false;
            }
            if case_insensitive {
                actual.len() >= suffix.len()
                    && actual
                        .get(actual.len() - suffix.len()..)
                        .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
            } else {
                actual.ends_with(suffix.as_str())
            }
        }
        AttrMatcher::Substring(sub) => {
            if sub.is_empty() {
                return false;
            }
            if case_insensitive {
                contains_ascii_case_insensitive(actual, sub)
            } else {
                actual.contains(sub.as_str())
            }
        }
        AttrMatcher::DashMatch(prefix) => {
            let matches_prefix = if case_insensitive {
                actual.len() >= prefix.len()
                    && actual
                        .get(..prefix.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            } else {
                actual.starts_with(prefix.as_str())
            };
            matches_prefix
                && (actual.len() == prefix.len()
                    || actual.as_bytes().get(prefix.len()) == Some(&b'-'))
        }
    }
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    if hb.len() < nb.len() {
        return false;
    }
    let first = nb[0].to_ascii_lowercase();
    if nb.len() == 1 {
        return hb.iter().any(|b| b.to_ascii_lowercase() == first);
    }
    // 使用 KMP 前缀函数按 ASCII 小写化字节线性匹配，避免最坏 O(N·M) 退化；
    // `to_ascii_lowercase` 仅映射 0x41..=0x5A，所有非 ASCII UTF-8 字节 (>= 0x80) 原样保留。
    let mut lps = vec![0usize; nb.len()];
    let mut len = 0usize;
    for i in 1..nb.len() {
        let cur = nb[i].to_ascii_lowercase();
        while len > 0 && nb[len].to_ascii_lowercase() != cur {
            len = lps[len - 1];
        }
        if nb[len].to_ascii_lowercase() == cur {
            len += 1;
            lps[i] = len;
        }
    }
    let mut matched = 0usize;
    for &b in hb {
        let cur = b.to_ascii_lowercase();
        while matched > 0 && nb[matched].to_ascii_lowercase() != cur {
            matched = lps[matched - 1];
        }
        if nb[matched].to_ascii_lowercase() == cur {
            matched += 1;
            if matched == nb.len() {
                return true;
            }
        }
    }
    false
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
    let Some(parent) = tn.parent else {
        return Some((1, 1));
    };
    Some((tn.child_index + 1, tree.children(parent).len()))
}

fn filtered_child_position(
    tree: &ElementTree,
    node_id: NodeId,
    filter: &[ComplexSelector],
    env: &Environment,
    budget: &mut MatchBudget,
) -> Option<(usize, usize)> {
    let self_matches = filter
        .iter()
        .any(|c| match_complex_in_tree(c, tree, node_id, env, false, budget));
    if budget.exhausted || !self_matches {
        return None;
    }
    let Some(parent) = tree.parent(node_id) else {
        return Some((1, 1));
    };
    let mut idx = 0usize;
    let mut total = 0usize;
    for &sib in tree.children(parent) {
        if !budget.take_step() {
            return None;
        }
        let matches = if sib == node_id {
            true
        } else {
            filter
                .iter()
                .any(|c| match_complex_in_tree(c, tree, sib, env, false, budget))
        };
        if budget.exhausted {
            return None;
        }
        if matches {
            total += 1;
            if sib == node_id {
                idx = total;
            }
        }
    }
    if budget.exhausted {
        return None;
    }
    (idx > 0).then_some((idx, total))
}

fn type_position(tree: &ElementTree, node_id: NodeId) -> Option<(usize, usize)> {
    tree.tree_index().type_position(node_id)
}

fn state_flag_for_pseudo(pc: &PseudoClass) -> Option<PseudoStateFlags> {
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
