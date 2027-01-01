//! CSS Selectors Level 4 选择器匹配引擎（含独立节点/整树一致性与防 DoS 步数/记忆化上界）。
//!
//! 条件规则（`@media` / `@container` / `@supports` / `@starting-style`）求值位于
//! [`super::matcher_conditions`] 并由此模块统一重导出。

use std::sync::OnceLock;

use zenui_css_ir::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, PseudoElement, SelectorList, SimpleSelector,
    TextDirection,
};

use super::capability::CapabilityMatrix;
use super::deps::{MatchDepRecorder, RuleRelationPlan};
use super::facts::{
    ElementTree, Environment, Facts, FactsInner, NodeFacts, NodeId, PseudoStateFlags,
    standalone_has_class,
};
use super::facts_index::{ClassIndex, single_node_contenteditable};
use super::matcher_attr::{
    MatchBudget, lang_matches_rfc4647, node_is_defined, node_is_hyperlink, node_is_read_write,
};
pub(crate) use super::matcher_attr::{
    attr_matches_node, element_matches_tag, match_local_compound, pseudo_state_flag,
};
pub(crate) use super::matcher_conditions::conditions_active_with_deps;
use super::matcher_tree::match_complex_in_tree;
use super::sheet::CascadeSpecificity;
use super::types::{CascadeDirection, CascadePseudoElement};

pub(super) struct MatchCtx<'a> {
    budget: MatchBudget,
    pub(super) plan: Option<&'a RuleRelationPlan>,
    recorder: Option<&'a mut MatchDepRecorder>,
    subject_node: Option<NodeId>,
    pub(super) in_structural: bool,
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
    pub(super) fn take_step(&mut self) -> bool {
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
    pub(super) const fn exhausted(&self) -> bool {
        self.budget.exhausted
    }

    #[inline]
    pub(super) fn record(&mut self, id: NodeId) {
        if self.subject_node != Some(id)
            && let Some(rec) = self.recorder.as_deref_mut()
        {
            rec.record(id);
        }
    }

    #[inline]
    pub(super) fn can_use_bitset(&self, node: NodeId) -> bool {
        self.plan.is_some() && !self.in_structural && self.subject_node == Some(node)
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

fn match_compound_standalone(
    root: &CompoundSelector,
    node: &NodeFacts,
    class_index: &OnceLock<Option<ClassIndex>>,
    env: &Environment,
    budget: &mut MatchBudget,
) -> bool {
    enum Frame<'a> {
        And(&'a CompoundSelector, usize),
        Or {
            list: &'a [ComplexSelector],
            idx: usize,
            negate: bool,
        },
    }
    if !budget.take_step() || !element_matches_tag(root.element.as_ref(), &node.tag) {
        return false;
    }
    let mut stack = vec![Frame::And(root, 0)];
    let mut last = true;
    while let Some(top) = stack.last_mut() {
        match top {
            Frame::And(comp, idx) => {
                if !last || budget.exhausted {
                    last = false;
                    stack.pop();
                    continue;
                }
                let mut pushed = false;
                let mut failed = false;
                while *idx < comp.simples.len() {
                    if !budget.take_step() {
                        failed = true;
                        break;
                    }
                    let simple = &comp.simples[*idx];
                    *idx += 1;
                    match simple {
                        SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                            stack.push(Frame::Or {
                                list,
                                idx: 0,
                                negate: true,
                            });
                            last = false;
                            pushed = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list) | PseudoClass::Where(list),
                        ) => {
                            stack.push(Frame::Or {
                                list,
                                idx: 0,
                                negate: false,
                            });
                            last = false;
                            pushed = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::NthChildOf(ab, filter)
                            | PseudoClass::NthLastChildOf(ab, filter),
                        ) => {
                            if !ab.matches(1) {
                                failed = true;
                                break;
                            }
                            stack.push(Frame::Or {
                                list: filter,
                                idx: 0,
                                negate: false,
                            });
                            last = false;
                            pushed = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner),
                        ) => {
                            if !node.states.contains(PseudoStateFlags::HOST)
                                || !budget.take_step()
                                || !element_matches_tag(inner.element.as_ref(), &node.tag)
                            {
                                failed = true;
                                break;
                            }
                            stack.push(Frame::And(inner, 0));
                            last = true;
                            pushed = true;
                            break;
                        }
                        leaf => {
                            if !match_simple_standalone_leaf(leaf, node, class_index, env) {
                                failed = true;
                                break;
                            }
                        }
                    }
                }
                if !pushed {
                    last = !failed && !budget.exhausted;
                    stack.pop();
                }
            }
            Frame::Or { list, idx, negate } => {
                let negate = *negate;
                if budget.exhausted {
                    last = false;
                    stack.pop();
                    continue;
                }
                if last {
                    last = !negate;
                    stack.pop();
                    continue;
                }
                let mut next_head = None;
                while *idx < list.len() {
                    let branch = &list[*idx];
                    *idx += 1;
                    if branch.tail.is_empty()
                        && branch.head.pseudo_element.is_none()
                        && budget.take_step()
                        && element_matches_tag(branch.head.element.as_ref(), &node.tag)
                    {
                        next_head = Some(&branch.head);
                        break;
                    }
                }
                if let Some(head) = next_head {
                    stack.push(Frame::And(head, 0));
                    last = true;
                } else {
                    last = !budget.exhausted && negate;
                    stack.pop();
                }
            }
        }
    }
    last && !budget.exhausted
}

