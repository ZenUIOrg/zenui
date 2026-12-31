//! 规则后代传播判定与按分支剪枝（供 `ancestor_utilities` 在 `Resolve`、`RelationDeps`
//! 与 `matches_descendant_container_query` 之间共享单源边界）。
//!
//! 常规单分支与全同规则不产生任何额外堆分配（`CompiledRule::descendant_filter == None`）；
//! 仅当规则同时混合后代分支与非后代分支（包括顶层逗号列表及 lowered / `FULL_CASCADE` 内嵌
//! `:is(...)`/`:where(...)`/`:nth-child(... of ...)`）时，才在编译期一次性构造有界剪枝视图，
//! 并保留原始顶层分支的 W3C CSS Selectors 4 特异性。

use std::collections::HashMap;
use std::sync::Arc;

use zenui_css_value_parse::selector::{
    AttrMatcher, Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass,
    PseudoElement, RelativeSelector, SelectorList, SimpleSelector,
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

/// 迭代判断复合选择器是否必然要求主体元素携带类名 `cls`（`O(depth)` 流式栈，零调用栈递归）。
fn compound_requires_class(root: &CompoundSelector, cls: &str) -> bool {
    enum Frame<'a> {
        Comp { simples: &'a [SimpleSelector] },
        Branches { branches: &'a [ComplexSelector] },
    }
    let mut stack = vec![Frame::Comp {
        simples: &root.simples,
    }];
    let mut returned: Option<bool> = None;

    while let Some(frame) = stack.last_mut() {
        match frame {
            Frame::Comp { simples } => {
                if let Some(true) = returned.take() {
                    returned = Some(true);
                    stack.pop();
                    continue;
                }
                let mut pushed = false;
                while let Some((s, rest)) = simples.split_first() {
                    *simples = rest;
                    match s {
                        SimpleSelector::Class(c) if c == cls => {
                            returned = Some(true);
                            stack.pop();
                            pushed = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner)
                            | PseudoClass::Where(inner)
                            | PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) if !inner.is_empty() => {
                            stack.push(Frame::Branches { branches: inner });
                            pushed = true;
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            stack.push(Frame::Comp {
                                simples: &inner.simples,
                            });
                            pushed = true;
                            break;
                        }
                        _ => {}
                    }
                }
                if !pushed {
                    returned = Some(false);
                    stack.pop();
                }
            }
            Frame::Branches { branches } => {
                if let Some(false) = returned.take() {
                    returned = Some(false);
                    stack.pop();
                    continue;
                }
                if let Some((b, rest)) = branches.split_first() {
                    *branches = rest;
                    stack.push(Frame::Comp {
                        simples: &b.subject().simples,
                    });
                } else {
                    returned = Some(true);
                    stack.pop();
                }
            }
        }
    }
    returned.unwrap_or(false)
}

/// 沿复杂选择器组合符链传播存在性 `(may_desc, may_anchor)`。
fn complex_reach(complex: &ComplexSelector, label: Option<&str>) -> (bool, bool) {
    walk_reach(complex, label, |_, _, _| {
        Ok::<(), std::convert::Infallible>(())
    })
    .unwrap_or_default()
    .may
}

/// 沿复杂选择器组合符链传播全称 `(must_desc, must_anchor)` 保证性。
fn complex_always_reach(complex: &ComplexSelector, label: Option<&str>) -> (bool, bool) {
    walk_reach(complex, label, |_, _, _| {
        Ok::<(), std::convert::Infallible>(())
    })
    .unwrap_or_default()
    .always
}

/// 单条复杂选择器是否作用于锚点的严格后代（而非仅作用于携带该类名的自身）。
fn complex_targets_descendants(complex: &ComplexSelector, label: Option<&str>) -> bool {
    !label.is_some_and(|lbl| compound_requires_class(complex.subject(), lbl))
        && complex_reach(complex, label).0
}

/// 判断选择器列表是否包含将样式作用于后代/子元素（而非仅作用于携带该类名的自身）的规则。
#[cfg(all(test, feature = "runtime-css"))]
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

#[derive(Clone, Copy, Default)]
struct ReachFlags {
    may: (bool, bool),
    always: (bool, bool),
}

enum ReachFrame<'a> {
    Comp {
        ptr: usize,
        simples: &'a [SimpleSelector],
        may_d: bool,
        may_a: bool,
        alw_d: bool,
        alw_a: bool,
    },
    Branches {
        branches: &'a [ComplexSelector],
        may_d: bool,
        may_a: bool,
        alw_d: bool,
        alw_a: bool,
    },
    Complex {
        ptr: usize,
        tail: &'a [(Combinator, CompoundSelector)],
        pending_comb: Option<Combinator>,
        initialized: bool,
        may_d: bool,
        may_a: bool,
        alw_d: bool,
        alw_a: bool,
    },
}

