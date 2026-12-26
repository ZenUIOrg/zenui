//! 规则后代传播判定与按分支剪枝（供 `ancestor_utilities` 在 `Resolve`、`RelationDeps`
//! 与 `matches_descendant_container_query` 之间共享单源边界）。
//!
//! 常规单分支与全同规则不产生任何额外堆分配（`CompiledRule::descendant_filter == None`）；
//! 仅当规则同时混合后代分支与非后代分支（包括顶层逗号列表及 lowered / `FULL_CASCADE` 内嵌
//! `:is(...)`/`:where(...)`/`:nth-child(... of ...)`）时，才在编译期一次性构造有界剪枝视图，
//! 并保留原始顶层分支的 W3C CSS Selectors 4 特异性。

use std::sync::Arc;

use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SimpleSelector,
};

use super::deps::RelationDeps;
use super::sheet::{CascadeSpecificity, CompiledRule};

/// 单条规则剪枝展开允许新增的额外扇出分支上限（防止恶意叠加多个混合 `:is(...)` 导致组合爆炸）。
///
/// 1:1 原位剪枝（输出不增加分支数）不消耗预算；仅当同一复合选择器含多个混合伪类或同一复杂选择器含多个
/// 独立后代触发点产生额外扇出分支时按整条规则共享扣减。预算耗尽时严格 fail-closed：仅保留已证必然命中
/// 严格后代的分支，绝不回退到未剪枝混合选择器。
const MAX_DESCENDANT_FILTER_EXTRA_BRANCHES: usize = 64;

/// 祖先工具类传播时使用的后代剪枝视图：仅保留作用于锚点严格后代的分支，
/// 并携带每条剪枝分支对应的原始顶层分支特异性（维持 `:is(...)` 最大参数特异性语义）。
#[derive(Clone, Debug)]
pub(crate) struct DescendantSelectorFilter {
    pub(crate) selector: SelectorList,
    pub(crate) original_specificities: Arc<[CascadeSpecificity]>,
}

/// 迭代判断复合选择器是否必然要求主体元素携带类名 `cls`（合取简单选择器，析取 `:is`/`:where` 内部分支）。
fn compound_requires_class(root: &CompoundSelector, cls: &str) -> bool {
    enum Step<'a> {
        Comp(&'a CompoundSelector),
        JoinOr(usize),
        JoinAnd(usize),
    }
    let mut stack = vec![Step::Comp(root)];
    let mut vals: Vec<bool> = Vec::new();
    while let Some(step) = stack.pop() {
        match step {
            Step::Comp(comp) => {
                let mut hit = false;
                let mut sub_count = 0usize;
                for s in &comp.simples {
                    match s {
                        SimpleSelector::Class(c) if c == cls => {
                            hit = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner)
                            | PseudoClass::Where(inner)
                            | PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) if !inner.is_empty() => {
                            sub_count += 1;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(_)) => {
                            sub_count += 1;
                        }
                        _ => {}
                    }
                }
                if hit {
                    vals.push(true);
                    continue;
                }
                if sub_count == 0 {
                    vals.push(false);
                    continue;
                }
                stack.push(Step::JoinOr(sub_count));
                for s in comp.simples.iter().rev() {
                    match s {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner)
                            | PseudoClass::Where(inner)
                            | PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) if !inner.is_empty() => {
                            stack.push(Step::JoinAnd(inner.len()));
                            for b in inner.iter().rev() {
                                stack.push(Step::Comp(b.subject()));
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            stack.push(Step::Comp(inner));
                        }
                        _ => {}
                    }
                }
            }
            Step::JoinOr(n) => {
                let start = vals.len() - n;
                let res = vals[start..].iter().any(|&v| v);
                vals.truncate(start);
                vals.push(res);
            }
            Step::JoinAnd(n) => {
                let start = vals.len() - n;
                let res = vals[start..].iter().all(|&v| v);
                vals.truncate(start);
                vals.push(res);
            }
        }
    }
    vals.pop().unwrap_or(false)
}

