//! 整树 CSS 选择器 100% 迭代匹配机（零 Rust 调用栈递归）。
//!
//! 统一在单个堆上 [`TreeFrame`] 状态机中求值 `ComplexSelector`、多组合符回溯链、
//! `CompoundSelector`、`:is()`/`:where()`/`:not()`、`:host()`/`:host-context()`、
//! `:nth-child(... of ...)`/`:nth-last-child(... of ...)` 与 `:has(...)` 前向/锚定链，
//! 确保深层 `FULL_CASCADE` 脱糖选择器（最高 1,024 层）在任意节点数（含单节点树）下均以
//! O(1) 调用栈深度执行并严格遵守 [`MatchBudget`] fail-closed 与 [`MatchDepRecorder`] 契约。

use std::collections::HashSet;

use zenui_css_value_parse::selector::{
    AnPlusB, Combinator, ComplexSelector, CompoundSelector, PseudoClass, RelativeSelector,
    SimpleSelector,
};

use super::capability::CapabilityMatrix;
use super::deps::RelationAxis;
use super::facts::{ElementTree, Environment, NodeId, PseudoStateFlags};
use super::matcher::{
    MatchCtx, ancestor_chain_has_scope, child_index_1based, child_position, dir_matches,
    record_ancestors, resolve_node_direction, resolve_node_lang, type_index_from_end,
    type_index_from_start,
};
use super::matcher_attr::{
    attr_matches_node, element_matches_tag, lang_matches_rfc4647, node_is_defined,
    node_is_hyperlink, node_is_read_write, pseudo_state_flag,
};

enum EnterResult {
    Done(bool),
    Pushed(bool),
}

enum ChainCursor {
    Single(Option<NodeId>),
    Ancestors {
        next: Option<NodeId>,
        stop_at: Option<NodeId>,
    },
    PrevSiblings {
        next: Option<NodeId>,
    },
}

struct ChainLevel {
    tail_idx: usize,
    right_node: NodeId,
    cursor: ChainCursor,
    current_cand: Option<NodeId>,
}

enum ChainStep<'a> {
    Done(bool),
    CheckCompound(&'a CompoundSelector, NodeId),
}

enum NthOfPhase {
    CheckSelf,
    ScanSiblings {
        parent: NodeId,
        sib_idx: usize,
        idx: usize,
        total: usize,
        waiting_sib: bool,
    },
}

enum HasDescStage {
    Idle,
    WaitingSubject(NodeId),
    WaitingChainChild,
}

enum HasHeadCursor {
    Children { parent: NodeId, idx: usize },
    Single(Option<NodeId>),
    NextSiblings { next: Option<NodeId> },
}

struct FwdLevel {
    tail_idx: usize,
    candidates: Vec<NodeId>,
    cand_idx: usize,
}

enum HasFwdState {
    NextHead,
    WaitingHead(NodeId),
    Advancing {
        visited: HashSet<(usize, NodeId)>,
        levels: Vec<FwdLevel>,
        waiting_cand: Option<NodeId>,
    },
}

enum TreeFrame<'a> {
    RestoreStructural {
        prev: bool,
    },
    ComplexAfterSubject {
        sel: &'a ComplexSelector,
        node: NodeId,
    },
    CombinatorChain {
        sel: &'a ComplexSelector,
        failed: HashSet<(usize, NodeId)>,
        levels: Vec<ChainLevel>,
        waiting_child: bool,
    },
    CompoundAnd {
        comp: &'a CompoundSelector,
        node: NodeId,
        idx: usize,
    },
    SelectorListOr {
        list: &'a [ComplexSelector],
        node: NodeId,
        idx: usize,
        negate: bool,
    },
    HostContextLoop {
        inner: &'a CompoundSelector,
        next_ancestor: Option<NodeId>,
        started: bool,
    },
    NthOfFilter {
        ab: AnPlusB,
        is_last: bool,
        filter: &'a [ComplexSelector],
        node: NodeId,
        phase: NthOfPhase,
    },
    HasList {
        rels: &'a [RelativeSelector],
        anchor: NodeId,
        idx: usize,
    },
    HasDescendantLoop {
        sel: &'a ComplexSelector,
        anchor: NodeId,
        descendants: Vec<NodeId>,
        idx: usize,
        failed: HashSet<(usize, NodeId)>,
        levels: Vec<ChainLevel>,
        stage: HasDescStage,
    },
    HasForwardLoop {
        sel: &'a ComplexSelector,
        head_cursor: HasHeadCursor,
        state: HasFwdState,
    },
}