fn reach_comp_frame<'a>(comp: &'a CompoundSelector, label: Option<&str>) -> ReachFrame<'a> {
    ReachFrame::Comp {
        ptr: (comp as *const CompoundSelector) as usize,
        simples: &comp.simples,
        may_d: false,
        may_a: label.is_none(),
        alw_d: false,
        alw_a: label.is_none(),
    }
}

fn reach_complex_frame<'a>(complex: &'a ComplexSelector) -> ReachFrame<'a> {
    ReachFrame::Complex {
        ptr: (complex as *const ComplexSelector) as usize,
        tail: &complex.tail,
        pending_comb: None,
        initialized: false,
        may_d: false,
        may_a: false,
        alw_d: false,
        alw_a: false,
    }
}

/// 单源 `O(depth)` 流式后序可达性遍历：同时计算 `(may, always)`，不预压宽列表子项也不保留独立值栈。
/// `record(is_complex, ptr, flags)` 在节点后序完成时回调记录。
fn walk_reach<E>(
    root: &ComplexSelector,
    label: Option<&str>,
    mut record: impl FnMut(bool, usize, ReachFlags) -> Result<(), E>,
) -> Result<ReachFlags, E> {
    let mut stack = vec![
        reach_complex_frame(root),
        reach_comp_frame(&root.head, label),
    ];
    let mut returned: Option<ReachFlags> = None;

    while let Some(frame) = stack.last_mut() {
        match frame {
            ReachFrame::Comp {
                ptr,
                simples,
                may_d,
                may_a,
                alw_d,
                alw_a,
            } => {
                if let Some(child) = returned.take() {
                    *may_d |= child.may.0;
                    *may_a |= child.may.1;
                    *alw_d |= child.always.0;
                    *alw_a |= child.always.1;
                }
                let mut next_frame = None;
                while let Some((s, rest)) = simples.split_first() {
                    *simples = rest;
                    match s {
                        SimpleSelector::Class(c) if label.is_some_and(|lbl| c == lbl) => {
                            *may_a = true;
                            *alw_a = true;
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(inner)
                            | PseudoClass::Where(inner)
                            | PseudoClass::NthChildOf(_, inner)
                            | PseudoClass::NthLastChildOf(_, inner),
                        ) if !inner.is_empty() => {
                            next_frame = Some(ReachFrame::Branches {
                                branches: inner,
                                may_d: false,
                                may_a: false,
                                alw_d: true,
                                alw_a: true,
                            });
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            next_frame = Some(reach_comp_frame(inner, label));
                            break;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostContext(inner))
                            if label.is_some() =>
                        {
                            next_frame = Some(reach_comp_frame(inner, label));
                            break;
                        }
                        _ => {}
                    }
                }
                if let Some(push) = next_frame {
                    stack.push(push);
                } else {
                    let flags = ReachFlags {
                        may: (*may_d, *may_a || *may_d),
                        always: (*alw_d, *alw_a || *alw_d),
                    };
                    let comp_ptr = *ptr;
                    stack.pop();
                    record(false, comp_ptr, flags)?;
                    returned = Some(flags);
                }
            }
            ReachFrame::Branches {
                branches,
                may_d,
                may_a,
                alw_d,
                alw_a,
            } => {
                if let Some(child) = returned.take() {
                    *may_d |= child.may.0;
                    *may_a |= child.may.1;
                    *alw_d &= child.always.0;
                    *alw_a &= child.always.1;
                }
                if let Some((branch, rest)) = branches.split_first() {
                    *branches = rest;
                    stack.push(reach_complex_frame(branch));
                    stack.push(reach_comp_frame(&branch.head, label));
                } else {
                    let flags = ReachFlags {
                        may: (*may_d, *may_a),
                        always: (*alw_d, *alw_a),
                    };
                    stack.pop();
                    returned = Some(flags);
                }
            }
            ReachFrame::Complex {
                ptr,
                tail,
                pending_comb,
                initialized,
                may_d,
                may_a,
                alw_d,
                alw_a,
            } => {
                if let Some(child) = returned.take() {
                    if !*initialized {
                        *initialized = true;
                        *may_d = child.may.0;
                        *may_a = child.may.1;
                        *alw_d = child.always.0;
                        *alw_a = child.always.1;
                    } else {
                        let comb = pending_comb.take().expect("tail combinator");
                        let prop_may = match comb {
                            Combinator::Child | Combinator::Descendant => *may_a,
                            Combinator::NextSibling | Combinator::SubsequentSibling => *may_d,
                        };
                        *may_d = prop_may || child.may.0;
                        *may_a = *may_d || child.may.1;
                        let prop_alw = match comb {
                            Combinator::Child | Combinator::Descendant => *alw_a,
                            Combinator::NextSibling | Combinator::SubsequentSibling => *alw_d,
                        };
                        *alw_d = prop_alw || child.always.0;
                        *alw_a = *alw_d || child.always.1;
                    }
                }
                if let Some(((comb, next_comp), rest)) = tail.split_first() {
                    *tail = rest;
                    *pending_comb = Some(*comb);
                    stack.push(reach_comp_frame(next_comp, label));
                } else {
                    let flags = ReachFlags {
                        may: (*may_d, *may_a),
                        always: (*alw_d, *alw_a),
                    };
                    let complex_ptr = *ptr;
                    stack.pop();
                    record(true, complex_ptr, flags)?;
                    returned = Some(flags);
                }
            }
        }
    }
    Ok(returned.unwrap_or_default())
}