enum ReachRoot<'a> {
    Comp(&'a CompoundSelector),
    Complex(&'a ComplexSelector),
}

/// 单源迭代计算存在性（`universal = false`）或全称（`universal = true`）的 `(desc, anchor)` 可达性，
/// 杜绝深层 `FULL_CASCADE` 脱糖选择器在构表阶段触发调用栈溢出。
fn eval_reach_pair(root: ReachRoot<'_>, label: Option<&str>, universal: bool) -> (bool, bool) {
    enum Step<'a> {
        Comp(&'a CompoundSelector),
        Complex(&'a ComplexSelector),
        JoinComp { count: usize, init_anchor: bool },
        JoinBranches { count: usize },
        JoinComplex(&'a [(Combinator, CompoundSelector)]),
    }
    let mut stack = vec![match root {
        ReachRoot::Comp(c) => Step::Comp(c),
        ReachRoot::Complex(cx) => Step::Complex(cx),
    }];
    let mut vals: Vec<(bool, bool)> = Vec::new();

    while let Some(step) = stack.pop() {
        match step {
            Step::Comp(comp) => {
                let mut init_anchor = label.is_none();
                let mut sub_count = 0usize;
                for simple in &comp.simples {
                    match simple {
                        SimpleSelector::Class(c) if label.is_some_and(|lbl| c == lbl) => {
                            init_anchor = true;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner)
                            | PseudoClass::Where(inner)
                            | PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) => {
                            if !inner.is_empty() {
                                sub_count += 1;
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(_)) => {
                            sub_count += 1;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostContext(_))
                            if label.is_some() =>
                        {
                            sub_count += 1;
                        }
                        _ => {}
                    }
                }
                if sub_count == 0 {
                    vals.push((false, init_anchor));
                    continue;
                }
                stack.push(Step::JoinComp {
                    count: sub_count,
                    init_anchor,
                });
                for simple in comp.simples.iter().rev() {
                    match simple {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner)
                            | PseudoClass::Where(inner)
                            | PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) if !inner.is_empty() => {
                            stack.push(Step::JoinBranches { count: inner.len() });
                            for branch in inner.iter().rev() {
                                stack.push(Step::Complex(branch));
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            stack.push(Step::Comp(inner));
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostContext(inner))
                            if label.is_some() =>
                        {
                            stack.push(Step::Comp(inner));
                        }
                        _ => {}
                    }
                }
            }
            Step::Complex(complex) => {
                if complex.tail.is_empty() {
                    stack.push(Step::Comp(&complex.head));
                } else {
                    stack.push(Step::JoinComplex(&complex.tail));
                    for (_, next) in complex.tail.iter().rev() {
                        stack.push(Step::Comp(next));
                    }
                    stack.push(Step::Comp(&complex.head));
                }
            }
            Step::JoinComp { count, init_anchor } => {
                let start = vals.len() - count;
                let mut desc = false;
                let mut anchor = init_anchor;
                for &(d, a) in &vals[start..] {
                    desc |= d;
                    anchor |= a;
                }
                vals.truncate(start);
                vals.push((desc, anchor || desc));
            }
            Step::JoinBranches { count } => {
                let start = vals.len() - count;
                let (mut desc, mut anchor) = if universal {
                    (true, true)
                } else {
                    (false, false)
                };
                for &(d, a) in &vals[start..] {
                    if universal {
                        desc &= d;
                        anchor &= a;
                    } else {
                        desc |= d;
                        anchor |= a;
                    }
                }
                vals.truncate(start);
                vals.push((desc, anchor));
            }
            Step::JoinComplex(tail) => {
                let start = vals.len() - (tail.len() + 1);
                let (mut is_desc, mut is_anchor) = vals[start];
                for (i, (comb, _)) in tail.iter().enumerate() {
                    let (next_desc, next_anchor) = vals[start + 1 + i];
                    let propagated = match comb {
                        Combinator::Child | Combinator::Descendant => is_anchor,
                        Combinator::NextSibling | Combinator::SubsequentSibling => is_desc,
                    };
                    is_desc = propagated || next_desc;
                    is_anchor = is_desc || next_anchor;
                }
                vals.truncate(start);
                vals.push((is_desc, is_anchor));
            }
        }
    }
    vals.pop().unwrap_or((false, false))
}

/// 计算复合选择器对目标锚点（`label = Some(cls)` 为携带 `.cls` 的元素，`None` 为任意祖先）的
/// 存在性 `(may_desc, may_anchor)` 可达性。
fn compound_reach(comp: &CompoundSelector, label: Option<&str>) -> (bool, bool) {
    eval_reach_pair(ReachRoot::Comp(comp), label, false)
}

/// 沿复杂选择器组合符链传播存在性 `(may_desc, may_anchor)`。
fn complex_reach(complex: &ComplexSelector, label: Option<&str>) -> (bool, bool) {
    eval_reach_pair(ReachRoot::Complex(complex), label, false)
}

/// 计算复合选择器的全称 `(must_desc, must_anchor)` 保证性。
fn compound_always_reach(comp: &CompoundSelector, label: Option<&str>) -> (bool, bool) {
    eval_reach_pair(ReachRoot::Comp(comp), label, true)
}

/// 沿复杂选择器组合符链传播全称 `(must_desc, must_anchor)` 保证性。
fn complex_always_reach(complex: &ComplexSelector, label: Option<&str>) -> (bool, bool) {
    eval_reach_pair(ReachRoot::Complex(complex), label, true)
}

/// 单条复杂选择器是否作用于锚点的严格后代（而非仅作用于携带该类名的自身）。
fn complex_targets_descendants(complex: &ComplexSelector, label: Option<&str>) -> bool {
    !label.is_some_and(|lbl| compound_requires_class(complex.subject(), lbl))
        && complex_reach(complex, label).0
}

/// 判断选择器列表是否包含将样式作用于后代/子元素（而非仅作用于携带该类名的自身）的规则。
#[cfg(test)]
pub(crate) fn selector_list_targets_descendants(list: &SelectorList, label: Option<&str>) -> bool {
    list.selectors
        .iter()
        .any(|complex| complex_targets_descendants(complex, label))
}

fn satisfies(pair: (bool, bool), need_desc: bool, need_anchor: bool) -> bool {
    (!need_desc || pair.0) && (!need_anchor || pair.1)
}

/// 若 `out` 已有输出项，预留 1 份额外扇出配额；预算耗尽返回 `None`。
///
/// 先预留再展开可避免父子两层对同一扇出分支重复扣费，也避免 `extra_budget == 1` 时子层构造后被父层丢弃。
/// 若展开未产出任何分支，调用方负责归还预留的 1 份配额。
fn reserve_fanout_slot<T>(out: &[T], extra_budget: &mut usize) -> Option<bool> {
    if out.is_empty() {
        return Some(false);
    }
    if *extra_budget == 0 {
        return None;
    }
    *extra_budget -= 1;
    Some(true)
}

fn replace_compound_at(
    complex: &ComplexSelector,
    pos: usize,
    replacement: CompoundSelector,
) -> ComplexSelector {
    let mut cloned = complex.clone();
    if pos == 0 {
        cloned.head = replacement;
    } else {
        cloned.tail[pos - 1].1 = replacement;
    }
    cloned
}

/// 迭代将复杂选择器剪枝为一组必然满足 `(need_desc, need_anchor)` 的析取复杂选择器（零调用栈递归）。
///
/// 每个输出项均严格保证 `satisfies(complex_always_reach(c, label), need_desc, need_anchor)`；
/// 额外扇出预算耗尽时提前停止继续扇出，绝不回退到未剪枝混合选择器。
fn prune_complex_for_need(
    root: &ComplexSelector,
    label: Option<&str>,
    need_desc: bool,
    need_anchor: bool,
    extra_budget: &mut usize,
) -> Vec<ComplexSelector> {
    enum CompChildKind {
        IsOrWhere { is_where: bool, next_branch: usize },
        NthOf { next_branch: usize },
        HostSelector,
        HostContext,
    }
    enum PruneFrame<'a> {
        Complex {
            complex: &'a ComplexSelector,
            need_desc: bool,
            need_anchor: bool,
            pos: usize,
            in_flight_reserved: Option<bool>,
            out: Vec<ComplexSelector>,
        },
        Compound {
            comp: &'a CompoundSelector,
            need_desc: bool,
            need_anchor: bool,
            idx: usize,
            active: Option<(usize, bool, CompChildKind, Vec<ComplexSelector>)>,
            out: Vec<CompoundSelector>,
        },
    }
    enum PruneRes {
        Complex(Vec<ComplexSelector>),
        Compound(Vec<CompoundSelector>),
    }

    let mut stack: Vec<PruneFrame<'_>> = vec![PruneFrame::Complex {
        complex: root,
        need_desc,
        need_anchor,
        pos: 0,
        in_flight_reserved: None,
        out: Vec::new(),
    }];
    let mut returned: Option<PruneRes> = None;

    while let Some(frame) = stack.last_mut() {
        match frame {
            PruneFrame::Complex {
                complex,
                need_desc,
                need_anchor,
                pos,
                in_flight_reserved,
                out,
            } => {
                if let Some(PruneRes::Compound(sub)) = returned.take() {
                    let cur_pos = *pos - 1;
                    let reserved = in_flight_reserved.take().unwrap_or(false);
                    if sub.is_empty() {
                        if reserved {
                            *extra_budget += 1;
                        }
                    } else {
                        for replacement in sub {
                            out.push(replace_compound_at(complex, cur_pos, replacement));
                        }
                    }
                } else if *pos == 0 {
                    if satisfies(
                        complex_always_reach(complex, label),
                        *need_desc,
                        *need_anchor,
                    ) {
                        returned = Some(PruneRes::Complex(vec![(*complex).clone()]));
                        stack.pop();
                        continue;
                    }
                    if !satisfies(complex_reach(complex, label), *need_desc, *need_anchor) {
                        returned = Some(PruneRes::Complex(Vec::new()));
                        stack.pop();
                        continue;
                    }
                }
                let len = complex.tail.len() + 1;
                if *pos >= len {
                    let done = std::mem::take(out);
                    returned = Some(PruneRes::Complex(done));
                    stack.pop();
                    continue;
                }
                let Some(reserved) = reserve_fanout_slot(out, extra_budget) else {
                    let done = std::mem::take(out);
                    returned = Some(PruneRes::Complex(done));
                    stack.pop();
                    continue;
                };
                let cur_pos = *pos;
                *pos += 1;
                *in_flight_reserved = Some(reserved);
                let (pos_need_desc, pos_need_anchor) = if cur_pos + 1 < len {
                    match complex.tail[cur_pos].0 {
                        Combinator::Child | Combinator::Descendant => (false, true),
                        Combinator::NextSibling | Combinator::SubsequentSibling => (true, false),
                    }
                } else {
                    (*need_desc, *need_anchor)
                };
                let comp = if cur_pos == 0 {
                    &complex.head
                } else {
                    &complex.tail[cur_pos - 1].1
                };
                stack.push(PruneFrame::Compound {
                    comp,
                    need_desc: pos_need_desc,
                    need_anchor: pos_need_anchor,
                    idx: 0,
                    active: None,
                    out: Vec::new(),
                });
            }
            PruneFrame::Compound {
                comp,
                need_desc,
                need_anchor,
                idx,
                active,
                out,
            } => {
                if let Some(res) = returned.take() {
                    let (s_idx, reserved, mut kind, mut branches) =
                        active.take().expect("active compound child");
                    match (&mut kind, res) {
                        (
                            CompChildKind::IsOrWhere {
                                is_where,
                                next_branch,
                            },
                            PruneRes::Complex(sub),
                        ) => {
                            branches.extend(sub);
                            let SimpleSelector::PseudoClass(
                                PseudoClass::Is(inner) | PseudoClass::Where(inner),
                            ) = &comp.simples[s_idx]
                            else {
                                unreachable!();
                            };
                            if *next_branch < inner.len() {
                                let b = &inner[*next_branch];
                                *next_branch += 1;
                                let req_desc = *need_desc;
                                let na = *need_anchor;
                                *active = Some((s_idx, reserved, kind, branches));
                                stack.push(PruneFrame::Complex {
                                    complex: b,
                                    need_desc: req_desc,
                                    need_anchor: na,
                                    pos: 0,
                                    in_flight_reserved: None,
                                    out: Vec::new(),
                                });
                                continue;
                            }
                            if branches.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                            } else {
                                let mut cloned = (*comp).clone();
                                cloned.simples[s_idx] = SimpleSelector::PseudoClass(if *is_where {
                                    PseudoClass::Where(branches)
                                } else {
                                    PseudoClass::Is(branches)
                                });
                                out.push(cloned);
                            }
                        }
                        (CompChildKind::NthOf { next_branch }, PruneRes::Complex(sub)) => {
                            branches.extend(sub);
                            let SimpleSelector::PseudoClass(
                                PseudoClass::NthChildOf(_, inner)
                                | PseudoClass::NthLastChildOf(_, inner),
                            ) = &comp.simples[s_idx]
                            else {
                                unreachable!();
                            };
                            if *next_branch < inner.len() {
                                let b = &inner[*next_branch];
                                *next_branch += 1;
                                let req_desc = *need_desc;
                                let na = *need_anchor;
                                *active = Some((s_idx, reserved, kind, branches));
                                stack.push(PruneFrame::Complex {
                                    complex: b,
                                    need_desc: req_desc,
                                    need_anchor: na,
                                    pos: 0,
                                    in_flight_reserved: None,
                                    out: Vec::new(),
                                });
                                continue;
                            }
                            if branches.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                            } else {
                                let mut cloned = (*comp).clone();
                                cloned.simples.push(SimpleSelector::PseudoClass(
                                    PseudoClass::Where(branches),
                                ));
                                out.push(cloned);
                            }
                        }
                        (CompChildKind::HostSelector, PruneRes::Compound(sub)) => {
                            if sub.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                            } else {
                                for h in sub {
                                    let mut cloned = (*comp).clone();
                                    cloned.simples[s_idx] = SimpleSelector::PseudoClass(
                                        PseudoClass::HostSelector(Box::new(h)),
                                    );
                                    out.push(cloned);
                                }
                            }
                        }
                        (CompChildKind::HostContext, PruneRes::Compound(sub)) => {
                            if sub.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                            } else {
                                for h in sub {
                                    let mut cloned = (*comp).clone();
                                    cloned.simples[s_idx] = SimpleSelector::PseudoClass(
                                        PseudoClass::HostContext(Box::new(h)),
                                    );
                                    out.push(cloned);
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                } else if *idx == 0 {
                    if satisfies(compound_always_reach(comp, label), *need_desc, *need_anchor) {
                        returned = Some(PruneRes::Compound(vec![(*comp).clone()]));
                        stack.pop();
                        continue;
                    }
                    if !satisfies(compound_reach(comp, label), *need_desc, *need_anchor) {
                        returned = Some(PruneRes::Compound(Vec::new()));
                        stack.pop();
                        continue;
                    }
                }

                let mut next_push: Option<PruneFrame<'_>> = None;
                while *idx < comp.simples.len() {
                    let s_idx = *idx;
                    *idx += 1;
                    match &comp.simples[s_idx] {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner) | PseudoClass::Where(inner),
                        ) => {
                            let Some(reserved) = reserve_fanout_slot(out, extra_budget) else {
                                *idx = comp.simples.len();
                                break;
                            };
                            if inner.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                                continue;
                            }
                            let is_where = matches!(
                                &comp.simples[s_idx],
                                SimpleSelector::PseudoClass(PseudoClass::Where(_))
                            );
                            let req_desc = *need_desc;
                            let na = *need_anchor;
                            *active = Some((
                                s_idx,
                                reserved,
                                CompChildKind::IsOrWhere {
                                    is_where,
                                    next_branch: 1,
                                },
                                Vec::new(),
                            ));
                            next_push = Some(PruneFrame::Complex {
                                complex: &inner[0],
                                need_desc: req_desc,
                                need_anchor: na,
                                pos: 0,
                                in_flight_reserved: None,
                                out: Vec::new(),
                            });
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) => {
                            let Some(reserved) = reserve_fanout_slot(out, extra_budget) else {
                                *idx = comp.simples.len();
                                break;
                            };
                            if inner.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                                continue;
                            }
                            let req_desc = *need_desc;
                            let na = *need_anchor;
                            *active = Some((
                                s_idx,
                                reserved,
                                CompChildKind::NthOf { next_branch: 1 },
                                Vec::new(),
                            ));
                            next_push = Some(PruneFrame::Complex {
                                complex: &inner[0],
                                need_desc: req_desc,
                                need_anchor: na,
                                pos: 0,
                                in_flight_reserved: None,
                                out: Vec::new(),
                            });
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            let Some(reserved) = reserve_fanout_slot(out, extra_budget) else {
                                *idx = comp.simples.len();
                                break;
                            };
                            let req_desc = *need_desc;
                            let na = *need_anchor;
                            *active =
                                Some((s_idx, reserved, CompChildKind::HostSelector, Vec::new()));
                            next_push = Some(PruneFrame::Compound {
                                comp: inner,
                                need_desc: req_desc,
                                need_anchor: na,
                                idx: 0,
                                active: None,
                                out: Vec::new(),
                            });
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostContext(inner))
                            if label.is_some() =>
                        {
                            let Some(reserved) = reserve_fanout_slot(out, extra_budget) else {
                                *idx = comp.simples.len();
                                break;
                            };
                            let req_desc = *need_desc;
                            let na = *need_anchor;
                            *active =
                                Some((s_idx, reserved, CompChildKind::HostContext, Vec::new()));
                            next_push = Some(PruneFrame::Compound {
                                comp: inner,
                                need_desc: req_desc,
                                need_anchor: na,
                                idx: 0,
                                active: None,
                                out: Vec::new(),
                            });
                            break;
                        }
                        _ => {}
                    }
                }
                if let Some(frame_to_push) = next_push {
                    stack.push(frame_to_push);
                } else {
                    let done = std::mem::take(out);
                    returned = Some(PruneRes::Compound(done));
                    stack.pop();
                }
            }
        }
    }

    match returned {
        Some(PruneRes::Complex(v)) => v,
        _ => Vec::new(),
    }
}

