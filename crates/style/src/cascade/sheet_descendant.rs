//! 规则后代传播判定与按分支剪枝（供 `ancestor_utilities` 在 `Resolve`、`RelationDeps`
//! 与 `matches_descendant_container_query` 之间共享单源边界）。
//!
//! 常规单分支与全同规则不产生任何额外堆分配（`CompiledRule::descendant_filter == None`）；
//! 仅当规则同时混合后代分支与非后代分支（包括顶层逗号列表及 `FULL_CASCADE` 内嵌
//! `:is(...)`/`:where(...)`/`:nth-child(... of ...)`）时，才在编译期一次性构造有界剪枝视图，
//! 并保留原始顶层分支的 W3C CSS Selectors 4 特异性。

use std::sync::Arc;

use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SimpleSelector,
};

use super::deps::RelationDeps;
use super::sheet::{CascadeSpecificity, CompiledRule};

/// 单条规则剪枝展开产生的最大分支上限（防止恶意叠加多个混合 `:is(...)` 导致组合爆炸）。
const MAX_DESCENDANT_FILTER_BRANCHES: usize = 64;

/// 祖先工具类传播时使用的后代剪枝视图：仅保留作用于锚点严格后代的分支，
/// 并携带每条剪枝分支对应的原始顶层分支特异性（维持 `:is(...)` 最大参数特异性语义）。
#[derive(Clone, Debug)]
pub(crate) struct DescendantSelectorFilter {
    pub(crate) selector: SelectorList,
    pub(crate) original_specificities: Arc<[CascadeSpecificity]>,
}

/// 复合选择器是否必然要求主体元素携带类名 `cls`（合取简单选择器，析取 `:is`/`:where` 内部分支）。
fn compound_requires_class(comp: &CompoundSelector, cls: &str) -> bool {
    comp.simples.iter().any(|s| match s {
        SimpleSelector::Class(c) => c == cls,
        SimpleSelector::PseudoClass(
            PseudoClass::Is(inner)
            | PseudoClass::Where(inner)
            | PseudoClass::NthChildOf(_, inner)
            | PseudoClass::NthLastChildOf(_, inner),
        ) => {
            !inner.is_empty()
                && inner
                    .iter()
                    .all(|b| compound_requires_class(b.subject(), cls))
        }
        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
            compound_requires_class(inner, cls)
        }
        _ => false,
    })
}

/// 计算复合选择器对目标锚点（`label = Some(cls)` 为携带 `.cls` 的元素，`None` 为任意祖先）的
/// 存在性 `(may_desc, may_anchor)` 可达性。
fn compound_reach(comp: &CompoundSelector, label: Option<&str>) -> (bool, bool) {
    let mut is_desc = false;
    let mut is_anchor = label.is_none();
    for simple in &comp.simples {
        match simple {
            SimpleSelector::Class(c) if label.is_some_and(|lbl| c == lbl) => {
                is_anchor = true;
            }
            SimpleSelector::PseudoClass(
                PseudoClass::Is(inner)
                | PseudoClass::Where(inner)
                | PseudoClass::NthChildOf(_, inner)
                | PseudoClass::NthLastChildOf(_, inner),
            ) => {
                for branch in inner {
                    let (b_desc, b_anchor) = complex_reach(branch, label);
                    is_desc |= b_desc;
                    is_anchor |= b_anchor;
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                let (h_desc, h_anchor) = compound_reach(inner, label);
                is_desc |= h_desc;
                is_anchor |= h_anchor;
            }
            SimpleSelector::PseudoClass(PseudoClass::HostContext(inner))
                if label.is_some() && compound_reach(inner, label).1 =>
            {
                is_desc = true;
                is_anchor = true;
            }
            _ => {}
        }
    }
    (is_desc, is_anchor || is_desc)
}

/// 沿复杂选择器组合符链传播存在性 `(may_desc, may_anchor)`：
/// 锚点（或其后代）的 `>` / ` ` 到达严格后代；严格后代的 `+` / `~` 共享同一父节点故仍为严格后代，
/// 而锚点自身的 `+` / `~` 仅为同级兄弟而非后代。
fn complex_reach(complex: &ComplexSelector, label: Option<&str>) -> (bool, bool) {
    let (mut is_desc, mut is_anchor) = compound_reach(&complex.head, label);
    for (comb, next) in &complex.tail {
        let (next_desc, next_anchor) = compound_reach(next, label);
        let propagated = match comb {
            Combinator::Child | Combinator::Descendant => is_anchor,
            Combinator::NextSibling | Combinator::SubsequentSibling => is_desc,
        };
        is_desc = propagated || next_desc;
        is_anchor = is_desc || next_anchor;
    }
    (is_desc, is_anchor)
}

/// 计算复合选择器的全称 `(must_desc, must_anchor)` 保证性：
/// 凡匹配该复合选择器的元素是否都必然为锚点的严格后代 / 锚点（含后代）。
fn compound_always_reach(comp: &CompoundSelector, label: Option<&str>) -> (bool, bool) {
    let mut must_desc = false;
    let mut must_anchor = label.is_none();
    for simple in &comp.simples {
        match simple {
            SimpleSelector::Class(c) if label.is_some_and(|lbl| c == lbl) => {
                must_anchor = true;
            }
            SimpleSelector::PseudoClass(
                PseudoClass::Is(inner)
                | PseudoClass::Where(inner)
                | PseudoClass::NthChildOf(_, inner)
                | PseudoClass::NthLastChildOf(_, inner),
            ) if !inner.is_empty() => {
                let mut all_desc = true;
                let mut all_anchor = true;
                for branch in inner {
                    let (b_desc, b_anchor) = complex_always_reach(branch, label);
                    all_desc &= b_desc;
                    all_anchor &= b_anchor;
                }
                must_desc |= all_desc;
                must_anchor |= all_anchor;
            }
            SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                let (h_desc, h_anchor) = compound_always_reach(inner, label);
                must_desc |= h_desc;
                must_anchor |= h_anchor;
            }
            SimpleSelector::PseudoClass(PseudoClass::HostContext(inner))
                if label.is_some() && compound_always_reach(inner, label).1 =>
            {
                must_desc = true;
                must_anchor = true;
            }
            _ => {}
        }
    }
    (must_desc, must_anchor || must_desc)
}