/// 单个顶层复杂选择器的指针索引可达性表：单次 O(N) 后序遍历同时预计算全树每个
/// `ComplexSelector` 与 `CompoundSelector` 的 `(may, always)` 可达性，
/// 消除剪枝下潜期重复全子树遍历造成的 O(D × N) 退化；双表分离杜绝 `&complex.head` 与 `complex` 同址碰撞。
struct ReachTable {
    complex: HashMap<usize, ReachFlags>,
    compound: HashMap<usize, ReachFlags>,
}

impl ReachTable {
    fn build<E>(
        root: &ComplexSelector,
        label: Option<&str>,
        charge: &mut impl FnMut(usize) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut table = Self {
            complex: HashMap::new(),
            compound: HashMap::new(),
        };
        let entry_bytes = std::mem::size_of::<(usize, ReachFlags)>().saturating_add(2);
        walk_reach(root, label, |is_complex, ptr, flags| {
            let map = if is_complex {
                &mut table.complex
            } else {
                &mut table.compound
            };
            if map.len() >= map.capacity() {
                let add = if map.capacity() == 0 {
                    8
                } else {
                    map.capacity().saturating_mul(2)
                };
                charge(add.saturating_mul(entry_bytes))?;
            }
            map.insert(ptr, flags);
            Ok(())
        })?;
        Ok(table)
    }