/// 样式表构建完成后的汇总元信息（单源产出，供 `SheetBuilder` 与 `LoweredStaged` 共用）。
pub(crate) struct FinalizedSheetMeta {
    pub(crate) deps: RelationDeps,
    pub(crate) targets_descendants: bool,
    pub(crate) descendant_has_container_queries: bool,
    pub(crate) pseudo_element_mask: super::types::PseudoElementMask,
    pub(crate) descendant_pseudo_element_mask: super::types::PseudoElementMask,
}

fn selector_list_pseudo_mask(list: &SelectorList) -> super::types::PseudoElementMask {
    use super::types::{CascadePseudoElement, PseudoElementMask};
    use zenui_css::selector::PseudoElement;
    let mut mask = PseudoElementMask::NONE;
    for complex in &list.selectors {
        if let Some(pe) = complex.subject().pseudo_element.as_ref() {
            let mapped = match pe {
                PseudoElement::Before => Some(CascadePseudoElement::Before),
                PseudoElement::After => Some(CascadePseudoElement::After),
                PseudoElement::Placeholder => Some(CascadePseudoElement::Placeholder),
                PseudoElement::Selection => Some(CascadePseudoElement::Selection),
                _ => None,
            };
            if let Some(m) = mapped {
                mask = mask.union(PseudoElementMask::from_pseudo(m));
            }
        }
    }
    mask
}