impl ChainLevel {
    fn next_candidate(&mut self, tree: &ElementTree, ctx: &mut MatchCtx<'_>) -> Option<NodeId> {
        match &mut self.cursor {
            ChainCursor::Single(slot) => slot.take(),
            ChainCursor::Ancestors { next, stop_at } => {
                let cur = (*next)?;
                if *stop_at == Some(cur) || !ctx.take_step() {
                    *next = None;
                    return None;
                }
                *next = tree.parent(cur);
                Some(cur)
            }
            ChainCursor::PrevSiblings { next } => {
                let cur = (*next)?;
                if !ctx.take_step() {
                    *next = None;
                    return None;
                }
                *next = tree.tree_node(cur).and_then(|n| n.prev_sibling);
                Some(cur)
            }
        }
    }
}

impl HasHeadCursor {
    fn next_head(&mut self, tree: &ElementTree, ctx: &mut MatchCtx<'_>) -> Option<NodeId> {
        match self {
            Self::Children { parent, idx } => {
                let children = tree.children(*parent);
                while *idx < children.len() {
                    let child = children[*idx];
                    *idx += 1;
                    if tree.is_synthetic_spacer(child) {
                        continue;
                    }
                    if !ctx.take_step() {
                        *idx = children.len();
                        return None;
                    }
                    return Some(child);
                }
                None
            }
            Self::Single(slot) => slot.take(),
            Self::NextSiblings { next } => {
                let cur = (*next)?;
                if !ctx.take_step() {
                    *next = None;
                    return None;
                }
                *next = tree.tree_node(cur).and_then(|n| n.next_sibling);
                Some(cur)
            }
        }
    }
}