    fn complex_flags(&self, complex: &ComplexSelector) -> ReachFlags {
        self.complex
            .get(&((complex as *const ComplexSelector) as usize))
            .copied()
            .unwrap_or_default()
    }

    fn compound_flags(&self, comp: &CompoundSelector) -> ReachFlags {
        self.compound
            .get(&((comp as *const CompoundSelector) as usize))
            .copied()
            .unwrap_or_default()
    }
}

/// 仅克隆 `complex` 中除 `pos` 外的兄弟分量并装入 `replacement`，避免深层回溯期克隆再丢弃旧子树。
fn replace_compound_at(
    complex: &ComplexSelector,
    pos: usize,
    replacement: CompoundSelector,
) -> ComplexSelector {
    if pos == 0 {
        ComplexSelector {
            head: replacement,
            tail: complex.tail.clone(),
        }
    } else {
        let mut repl = Some(replacement);
        let mut tail = Vec::with_capacity(complex.tail.len());
        for (i, (comb, comp)) in complex.tail.iter().enumerate() {
            if i + 1 == pos {
                tail.push((*comb, repl.take().expect("replacement present")));
            } else {
                tail.push((*comb, comp.clone()));
            }
        }
        ComplexSelector {
            head: complex.head.clone(),
            tail,
        }
    }
}

/// 仅克隆 `comp` 中除 `replace_idx` 外的兄弟简单选择器并装入 `replacement`，消除回溯期 O(D × N) 克隆。
fn clone_compound_replacing_simple(
    comp: &CompoundSelector,
    replace_idx: usize,
    replacement: SimpleSelector,
) -> CompoundSelector {
    let mut repl = Some(replacement);
    let mut simples = Vec::with_capacity(comp.simples.len());
    for (i, s) in comp.simples.iter().enumerate() {
        if i == replace_idx {
            simples.push(repl.take().expect("replacement present"));
        } else {
            simples.push(s.clone());
        }
    }
    CompoundSelector {
        element: comp.element.clone(),
        simples,
        pseudo_element: comp.pseudo_element.clone(),
    }
}