/// 沿复杂选择器组合符链传播全称 `(must_desc, must_anchor)` 保证性。
fn complex_always_reach(complex: &ComplexSelector, label: Option<&str>) -> (bool, bool) {
    let (mut must_desc, mut must_anchor) = compound_always_reach(&complex.head, label);
    for (comb, next) in &complex.tail {
        let (next_desc, next_anchor) = compound_always_reach(next, label);
        let propagated = match comb {
            Combinator::Child | Combinator::Descendant => must_anchor,
            Combinator::NextSibling | Combinator::SubsequentSibling => must_desc,
        };
        must_desc = propagated || next_desc;
        must_anchor = must_desc || next_anchor;
    }
    (must_desc, must_anchor)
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

fn take_budget(budget: &mut usize) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    true
}

/// 将复合选择器剪枝为一组必然满足 `(need_desc, need_anchor)` 的等价析取复合选择器；
/// 超出展开预算时返回 `None`，由调用方回退到未剪枝分支避免组合爆炸。
fn prune_compound_for_need(
    comp: &CompoundSelector,
    label: Option<&str>,
    need_desc: bool,
    need_anchor: bool,
    budget: &mut usize,
) -> Option<Vec<CompoundSelector>> {
    if satisfies(compound_always_reach(comp, label), need_desc, need_anchor) {
        return Some(vec![comp.clone()]);
    }
    if !satisfies(compound_reach(comp, label), need_desc, need_anchor) {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for (idx, simple) in comp.simples.iter().enumerate() {
        match simple {
            SimpleSelector::PseudoClass(PseudoClass::Is(inner) | PseudoClass::Where(inner)) => {
                let is_where = matches!(simple, SimpleSelector::PseudoClass(PseudoClass::Where(_)));
                let mut pruned_branches = Vec::new();
                for branch in inner {
                    let sub =
                        prune_complex_for_need(branch, label, need_desc, need_anchor, budget)?;
                    pruned_branches.extend(sub);
                }
                if !pruned_branches.is_empty() {
                    if !take_budget(budget) {
                        return None;
                    }
                    let mut cloned = comp.clone();
                    cloned.simples[idx] = SimpleSelector::PseudoClass(if is_where {
                        PseudoClass::Where(pruned_branches)
                    } else {
                        PseudoClass::Is(pruned_branches)
                    });
                    out.push(cloned);
                }
            }
            SimpleSelector::PseudoClass(
                PseudoClass::NthChildOf(_, inner) | PseudoClass::NthLastChildOf(_, inner),
            ) => {
                // 不改写 `of S` 原参数（否则会改变 `An+B` 兄弟计数下标），改为在同复合选择器追加
                // 零特异性 `:where(pruned_S)` 约束主体只命中后代分支。
                let mut pruned_branches = Vec::new();
                for branch in inner {
                    let sub =
                        prune_complex_for_need(branch, label, need_desc, need_anchor, budget)?;
                    pruned_branches.extend(sub);
                }
                if !pruned_branches.is_empty() {
                    if !take_budget(budget) {
                        return None;
                    }
                    let mut cloned = comp.clone();
                    cloned
                        .simples
                        .push(SimpleSelector::PseudoClass(PseudoClass::Where(
                            pruned_branches,
                        )));
                    out.push(cloned);
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                let sub = prune_compound_for_need(inner, label, need_desc, need_anchor, budget)?;
                for h in sub {
                    if !take_budget(budget) {
                        return None;
                    }
                    let mut cloned = comp.clone();
                    cloned.simples[idx] =
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(Box::new(h)));
                    out.push(cloned);
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::HostContext(inner)) if label.is_some() => {
                let sub = prune_compound_for_need(inner, label, false, true, budget)?;
                for h in sub {
                    if !take_budget(budget) {
                        return None;
                    }
                    let mut cloned = comp.clone();
                    cloned.simples[idx] =
                        SimpleSelector::PseudoClass(PseudoClass::HostContext(Box::new(h)));
                    out.push(cloned);
                }
            }
            _ => {}
        }
    }
    Some(out)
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

/// 将复杂选择器剪枝为一组必然满足 `(need_desc, need_anchor)` 的等价析取复杂选择器。
fn prune_complex_for_need(
    complex: &ComplexSelector,
    label: Option<&str>,
    need_desc: bool,
    need_anchor: bool,
    budget: &mut usize,
) -> Option<Vec<ComplexSelector>> {
    if satisfies(complex_always_reach(complex, label), need_desc, need_anchor) {
        return Some(vec![complex.clone()]);
    }
    if !satisfies(complex_reach(complex, label), need_desc, need_anchor) {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    let len = complex.tail.len() + 1;
    let compound_at = |pos: usize| -> &CompoundSelector {
        if pos == 0 {
            &complex.head
        } else {
            &complex.tail[pos - 1].1
        }
    };
    for pos in 0..len {
        let (pos_need_desc, pos_need_anchor) = if pos + 1 < len {
            match complex.tail[pos].0 {
                Combinator::Child | Combinator::Descendant => (false, true),
                Combinator::NextSibling | Combinator::SubsequentSibling => (true, false),
            }
        } else {
            (need_desc, need_anchor)
        };
        let sub = prune_compound_for_need(
            compound_at(pos),
            label,
            pos_need_desc,
            pos_need_anchor,
            budget,
        )?;
        for replacement in sub {
            if !take_budget(budget) {
                return None;
            }
            out.push(replace_compound_at(complex, pos, replacement));
        }
    }
    Some(out)
}

/// 统一为已排序规则分配稠密序号，并单源计算表级关系依赖、后代目标标记、按分支剪枝视图与后代 `@container` 合取标记。
pub(crate) fn finalize_compiled_rules(rules: &mut [CompiledRule]) -> (RelationDeps, bool, bool) {
    let mut deps = RelationDeps::default();
    let mut targets_descendants = false;
    let mut descendant_has_container_queries = false;
    for (dense_idx, rule) in rules.iter_mut().enumerate() {
        rule.rule_order = dense_idx as u32;
        deps.union_with(&rule.plan.deps);
        if rule.match_subject_directly {
            rule.targets_descendants = false;
            rule.descendant_filter = None;
            continue;
        }
        let label = rule.label.as_deref();
        let mut any_desc = false;
        let mut all_pure_desc = !rule.selector.selectors.is_empty();
        for complex in &rule.selector.selectors {
            let may_desc = complex_targets_descendants(complex, label);
            let always_desc = may_desc && complex_always_reach(complex, label).0;
            any_desc |= may_desc;
            all_pure_desc &= always_desc;
        }
        rule.targets_descendants = any_desc;
        rule.descendant_filter = if any_desc && !all_pure_desc {
            let mut pruned_selectors = Vec::new();
            let mut original_specs = Vec::new();
            for complex in &rule.selector.selectors {
                if !complex_targets_descendants(complex, label) {
                    continue;
                }
                let orig_spec = CascadeSpecificity::from_css(complex.specificity());
                if complex_always_reach(complex, label).0 {
                    pruned_selectors.push(complex.clone());
                    original_specs.push(orig_spec);
                } else {
                    let mut budget = MAX_DESCENDANT_FILTER_BRANCHES;
                    match prune_complex_for_need(complex, label, true, false, &mut budget) {
                        Some(branches) => {
                            for b in branches {
                                pruned_selectors.push(b);
                                original_specs.push(orig_spec);
                            }
                        }
                        None => {
                            pruned_selectors.push(complex.clone());
                            original_specs.push(orig_spec);
                        }
                    }
                }
            }
            Some(Arc::new(DescendantSelectorFilter {
                selector: SelectorList {
                    selectors: pruned_selectors,
                },
                original_specificities: Arc::from(original_specs),
            }))
        } else {
            None
        };
        if any_desc {
            targets_descendants = true;
            if rule.plan.deps.has_container_queries {
                descendant_has_container_queries = true;
            }
        }
    }
    (deps, targets_descendants, descendant_has_container_queries)
}