fn match_simple_standalone_leaf(
    simple: &SimpleSelector,
    node: &NodeFacts,
    class_index: &OnceLock<Option<ClassIndex>>,
    env: &Environment,
) -> bool {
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
            PseudoClass::Scope => true,
            PseudoClass::Lang(ranges) => resolve_single_node_lang(node)
                .is_some_and(|lang| ranges.iter().any(|r| lang_matches_rfc4647(lang, r))),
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

pub(super) fn record_ancestors(tree: &ElementTree, node_id: NodeId, ctx: &mut MatchCtx<'_>) {
    if ctx.recorder.is_none() {
        return;
    }
    let mut ancestor = tree.parent(node_id);
    while let Some(a) = ancestor {
        ctx.record(a);
        ancestor = tree.parent(a);
    }
}

pub(super) fn ancestor_chain_has_scope(tree: &ElementTree, node_id: NodeId) -> bool {
    tree.tree_index().has_scope_chain(node_id)
}

fn node_lang_attr(node: &NodeFacts) -> Option<&str> {
    node.raw_attr("lang")
}

fn resolve_single_node_lang(node: &NodeFacts) -> Option<&str> {
    node_lang_attr(node).filter(|s| !s.is_empty())
}

pub(super) fn resolve_node_lang(tree: &ElementTree, node_id: NodeId) -> Option<&str> {
    let lang_node = tree.tree_index().resolved_lang_node(node_id)?;
    tree.node(lang_node).and_then(node_lang_attr)
}

/// 从节点事实（`NodeFacts.direction` 或 HTML `dir` 属性）读取书写方向提示；
/// 当 `walk_ancestors` 为 `true` 时，对树内节点沿祖先链向上查找（与 `:dir()` 语义一致）。
#[cfg(feature = "runtime-css")]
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

pub(super) fn dir_matches(expected: TextDirection, actual: CascadeDirection) -> bool {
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

pub(super) fn resolve_node_direction(
    tree: &ElementTree,
    node_id: NodeId,
    default_dir: CascadeDirection,
) -> CascadeDirection {
    tree.tree_index()
        .resolved_dir(node_id)
        .unwrap_or(default_dir)
}

pub(super) fn child_index_1based(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
    child_position(tree, node_id).map(|(idx, _)| idx)
}

pub(super) fn child_position(tree: &ElementTree, node_id: NodeId) -> Option<(usize, usize)> {
    let tn = tree.tree_node(node_id)?;
    if let Some(logical) = tn.logical_position {
        return Some((logical.index_1based, logical.total));
    }
    if tn.parent.is_none() {
        return (!tree.is_detached_subtree()).then_some((1, 1));
    }
    tree.tree_index().author_child_position(node_id)
}

/// 返回节点自起端起的 1-based 同标签顺位；存在逻辑位置覆盖时绝不回退物理挂载窗口序号。
pub(super) fn type_index_from_start(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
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
pub(super) fn type_index_from_end(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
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