enum SelectorByteItem<'a> {
    Complex(&'a ComplexSelector),
    ComplexSlice(&'a [ComplexSelector]),
    RelSlice(&'a [RelativeSelector]),
    TailSlice(&'a [(Combinator, CompoundSelector)]),
    Compound(&'a CompoundSelector),
    SimpleSlice(&'a [SimpleSelector]),
    PseudoElem(&'a PseudoElement),
}

fn selector_inner_heap_bytes_bounded(
    initial: Vec<SelectorByteItem<'_>>,
    init_total: usize,
    max_bytes: usize,
) -> Option<usize> {
    if init_total > max_bytes {
        return None;
    }
    let mut stack = initial;
    let mut total = init_total;
    macro_rules! add_bytes {
        ($b:expr) => {{
            total = total.saturating_add($b);
            if total > max_bytes {
                return None;
            }
        }};
    }
    while let Some(item) = stack.pop() {
        match item {
            SelectorByteItem::Complex(c) => {
                add_bytes!(
                    c.tail
                        .len()
                        .saturating_mul(std::mem::size_of::<(Combinator, CompoundSelector)>())
                );
                if !c.tail.is_empty() {
                    stack.push(SelectorByteItem::TailSlice(&c.tail));
                }
                stack.push(SelectorByteItem::Compound(&c.head));
            }
            SelectorByteItem::ComplexSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(SelectorByteItem::ComplexSlice(rest));
                    }
                    stack.push(SelectorByteItem::Complex(first));
                }
            }
            SelectorByteItem::RelSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(SelectorByteItem::RelSlice(rest));
                    }
                    stack.push(SelectorByteItem::Complex(&first.selector));
                }
            }
            SelectorByteItem::TailSlice(slice) => {
                if let Some(((_, comp), rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(SelectorByteItem::TailSlice(rest));
                    }
                    stack.push(SelectorByteItem::Compound(comp));
                }
            }
            SelectorByteItem::Compound(comp) => {
                if let Some(el) = &comp.element {
                    match el {
                        ElementSelector::Tag(s)
                        | ElementSelector::AnyNamespaceTag(s)
                        | ElementSelector::NoNamespaceTag(s) => add_bytes!(s.len()),
                        ElementSelector::Universal
                        | ElementSelector::AnyNamespaceUniversal
                        | ElementSelector::NoNamespaceUniversal => {}
                    }
                }
                add_bytes!(
                    comp.simples
                        .len()
                        .saturating_mul(std::mem::size_of::<SimpleSelector>())
                );
                if let Some(pe) = &comp.pseudo_element {
                    stack.push(SelectorByteItem::PseudoElem(pe));
                }
                if !comp.simples.is_empty() {
                    stack.push(SelectorByteItem::SimpleSlice(&comp.simples));
                }
            }
            SelectorByteItem::SimpleSlice(mut slice) => {
                while let Some((s, rest)) = slice.split_first() {
                    slice = rest;
                    match s {
                        SimpleSelector::Class(name) | SimpleSelector::Id(name) => {
                            add_bytes!(name.len());
                        }
                        SimpleSelector::Attribute(attr) => {
                            add_bytes!(attr.name.len());
                            if let Some(m) = &attr.matcher {
                                let v = match m {
                                    AttrMatcher::Exact(v)
                                    | AttrMatcher::Includes(v)
                                    | AttrMatcher::Prefix(v)
                                    | AttrMatcher::Suffix(v)
                                    | AttrMatcher::Substring(v)
                                    | AttrMatcher::DashMatch(v) => v,
                                };
                                add_bytes!(v.len());
                            }
                        }
                        SimpleSelector::PseudoClass(pc) => match pc {
                            PseudoClass::Vendor(v) => add_bytes!(v.len()),
                            PseudoClass::Lang(langs) => {
                                add_bytes!(
                                    langs.len().saturating_mul(std::mem::size_of::<String>())
                                );
                                for l in langs {
                                    add_bytes!(l.len());
                                }
                            }
                            PseudoClass::Not(list)
                            | PseudoClass::Is(list)
                            | PseudoClass::Where(list)
                            | PseudoClass::NthChildOf(_, list)
                            | PseudoClass::NthLastChildOf(_, list) => {
                                add_bytes!(
                                    list.len()
                                        .saturating_mul(std::mem::size_of::<ComplexSelector>())
                                );
                                if !list.is_empty() {
                                    if !slice.is_empty() {
                                        stack.push(SelectorByteItem::SimpleSlice(slice));
                                    }
                                    stack.push(SelectorByteItem::ComplexSlice(list));
                                    break;
                                }
                            }
                            PseudoClass::Has(rels) => {
                                add_bytes!(
                                    rels.len()
                                        .saturating_mul(std::mem::size_of::<RelativeSelector>())
                                );
                                if !rels.is_empty() {
                                    if !slice.is_empty() {
                                        stack.push(SelectorByteItem::SimpleSlice(slice));
                                    }
                                    stack.push(SelectorByteItem::RelSlice(rels));
                                    break;
                                }
                            }
                            PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
                                add_bytes!(std::mem::size_of::<CompoundSelector>());
                                if !slice.is_empty() {
                                    stack.push(SelectorByteItem::SimpleSlice(slice));
                                }
                                stack.push(SelectorByteItem::Compound(inner));
                                break;
                            }
                            _ => {}
                        },
                        SimpleSelector::Nesting => {}
                    }
                }
            }
            SelectorByteItem::PseudoElem(pe) => match pe {
                PseudoElement::Other(s) => add_bytes!(s.len()),
                PseudoElement::Slotted(inner) => {
                    add_bytes!(std::mem::size_of::<CompoundSelector>());
                    stack.push(SelectorByteItem::Compound(inner));
                }
                PseudoElement::Chained(a, b) => {
                    add_bytes!(std::mem::size_of::<PseudoElement>().saturating_mul(2));
                    stack.push(SelectorByteItem::PseudoElem(a));
                    stack.push(SelectorByteItem::PseudoElem(b));
                }
                PseudoElement::Before
                | PseudoElement::After
                | PseudoElement::Placeholder
                | PseudoElement::Selection => {}
            },
        }
    }
    Some(total)
}