/// 预估规则在 Phase 2 `finalize_compiled_rules` 构建后代剪枝视图时需克隆的堆字节上界。
///
/// 常规全同规则不构建剪枝视图，返回 `0`；仅当规则同时混合后代分支与非后代分支时，按顶层克隆（1×）
/// 及单分支多点混合扇出上界（最多 `1 + MAX_DESCENDANT_FILTER_EXTRA_BRANCHES`）向解码预算记账。
pub(crate) fn selector_descendant_filter_charge_bytes(
    selector: &SelectorList,
    label: Option<&str>,
    sel_bytes: usize,
) -> usize {
    let mut any_desc = false;
    let mut all_pure_desc = !selector.selectors.is_empty();
    let mut max_mixed_sites = 0usize;
    for complex in &selector.selectors {
        let may_desc = complex_targets_descendants(complex, label);
        let always_desc = may_desc && complex_always_reach(complex, label).0;
        any_desc |= may_desc;
        all_pure_desc &= always_desc;
        if may_desc && !always_desc {
            let mut sites = 0usize;
            for comp in std::iter::once(&complex.head).chain(complex.tail.iter().map(|(_, c)| c)) {
                for s in &comp.simples {
                    if let SimpleSelector::PseudoClass(
                        PseudoClass::Is(inner)
                        | PseudoClass::Where(inner)
                        | PseudoClass::NthChildOf(_, inner)
                        | PseudoClass::NthLastChildOf(_, inner),
                    ) = s
                    {
                        let mut sub_any = false;
                        let mut sub_all = !inner.is_empty();
                        for b in inner {
                            let m = complex_targets_descendants(b, label);
                            let a = m && complex_always_reach(b, label).0;
                            sub_any |= m;
                            sub_all &= a;
                        }
                        if sub_any && !sub_all {
                            sites = sites.saturating_add(1);
                        }
                    }
                }
            }
            max_mixed_sites = max_mixed_sites.max(sites);
        }
    }
    if !(any_desc && !all_pure_desc) {
        return 0;
    }
    let factor = if max_mixed_sites <= 1 {
        1
    } else {
        (1usize << max_mixed_sites.min(7)).min(1 + MAX_DESCENDANT_FILTER_EXTRA_BRANCHES)
    };
    sel_bytes.saturating_mul(factor)
}