fn init_chain_level(
    sel: &ComplexSelector,
    tail_idx: usize,
    anchor: Option<(Combinator, NodeId)>,
    tree: &ElementTree,
    right_node: NodeId,
    ctx: &mut MatchCtx<'_>,
    failed: &HashSet<(usize, NodeId)>,
) -> Option<ChainLevel> {
    if !ctx.take_step() || failed.contains(&(tail_idx, right_node)) {
        return None;
    }
    let combinator = sel.tail[tail_idx].0;
    let left_compound = if tail_idx == 0 {
        &sel.head
    } else {
        &sel.tail[tail_idx - 1].1
    };
    if anchor.is_none() && left_compound.pseudo_element.is_some() {
        return None;
    }
    let cursor = match combinator {
        Combinator::Child => ChainCursor::Single(tree.parent(right_node)),
        Combinator::Descendant => ChainCursor::Ancestors {
            next: tree.parent(right_node),
            stop_at: anchor.map(|(_, a)| a),
        },
        Combinator::NextSibling => {
            ChainCursor::Single(tree.tree_node(right_node).and_then(|n| n.prev_sibling))
        }
        Combinator::SubsequentSibling => ChainCursor::PrevSiblings {
            next: tree.tree_node(right_node).and_then(|n| n.prev_sibling),
        },
    };
    Some(ChainLevel {
        tail_idx,
        right_node,
        cursor,
        current_cand: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn step_combinator_chain<'a>(
    sel: &'a ComplexSelector,
    anchor: Option<(Combinator, NodeId)>,
    failed: &mut HashSet<(usize, NodeId)>,
    levels: &mut Vec<ChainLevel>,
    waiting_child: &mut bool,
    last: bool,
    tree: &ElementTree,
    ctx: &mut MatchCtx<'_>,
) -> ChainStep<'a> {
    if *waiting_child {
        *waiting_child = false;
        if last
            && !ctx.exhausted()
            && let Some(level) = levels.last()
            && let Some(cand) = level.current_cand
        {
            if level.tail_idx == 0 {
                let ok = match anchor {
                    None => true,
                    Some((leading, anchor_id)) => {
                        is_related_to_anchor(leading, anchor_id, tree, cand, ctx)
                    }
                };
                if ok {
                    return ChainStep::Done(true);
                }
            } else if let Some(next_level) =
                init_chain_level(sel, level.tail_idx - 1, anchor, tree, cand, ctx, failed)
            {
                levels.push(next_level);
            }
        }
    }

    loop {
        if ctx.exhausted() {
            return ChainStep::Done(false);
        }
        let Some(level) = levels.last_mut() else {
            return ChainStep::Done(false);
        };
        let Some(cand) = level.next_candidate(tree, ctx) else {
            let done_level = levels.pop().expect("levels is non-empty");
            failed.insert((done_level.tail_idx, done_level.right_node));
            continue;
        };
        level.current_cand = Some(cand);
        let left_compound = if level.tail_idx == 0 {
            &sel.head
        } else {
            &sel.tail[level.tail_idx - 1].1
        };
        *waiting_child = true;
        return ChainStep::CheckCompound(left_compound, cand);
    }
}

fn enter_compound<'a>(
    stack: &mut Vec<TreeFrame<'a>>,
    comp: &'a CompoundSelector,
    tree: &ElementTree,
    node: NodeId,
    ctx: &mut MatchCtx<'_>,
) -> EnterResult {
    let Some(t_node) = tree.tree_node(node) else {
        return EnterResult::Done(false);
    };
    if !ctx.take_step() {
        return EnterResult::Done(false);
    }
    ctx.record(node);
    if !element_matches_tag(comp.element.as_ref(), &t_node.facts.tag) {
        return EnterResult::Done(false);
    }
    if comp.simples.is_empty() {
        return EnterResult::Done(true);
    }
    stack.push(TreeFrame::CompoundAnd { comp, node, idx: 0 });
    EnterResult::Pushed(true)
}

fn enter_complex<'a>(
    stack: &mut Vec<TreeFrame<'a>>,
    sel: &'a ComplexSelector,
    tree: &ElementTree,
    node: NodeId,
    allow_subject_pseudo_element: bool,
    ctx: &mut MatchCtx<'_>,
) -> EnterResult {
    if !ctx.take_step() {
        return EnterResult::Done(false);
    }
    if sel.tail.is_empty() {
        if !allow_subject_pseudo_element && sel.head.pseudo_element.is_some() {
            return EnterResult::Done(false);
        }
        return enter_compound(stack, &sel.head, tree, node, ctx);
    }
    let last_idx = sel.tail.len() - 1;
    let (_, last_compound) = &sel.tail[last_idx];
    if !allow_subject_pseudo_element && last_compound.pseudo_element.is_some() {
        return EnterResult::Done(false);
    }
    stack.push(TreeFrame::ComplexAfterSubject { sel, node });
    match enter_compound(stack, last_compound, tree, node, ctx) {
        EnterResult::Pushed(init_last) | EnterResult::Done(init_last) => {
            EnterResult::Pushed(init_last)
        }
    }
}