/// 迭代计算完整克隆一个 `ComplexSelector` 的精确堆字节占用（`O(depth)` 切片游标栈，零调用栈递归）。
pub(crate) fn complex_ast_bytes(complex: &ComplexSelector) -> usize {
    selector_inner_heap_bytes_bounded(
        vec![SelectorByteItem::Complex(complex)],
        std::mem::size_of::<ComplexSelector>(),
        usize::MAX,
    )
    .unwrap_or(usize::MAX)
}

/// 仅计算 `complex` 除 `skip_pos` 外其余兄弟分量的克隆字节数（不遍历被替换子树，避免 O(D × N)）。
fn complex_ast_bytes_except(complex: &ComplexSelector, skip_pos: usize) -> usize {
    let mut stack = Vec::with_capacity(3);
    if skip_pos != 0 {
        stack.push(SelectorByteItem::Compound(&complex.head));
        let tail_skip = skip_pos - 1;
        if tail_skip > 0 {
            stack.push(SelectorByteItem::TailSlice(&complex.tail[..tail_skip]));
        }
        if tail_skip + 1 < complex.tail.len() {
            stack.push(SelectorByteItem::TailSlice(&complex.tail[tail_skip + 1..]));
        }
    } else if !complex.tail.is_empty() {
        stack.push(SelectorByteItem::TailSlice(&complex.tail));
    }
    let init = std::mem::size_of::<ComplexSelector>().saturating_add(
        complex
            .tail
            .len()
            .saturating_mul(std::mem::size_of::<(Combinator, CompoundSelector)>()),
    );
    selector_inner_heap_bytes_bounded(stack, init, usize::MAX).unwrap_or(usize::MAX)
}

/// 迭代计算完整克隆一个 `CompoundSelector` 的精确堆字节占用（`O(depth)` 切片游标栈，零调用栈递归）。
pub(crate) fn compound_ast_bytes(comp: &CompoundSelector) -> usize {
    compound_ast_bytes_within(comp, usize::MAX).unwrap_or(usize::MAX)
}

/// 在 `max_bytes` 上限内短路估算 `CompoundSelector` 字节占用；超限时立即返回 `None`。
pub(crate) fn compound_ast_bytes_within(
    comp: &CompoundSelector,
    max_bytes: usize,
) -> Option<usize> {
    selector_inner_heap_bytes_bounded(
        vec![SelectorByteItem::Compound(comp)],
        std::mem::size_of::<CompoundSelector>(),
        max_bytes,
    )
}

/// 仅计算 `comp` 除 `skip_idx` 外其余兄弟简单选择器的克隆字节数（不遍历被替换子树，避免 O(D × N)）。
fn compound_ast_bytes_except_simple(comp: &CompoundSelector, skip_idx: usize) -> usize {
    let mut init = std::mem::size_of::<CompoundSelector>().saturating_add(
        comp.simples
            .len()
            .saturating_mul(std::mem::size_of::<SimpleSelector>()),
    );
    if let Some(el) = &comp.element {
        match el {
            ElementSelector::Tag(s)
            | ElementSelector::AnyNamespaceTag(s)
            | ElementSelector::NoNamespaceTag(s) => init = init.saturating_add(s.len()),
            ElementSelector::Universal
            | ElementSelector::AnyNamespaceUniversal
            | ElementSelector::NoNamespaceUniversal => {}
        }
    }
    let mut stack = Vec::with_capacity(3);
    if skip_idx > 0 {
        stack.push(SelectorByteItem::SimpleSlice(&comp.simples[..skip_idx]));
    }
    if skip_idx + 1 < comp.simples.len() {
        stack.push(SelectorByteItem::SimpleSlice(&comp.simples[skip_idx + 1..]));
    }
    if let Some(pe) = &comp.pseudo_element {
        stack.push(SelectorByteItem::PseudoElem(pe));
    }
    selector_inner_heap_bytes_bounded(stack, init, usize::MAX).unwrap_or(usize::MAX)
}