/// 统一为已排序规则分配稠密序号，并单源计算表级关系依赖、后代目标标记、按分支剪枝视图、
/// 后代 `@container` 合取标记与伪元素 4 位掩码。
pub(crate) fn finalize_compiled_rules(rules: &mut [CompiledRule]) -> FinalizedSheetMeta {
    use super::types::PseudoElementMask;
    let mut deps = RelationDeps::default();
    let mut targets_descendants = false;
    let mut descendant_has_container_queries = false;
    let mut pseudo_element_mask = PseudoElementMask::NONE;
    let mut descendant_pseudo_element_mask = PseudoElementMask::NONE;
    for (dense_idx, rule) in rules.iter_mut().enumerate() {
        rule.rule_order = dense_idx as u32;
        deps.union_with(&rule.plan.deps);
        if rule.match_subject_directly {
            rule.targets_descendants = false;
            rule.descendant_filter = None;
            continue;
        }
        pseudo_element_mask = pseudo_element_mask.union(selector_list_pseudo_mask(&rule.selector));
        let label = rule.label.as_deref();
        let mut any_desc = false;
        let mut all_pure_desc = !rule.selector.selectors.is_empty();
        for complex in &rule.selector.selectors {
            let may_desc = complex_targets_descendants(complex, label);
            let always_desc = may_desc && complex_always_reach(complex, label).0;
            any_desc |= may_desc;
            all_pure_desc &= always_desc;
        }
        let (rule_targets_desc, filter) = if any_desc && !all_pure_desc {
            let mut pruned_selectors = Vec::new();
            let mut original_specs = Vec::new();
            let mut extra_budget = MAX_DESCENDANT_FILTER_EXTRA_BRANCHES;
            for complex in &rule.selector.selectors {
                if !complex_targets_descendants(complex, label) {
                    continue;
                }
                let orig_spec = CascadeSpecificity::from_css(complex.specificity());
                if complex_always_reach(complex, label).0 {
                    pruned_selectors.push(complex.clone());
                    original_specs.push(orig_spec);
                } else {
                    for b in prune_complex_for_need(complex, label, true, false, &mut extra_budget)
                    {
                        pruned_selectors.push(b);
                        original_specs.push(orig_spec);
                    }
                }
            }
            if pruned_selectors.is_empty() {
                (false, None)
            } else {
                (
                    true,
                    Some(Arc::new(DescendantSelectorFilter {
                        selector: SelectorList {
                            selectors: pruned_selectors,
                        },
                        original_specificities: Arc::from(original_specs),
                    })),
                )
            }
        } else {
            (any_desc, None)
        };
        rule.targets_descendants = rule_targets_desc;
        rule.descendant_filter = filter;
        if rule_targets_desc {
            targets_descendants = true;
            if rule.plan.deps.has_container_queries {
                descendant_has_container_queries = true;
            }
            let desc_sel = rule
                .descendant_filter
                .as_deref()
                .map_or(&rule.selector, |f| &f.selector);
            descendant_pseudo_element_mask =
                descendant_pseudo_element_mask.union(selector_list_pseudo_mask(desc_sel));
        }
    }
    FinalizedSheetMeta {
        deps,
        targets_descendants,
        descendant_has_container_queries,
        pseudo_element_mask,
        descendant_pseudo_element_mask,
    }
}

impl super::StyleSet {
    /// 样式集全部样式表涉及的伪元素 4 位掩码（懒编译失败时保守返回 [`super::PseudoElementMask::ALL`]）。
    #[must_use]
    pub fn pseudo_element_mask(self) -> super::types::PseudoElementMask {
        use super::types::PseudoElementMask;
        if self.is_empty() {
            return PseudoElementMask::NONE;
        }
        self.with_parts(|parts| {
            let mut mask = PseudoElementMask::NONE;
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                match sheet.sheet().try_compiled_ref() {
                    Ok(Some(compiled)) => mask = mask.union(compiled.pseudo_element_mask()),
                    Ok(None) => {}
                    Err(_) => return PseudoElementMask::ALL,
                }
            }
            mask
        })
    }
}