pub(super) fn match_complex_in_tree(
    root: &ComplexSelector,
    tree: &ElementTree,
    node: NodeId,
    env: &Environment,
    allow_subject_pseudo_element: bool,
    ctx: &mut MatchCtx<'_>,
) -> bool {
    let mut stack: Vec<TreeFrame<'_>> = Vec::new();
    let mut last = match enter_complex(
        &mut stack,
        root,
        tree,
        node,
        allow_subject_pseudo_element,
        ctx,
    ) {
        EnterResult::Done(res) => return res && !ctx.exhausted(),
        EnterResult::Pushed(init_last) => init_last,
    };

    while let Some(frame) = stack.pop() {
        match frame {
            TreeFrame::RestoreStructural { prev } => {
                ctx.in_structural = prev;
            }
            TreeFrame::ComplexAfterSubject { sel, node } => {
                if !last || ctx.exhausted() {
                    last = false;
                    continue;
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
                        last = matched;
                        continue;
                    }
                }
                let prev = ctx.in_structural;
                ctx.in_structural = true;
                stack.push(TreeFrame::RestoreStructural { prev });
                let failed = HashSet::new();
                if let Some(level) =
                    init_chain_level(sel, sel.tail.len() - 1, None, tree, node, ctx, &failed)
                {
                    stack.push(TreeFrame::CombinatorChain {
                        sel,
                        failed,
                        levels: vec![level],
                        waiting_child: false,
                    });
                }
                last = false;
            }
            TreeFrame::CombinatorChain {
                sel,
                mut failed,
                mut levels,
                mut waiting_child,
            } => {
                match step_combinator_chain(
                    sel,
                    None,
                    &mut failed,
                    &mut levels,
                    &mut waiting_child,
                    last,
                    tree,
                    ctx,
                ) {
                    ChainStep::Done(res) => last = res,
                    ChainStep::CheckCompound(comp, cand) => {
                        stack.push(TreeFrame::CombinatorChain {
                            sel,
                            failed,
                            levels,
                            waiting_child,
                        });
                        last = match enter_compound(&mut stack, comp, tree, cand, ctx) {
                            EnterResult::Pushed(v) | EnterResult::Done(v) => v,
                        };
                    }
                }
            }
            TreeFrame::CompoundAnd {
                comp,
                node,
                mut idx,
            } => {
                if !last || ctx.exhausted() {
                    last = false;
                    continue;
                }
                let mut paused = false;
                let mut failed = false;
                while idx < comp.simples.len() {
                    let simple = &comp.simples[idx];
                    idx += 1;
                    match simple {
                        SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                            if !ctx.take_step() {
                                failed = true;
                                break;
                            }
                            stack.push(TreeFrame::CompoundAnd { comp, node, idx });
                            stack.push(TreeFrame::SelectorListOr {
                                list,
                                node,
                                idx: 0,
                                negate: true,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list) | PseudoClass::Where(list),
                        ) => {
                            if !ctx.take_step() {
                                failed = true;
                                break;
                            }
                            stack.push(TreeFrame::CompoundAnd { comp, node, idx });
                            stack.push(TreeFrame::SelectorListOr {
                                list,
                                node,
                                idx: 0,
                                negate: false,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            if !ctx.take_step()
                                || !tree.tree_node(node).is_some_and(|t| {
                                    t.facts.states.contains(PseudoStateFlags::HOST)
                                })
                            {
                                failed = true;
                                break;
                            }
                            stack.push(TreeFrame::CompoundAnd { comp, node, idx });
                            match enter_compound(&mut stack, inner, tree, node, ctx) {
                                EnterResult::Pushed(init_last) => {
                                    last = init_last;
                                    paused = true;
                                    break;
                                }
                                EnterResult::Done(true) => {
                                    let _ = stack.pop();
                                }
                                EnterResult::Done(false) => {
                                    let _ = stack.pop();
                                    failed = true;
                                    break;
                                }
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostContext(inner)) => {
                            if !ctx.take_step()
                                || !tree.tree_node(node).is_some_and(|t| {
                                    t.facts.states.contains(PseudoStateFlags::HOST)
                                })
                            {
                                failed = true;
                                break;
                            }
                            stack.push(TreeFrame::CompoundAnd { comp, node, idx });
                            let prev = ctx.in_structural;
                            ctx.in_structural = true;
                            stack.push(TreeFrame::RestoreStructural { prev });
                            stack.push(TreeFrame::HostContextLoop {
                                inner,
                                next_ancestor: Some(node),
                                started: false,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::NthChildOf(ab, filter)
                            | PseudoClass::NthLastChildOf(ab, filter),
                        ) => {
                            if !ctx.take_step() {
                                failed = true;
                                break;
                            }
                            let is_last = matches!(
                                simple,
                                SimpleSelector::PseudoClass(PseudoClass::NthLastChildOf(..))
                            );
                            stack.push(TreeFrame::CompoundAnd { comp, node, idx });
                            let prev = ctx.in_structural;
                            ctx.in_structural = true;
                            stack.push(TreeFrame::RestoreStructural { prev });
                            stack.push(TreeFrame::NthOfFilter {
                                ab: *ab,
                                is_last,
                                filter,
                                node,
                                phase: NthOfPhase::CheckSelf,
                            });
                            stack.push(TreeFrame::SelectorListOr {
                                list: filter,
                                node,
                                idx: 0,
                                negate: false,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                            if !ctx.take_step() || rels.is_empty() {
                                failed = true;
                                break;
                            }
                            stack.push(TreeFrame::CompoundAnd { comp, node, idx });
                            stack.push(TreeFrame::HasList {
                                rels,
                                anchor: node,
                                idx: 0,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                        leaf => {
                            if !match_simple_in_tree_leaf(leaf, tree, node, env, ctx) {
                                failed = true;
                                break;
                            }
                        }
                    }
                }
                if !paused {
                    last = !failed && !ctx.exhausted();
                }
            }
            TreeFrame::SelectorListOr {
                list,
                node,
                mut idx,
                negate,
            } => {
                // 步数预算耗尽时必须 fail-closed，绝不因 `:not()` 取反翻转为假阳性命中。
                if ctx.exhausted() {
                    last = false;
                    continue;
                }
                if last {
                    last = !negate;
                    continue;
                }
                let mut paused = false;
                while idx < list.len() {
                    let branch = &list[idx];
                    idx += 1;
                    stack.push(TreeFrame::SelectorListOr {
                        list,
                        node,
                        idx,
                        negate,
                    });
                    match enter_complex(&mut stack, branch, tree, node, false, ctx) {
                        EnterResult::Pushed(init_last) => {
                            last = init_last;
                            paused = true;
                            break;
                        }
                        EnterResult::Done(true) => {
                            let _ = stack.pop();
                            last = !ctx.exhausted() && !negate;
                            paused = true;
                            break;
                        }
                        EnterResult::Done(false) => {
                            let _ = stack.pop();
                            if ctx.exhausted() {
                                last = false;
                                paused = true;
                                break;
                            }
                        }
                    }
                }
                if !paused {
                    last = !ctx.exhausted() && negate;
                }
            }
            TreeFrame::HostContextLoop {
                inner,
                mut next_ancestor,
                mut started,
            } => {
                if ctx.exhausted() {
                    last = false;
                    continue;
                }
                if started && last {
                    last = true;
                    continue;
                }
                let mut paused = false;
                while let Some(cur) = next_ancestor {
                    next_ancestor = tree.parent(cur);
                    if !ctx.take_step() {
                        last = false;
                        paused = true;
                        break;
                    }
                    started = true;
                    stack.push(TreeFrame::HostContextLoop {
                        inner,
                        next_ancestor,
                        started,
                    });
                    match enter_compound(&mut stack, inner, tree, cur, ctx) {
                        EnterResult::Pushed(init_last) => {
                            last = init_last;
                            paused = true;
                            break;
                        }
                        EnterResult::Done(true) => {
                            let _ = stack.pop();
                            last = !ctx.exhausted();
                            paused = true;
                            break;
                        }
                        EnterResult::Done(false) => {
                            let _ = stack.pop();
                            if ctx.exhausted() {
                                last = false;
                                paused = true;
                                break;
                            }
                        }
                    }
                }
                if !paused {
                    last = false;
                }
            }
            TreeFrame::NthOfFilter {
                ab,
                is_last,
                filter,
                node,
                phase,
            } => match phase {
                NthOfPhase::CheckSelf => {
                    if ctx.exhausted() || !last {
                        last = false;
                        continue;
                    }
                    if let Some(parent) = tree.parent(node) {
                        stack.push(TreeFrame::NthOfFilter {
                            ab,
                            is_last,
                            filter,
                            node,
                            phase: NthOfPhase::ScanSiblings {
                                parent,
                                sib_idx: 0,
                                idx: 0,
                                total: 0,
                                waiting_sib: false,
                            },
                        });
                        last = false;
                    } else {
                        last = !tree.is_detached_subtree() && ab.matches(1);
                    }
                }
                NthOfPhase::ScanSiblings {
                    parent,
                    mut sib_idx,
                    mut idx,
                    mut total,
                    waiting_sib,
                } => {
                    if ctx.exhausted() {
                        last = false;
                        continue;
                    }
                    if waiting_sib && last {
                        total += 1;
                    }
                    let children = tree.children(parent);
                    let mut paused = false;
                    while sib_idx < children.len() {
                        let sib = children[sib_idx];
                        sib_idx += 1;
                        if tree.is_synthetic_spacer(sib) {
                            continue;
                        }
                        if !ctx.take_step() {
                            last = false;
                            paused = true;
                            break;
                        }
                        if sib == node {
                            total += 1;
                            idx = total;
                            continue;
                        }
                        stack.push(TreeFrame::NthOfFilter {
                            ab,
                            is_last,
                            filter,
                            node,
                            phase: NthOfPhase::ScanSiblings {
                                parent,
                                sib_idx,
                                idx,
                                total,
                                waiting_sib: true,
                            },
                        });
                        stack.push(TreeFrame::SelectorListOr {
                            list: filter,
                            node: sib,
                            idx: 0,
                            negate: false,
                        });
                        last = false;
                        paused = true;
                        break;
                    }
                    if !paused {
                        if ctx.exhausted() || idx == 0 {
                            last = false;
                        } else {
                            let pos = if is_last { total - idx + 1 } else { idx };
                            last = ab.matches(pos);
                        }
                    }
                }
            },
            TreeFrame::HasList {
                rels,
                anchor,
                mut idx,
            } => {
                if ctx.exhausted() {
                    last = false;
                    continue;
                }
                if last {
                    last = true;
                    continue;
                }
                let mut paused = false;
                while idx < rels.len() {
                    let rel = &rels[idx];
                    idx += 1;
                    if ctx.can_use_bitset(anchor)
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
                        if let Some(matched) = rf.matches_axis(&tree.nodes, anchor, axis, cid) {
                            if matched {
                                last = true;
                                paused = true;
                                break;
                            }
                            continue;
                        }
                    }
                    let leading = rel.leading.unwrap_or(Combinator::Descendant);
                    match leading {
                        Combinator::Descendant => {
                            let prev = ctx.in_structural;
                            ctx.in_structural = true;
                            let mut descendants = Vec::new();
                            collect_descendants_iterative(tree, anchor, ctx, &mut descendants);
                            if ctx.exhausted() {
                                ctx.in_structural = prev;
                                last = false;
                                paused = true;
                                break;
                            }
                            if descendants.is_empty() {
                                ctx.in_structural = prev;
                                continue;
                            }
                            stack.push(TreeFrame::HasList { rels, anchor, idx });
                            stack.push(TreeFrame::RestoreStructural { prev });
                            stack.push(TreeFrame::HasDescendantLoop {
                                sel: &rel.selector,
                                anchor,
                                descendants,
                                idx: 0,
                                failed: HashSet::new(),
                                levels: Vec::new(),
                                stage: HasDescStage::Idle,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                        Combinator::Child
                        | Combinator::NextSibling
                        | Combinator::SubsequentSibling => {
                            let head_cursor = match leading {
                                Combinator::Child => HasHeadCursor::Children {
                                    parent: anchor,
                                    idx: 0,
                                },
                                Combinator::NextSibling => HasHeadCursor::Single(
                                    tree.tree_node(anchor).and_then(|n| n.next_sibling),
                                ),
                                Combinator::SubsequentSibling => HasHeadCursor::NextSiblings {
                                    next: tree.tree_node(anchor).and_then(|n| n.next_sibling),
                                },
                                Combinator::Descendant => unreachable!(),
                            };
                            stack.push(TreeFrame::HasList { rels, anchor, idx });
                            let prev = ctx.in_structural;
                            ctx.in_structural = true;
                            stack.push(TreeFrame::RestoreStructural { prev });
                            stack.push(TreeFrame::HasForwardLoop {
                                sel: &rel.selector,
                                head_cursor,
                                state: HasFwdState::NextHead,
                            });
                            last = false;
                            paused = true;
                            break;
                        }
                    }
                }
                if !paused {
                    last = false;
                }
            }
            TreeFrame::HasDescendantLoop {
                sel,
                anchor,
                descendants,
                mut idx,
                mut failed,
                mut levels,
                mut stage,
            } => loop {
                if ctx.exhausted() {
                    last = false;
                    break;
                }
                match stage {
                    HasDescStage::Idle => {
                        if idx >= descendants.len() {
                            last = false;
                            break;
                        }
                        let desc = descendants[idx];
                        idx += 1;
                        if !ctx.take_step() {
                            last = false;
                            break;
                        }
                        stack.push(TreeFrame::HasDescendantLoop {
                            sel,
                            anchor,
                            descendants,
                            idx,
                            failed,
                            levels,
                            stage: HasDescStage::WaitingSubject(desc),
                        });
                        last = match enter_compound(&mut stack, sel.subject(), tree, desc, ctx) {
                            EnterResult::Pushed(v) | EnterResult::Done(v) => v,
                        };
                        break;
                    }
                    HasDescStage::WaitingSubject(desc) => {
                        if !last {
                            stage = HasDescStage::Idle;
                            continue;
                        }
                        if sel.tail.is_empty() {
                            if is_related_to_anchor(Combinator::Descendant, anchor, tree, desc, ctx)
                            {
                                last = true;
                                break;
                            }
                            stage = HasDescStage::Idle;
                            continue;
                        }
                        levels.clear();
                        let Some(level) = init_chain_level(
                            sel,
                            sel.tail.len() - 1,
                            Some((Combinator::Descendant, anchor)),
                            tree,
                            desc,
                            ctx,
                            &failed,
                        ) else {
                            stage = HasDescStage::Idle;
                            continue;
                        };
                        levels.push(level);
                        let mut waiting_child = false;
                        match step_combinator_chain(
                            sel,
                            Some((Combinator::Descendant, anchor)),
                            &mut failed,
                            &mut levels,
                            &mut waiting_child,
                            false,
                            tree,
                            ctx,
                        ) {
                            ChainStep::Done(true) => {
                                last = true;
                                break;
                            }
                            ChainStep::Done(false) => {
                                stage = HasDescStage::Idle;
                                continue;
                            }
                            ChainStep::CheckCompound(comp, cand) => {
                                stack.push(TreeFrame::HasDescendantLoop {
                                    sel,
                                    anchor,
                                    descendants,
                                    idx,
                                    failed,
                                    levels,
                                    stage: HasDescStage::WaitingChainChild,
                                });
                                last = match enter_compound(&mut stack, comp, tree, cand, ctx) {
                                    EnterResult::Pushed(v) | EnterResult::Done(v) => v,
                                };
                                break;
                            }
                        }
                    }
                    HasDescStage::WaitingChainChild => {
                        let mut waiting_child = true;
                        match step_combinator_chain(
                            sel,
                            Some((Combinator::Descendant, anchor)),
                            &mut failed,
                            &mut levels,
                            &mut waiting_child,
                            last,
                            tree,
                            ctx,
                        ) {
                            ChainStep::Done(true) => {
                                last = true;
                                break;
                            }
                            ChainStep::Done(false) => {
                                stage = HasDescStage::Idle;
                                continue;
                            }
                            ChainStep::CheckCompound(comp, cand) => {
                                stack.push(TreeFrame::HasDescendantLoop {
                                    sel,
                                    anchor,
                                    descendants,
                                    idx,
                                    failed,
                                    levels,
                                    stage: HasDescStage::WaitingChainChild,
                                });
                                last = match enter_compound(&mut stack, comp, tree, cand, ctx) {
                                    EnterResult::Pushed(v) | EnterResult::Done(v) => v,
                                };
                                break;
                            }
                        }
                    }
                }
            },
            TreeFrame::HasForwardLoop {
                sel,
                mut head_cursor,
                mut state,
            } => loop {
                if ctx.exhausted() {
                    last = false;
                    break;
                }
                match state {
                    HasFwdState::NextHead => {
                        let Some(head_cand) = head_cursor.next_head(tree, ctx) else {
                            last = false;
                            break;
                        };
                        if !ctx.take_step() {
                            last = false;
                            break;
                        }
                        stack.push(TreeFrame::HasForwardLoop {
                            sel,
                            head_cursor,
                            state: HasFwdState::WaitingHead(head_cand),
                        });
                        last = match enter_compound(&mut stack, &sel.head, tree, head_cand, ctx) {
                            EnterResult::Pushed(v) | EnterResult::Done(v) => v,
                        };
                        break;
                    }
                    HasFwdState::WaitingHead(head_cand) => {
                        if !last {
                            state = HasFwdState::NextHead;
                            continue;
                        }
                        if sel.tail.is_empty() {
                            last = true;
                            break;
                        }
                        let mut visited = HashSet::new();
                        let mut levels = Vec::new();
                        push_fwd_level(sel, 0, head_cand, tree, ctx, &mut visited, &mut levels);
                        state = HasFwdState::Advancing {
                            visited,
                            levels,
                            waiting_cand: None,
                        };
                    }
                    HasFwdState::Advancing {
                        mut visited,
                        mut levels,
                        mut waiting_cand,
                    } => {
                        if let Some(cand) = waiting_cand.take()
                            && last
                            && let Some(top) = levels.last()
                        {
                            let cur_tail = top.tail_idx;
                            if cur_tail + 1 == sel.tail.len() {
                                last = true;
                                break;
                            }
                            push_fwd_level(
                                sel,
                                cur_tail + 1,
                                cand,
                                tree,
                                ctx,
                                &mut visited,
                                &mut levels,
                            );
                        }
                        let mut next_check = None;
                        while let Some(top) = levels.last_mut() {
                            if top.cand_idx >= top.candidates.len() {
                                levels.pop();
                                continue;
                            }
                            let cand = top.candidates[top.cand_idx];
                            top.cand_idx += 1;
                            if !ctx.take_step() {
                                last = false;
                                break;
                            }
                            next_check = Some((&sel.tail[top.tail_idx].1, cand));
                            break;
                        }
                        if ctx.exhausted() {
                            last = false;
                            break;
                        }
                        if let Some((comp, cand)) = next_check {
                            stack.push(TreeFrame::HasForwardLoop {
                                sel,
                                head_cursor,
                                state: HasFwdState::Advancing {
                                    visited,
                                    levels,
                                    waiting_cand: Some(cand),
                                },
                            });
                            last = match enter_compound(&mut stack, comp, tree, cand, ctx) {
                                EnterResult::Pushed(v) | EnterResult::Done(v) => v,
                            };
                            break;
                        }
                        state = HasFwdState::NextHead;
                    }
                }
            },
        }
    }

    last && !ctx.exhausted()
}

fn match_simple_in_tree_leaf(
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
            PseudoClass::Empty => !tree.has_non_spacer_children(node_id) && !node.has_text_content,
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
            PseudoClass::NthLastChild(ab) => {
                ctx.take_step()
                    && child_position(tree, node_id)
                        .is_some_and(|(idx, total)| ab.matches(total - idx + 1))
            }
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

fn push_fwd_level(
    sel: &ComplexSelector,
    tail_idx: usize,
    current: NodeId,
    tree: &ElementTree,
    ctx: &mut MatchCtx<'_>,
    visited: &mut HashSet<(usize, NodeId)>,
    levels: &mut Vec<FwdLevel>,
) {
    if !ctx.take_step() || !visited.insert((tail_idx, current)) {
        return;
    }
    let comb = sel.tail[tail_idx].0;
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
    if !next_nodes.is_empty() {
        levels.push(FwdLevel {
            tail_idx,
            candidates: next_nodes,
            cand_idx: 0,
        });
    }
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