/// 迭代将复杂选择器剪枝为一组必然满足 `(need_desc, need_anchor)` 的析取复杂选择器（零调用栈递归）。
///
/// 每个输出项均严格保证 `satisfies(complex_always_reach(c, label), need_desc, need_anchor)`；
/// 额外扇出预算耗尽时提前停止继续扇出，绝不回退到未剪枝混合选择器；
/// 每次克隆前先向 `charge` 记账，超限时零污染中止。
fn prune_complex_for_need_budgeted<E>(
    root: &ComplexSelector,
    label: Option<&str>,
    need_desc: bool,
    need_anchor: bool,
    extra_budget: &mut usize,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<Vec<ComplexSelector>, E> {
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

    let reach_table = ReachTable::build(root, label, charge)?;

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
                        let sibling_bytes = complex_ast_bytes_except(complex, cur_pos);
                        for replacement in sub {
                            charge(sibling_bytes)?;
                            out.push(replace_compound_at(complex, cur_pos, replacement));
                        }
                    }
                } else if *pos == 0 {
                    let flags = reach_table.complex_flags(complex);
                    if satisfies(flags.always, *need_desc, *need_anchor) {
                        charge(complex_ast_bytes(complex))?;
                        returned = Some(PruneRes::Complex(vec![(*complex).clone()]));
                        stack.pop();
                        continue;
                    }
                    if !satisfies(flags.may, *need_desc, *need_anchor) {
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
                                charge(compound_ast_bytes_except_simple(comp, s_idx))?;
                                let repl = SimpleSelector::PseudoClass(if *is_where {
                                    PseudoClass::Where(branches)
                                } else {
                                    PseudoClass::Is(branches)
                                });
                                out.push(clone_compound_replacing_simple(comp, s_idx, repl));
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
                                charge(compound_ast_bytes(comp))?;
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
                                let sibling_bytes = compound_ast_bytes_except_simple(comp, s_idx);
                                for h in sub {
                                    charge(sibling_bytes)?;
                                    out.push(clone_compound_replacing_simple(
                                        comp,
                                        s_idx,
                                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(
                                            Box::new(h),
                                        )),
                                    ));
                                }
                            }
                        }
                        (CompChildKind::HostContext, PruneRes::Compound(sub)) => {
                            if sub.is_empty() {
                                if reserved {
                                    *extra_budget += 1;
                                }
                            } else {
                                let sibling_bytes = compound_ast_bytes_except_simple(comp, s_idx);
                                for h in sub {
                                    charge(sibling_bytes)?;
                                    out.push(clone_compound_replacing_simple(
                                        comp,
                                        s_idx,
                                        SimpleSelector::PseudoClass(PseudoClass::HostContext(
                                            Box::new(h),
                                        )),
                                    ));
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                } else if *idx == 0 {
                    let flags = reach_table.compound_flags(comp);
                    if satisfies(flags.always, *need_desc, *need_anchor) {
                        charge(compound_ast_bytes(comp))?;
                        returned = Some(PruneRes::Compound(vec![(*comp).clone()]));
                        stack.pop();
                        continue;
                    }
                    if !satisfies(flags.may, *need_desc, *need_anchor) {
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

    Ok(match returned {
        Some(PruneRes::Complex(v)) => v,
        _ => Vec::new(),
    })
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
    use zenui_css_value_parse::selector::PseudoElement;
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

/// 单源构造规则的后代目标标记与有界剪枝视图，并在每次真实克隆前向 `charge` 精确记账。
///
/// `blob_decode` 在 Phase 1 直接调用本函数并将结果随 `StagedRule` 透传到 Phase 2，
/// 消除启发式估算的双面偏差（既杜绝嵌套/锚点多站点低估 OOM，又避免有效多站点选择器被指数误杀）。
pub(crate) fn build_rule_descendant_filter_budgeted<E>(
    selector: &SelectorList,
    label: Option<&str>,
    charge: &mut impl FnMut(usize) -> Result<(), E>,
) -> Result<(bool, Option<Arc<DescendantSelectorFilter>>), E> {
    let mut any_desc = false;
    let mut all_pure_desc = !selector.selectors.is_empty();
    for complex in &selector.selectors {
        let may_desc = complex_targets_descendants(complex, label);
        let always_desc = may_desc && complex_always_reach(complex, label).0;
        any_desc |= may_desc;
        all_pure_desc &= always_desc;
    }
    if !(any_desc && !all_pure_desc) {
        return Ok((any_desc, None));
    }
    let mut pruned_selectors = Vec::new();
    let mut original_specs = Vec::new();
    let mut extra_budget = MAX_DESCENDANT_FILTER_EXTRA_BRANCHES;
    for complex in &selector.selectors {
        if !complex_targets_descendants(complex, label) {
            continue;
        }
        let orig_spec = CascadeSpecificity::from_css(complex.specificity());
        if complex_always_reach(complex, label).0 {
            charge(
                complex_ast_bytes(complex)
                    .saturating_add(std::mem::size_of::<CascadeSpecificity>()),
            )?;
            pruned_selectors.push(complex.clone());
            original_specs.push(orig_spec);
        } else {
            let sub = prune_complex_for_need_budgeted(
                complex,
                label,
                true,
                false,
                &mut extra_budget,
                charge,
            )?;
            charge(
                sub.len()
                    .saturating_mul(std::mem::size_of::<CascadeSpecificity>()),
            )?;
            for b in sub {
                pruned_selectors.push(b);
                original_specs.push(orig_spec);
            }
        }
    }
    if pruned_selectors.is_empty() {
        Ok((false, None))
    } else {
        charge(std::mem::size_of::<DescendantSelectorFilter>().saturating_add(16))?;
        Ok((
            true,
            Some(Arc::new(DescendantSelectorFilter {
                selector: SelectorList {
                    selectors: pruned_selectors,
                },
                original_specificities: Arc::from(original_specs),
            })),
        ))
    }
}

/// 统一为已排序规则分配稠密序号，并单源计算表级关系依赖、后代目标标记、按分支剪枝视图、
/// 后代 `@container` 合取标记与伪元素 4 位掩码。
#[cfg(feature = "runtime-css")]
pub(crate) fn finalize_compiled_rules(rules: &mut [CompiledRule]) -> FinalizedSheetMeta {
    finalize_compiled_rules_inner(rules, false)
}

/// 复用 Phase 1 已预算构造的后代目标标记与剪枝视图完成表级汇总（供 `blob_decode` Phase 2 调用）。
pub(crate) fn finalize_compiled_rules_with_precomputed_filters(
    rules: &mut [CompiledRule],
) -> FinalizedSheetMeta {
    finalize_compiled_rules_inner(rules, true)
}

fn finalize_compiled_rules_inner(
    rules: &mut [CompiledRule],
    reuse_precomputed_filters: bool,
) -> FinalizedSheetMeta {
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
        if !reuse_precomputed_filters {
            let Ok((rule_targets_desc, filter)) = build_rule_descendant_filter_budgeted(
                &rule.selector,
                rule.label.as_deref(),
                &mut |_| Ok::<(), std::convert::Infallible>(()),
            );
            rule.targets_descendants = rule_targets_desc;
            rule.descendant_filter = filter;
        }
        if rule.targets_descendants {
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
