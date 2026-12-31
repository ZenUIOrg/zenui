//! CSS Nesting Level 1 嵌套选择器展开与预算控制。

use crate::lexer::ParseError;
use crate::selector::{
    AnPlusB, Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass,
    PseudoElement, RelativeSelector, SelectorList, SimpleSelector,
    selector_contains_pseudo_element,
};

enum WalkItem<'a> {
    Complex(&'a ComplexSelector),
    Compound(&'a CompoundSelector),
    PseudoElem(&'a PseudoElement),
}

fn push_pseudo_class_children<'a>(pc: &'a PseudoClass, stack: &mut Vec<WalkItem<'a>>) {
    match pc {
        PseudoClass::Is(list)
        | PseudoClass::Where(list)
        | PseudoClass::Not(list)
        | PseudoClass::NthChildOf(_, list)
        | PseudoClass::NthLastChildOf(_, list) => {
            for c in list {
                stack.push(WalkItem::Complex(c));
            }
        }
        PseudoClass::Has(rels) => {
            for r in rels {
                stack.push(WalkItem::Complex(&r.selector));
            }
        }
        PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
            stack.push(WalkItem::Compound(inner));
        }
        PseudoClass::Hover
        | PseudoClass::Focus
        | PseudoClass::FocusVisible
        | PseudoClass::FocusWithin
        | PseudoClass::Active
        | PseudoClass::Disabled
        | PseudoClass::Enabled
        | PseudoClass::Checked
        | PseudoClass::Indeterminate
        | PseudoClass::PlaceholderShown
        | PseudoClass::Autofill
        | PseudoClass::Optional
        | PseudoClass::Required
        | PseudoClass::Valid
        | PseudoClass::Invalid
        | PseudoClass::UserValid
        | PseudoClass::UserInvalid
        | PseudoClass::InRange
        | PseudoClass::OutOfRange
        | PseudoClass::ReadOnly
        | PseudoClass::ReadWrite
        | PseudoClass::Empty
        | PseudoClass::Target
        | PseudoClass::AnyLink
        | PseudoClass::Link
        | PseudoClass::Visited
        | PseudoClass::Inert
        | PseudoClass::Open
        | PseudoClass::PopoverOpen
        | PseudoClass::Defined
        | PseudoClass::Modal
        | PseudoClass::Fullscreen
        | PseudoClass::Vendor(_)
        | PseudoClass::Default
        | PseudoClass::Scope
        | PseudoClass::Root
        | PseudoClass::Host
        | PseudoClass::FirstChild
        | PseudoClass::LastChild
        | PseudoClass::OnlyChild
        | PseudoClass::FirstOfType
        | PseudoClass::LastOfType
        | PseudoClass::OnlyOfType
        | PseudoClass::NthChild(_)
        | PseudoClass::NthLastChild(_)
        | PseudoClass::NthOfType(_)
        | PseudoClass::NthLastOfType(_)
        | PseudoClass::Dir(_)
        | PseudoClass::Lang(_) => {}
    }
}

/// 迭代判断选择器列表是否含嵌套占位 `&`（公开入口可能接收深层手工构造 AST，必须保持 O(1) 调用栈）。
pub(crate) fn list_has_nesting(list: &SelectorList) -> bool {
    let mut stack: Vec<WalkItem<'_>> = list.selectors.iter().map(WalkItem::Complex).collect();
    while let Some(item) = stack.pop() {
        match item {
            WalkItem::Complex(sel) => {
                stack.push(WalkItem::Compound(&sel.head));
                for (_, comp) in &sel.tail {
                    stack.push(WalkItem::Compound(comp));
                }
            }
            WalkItem::Compound(comp) => {
                if let Some(pe) = &comp.pseudo_element {
                    stack.push(WalkItem::PseudoElem(pe));
                }
                for s in &comp.simples {
                    match s {
                        SimpleSelector::Nesting => return true,
                        SimpleSelector::PseudoClass(pc) => {
                            push_pseudo_class_children(pc, &mut stack)
                        }
                        SimpleSelector::Class(_)
                        | SimpleSelector::Id(_)
                        | SimpleSelector::Attribute(_) => {}
                    }
                }
            }
            WalkItem::PseudoElem(pe) => match pe {
                PseudoElement::Slotted(inner) => stack.push(WalkItem::Compound(inner)),
                PseudoElement::Chained(first, second) => {
                    stack.push(WalkItem::PseudoElem(second));
                    stack.push(WalkItem::PseudoElem(first));
                }
                PseudoElement::Before
                | PseudoElement::After
                | PseudoElement::Placeholder
                | PseudoElement::Selection
                | PseudoElement::Other(_) => {}
            },
        }
    }
    false
}

/// 单条嵌套选择器展开后允许的最大选择器节点预算（含复合选择器、元素选择器、简单选择器与伪元素），
/// 防止 `& &` 指数膨胀与超宽父选择器重复克隆放大。
const MAX_DESUGARED_SELECTOR_NODES: usize = 2048;

/// 单张样式表在嵌套展开、嵌套条件 at-rule 与交错声明分片上的累计选择器节点总预算，
/// 防止超宽父选择器搭配大量兄弟嵌套规则或嵌套 `@media` 线性放大耗尽内存。
pub(crate) const MAX_STYLESHEET_DESUGARED_SELECTOR_NODES: usize = 65_536;

pub(crate) fn spend_sheet_nesting_budget(
    remaining: &mut usize,
    cost: usize,
    offset: usize,
) -> Result<(), ParseError> {
    spend_budget(remaining, cost, offset)
}

pub(crate) fn count_selector_list_nodes(list: &SelectorList) -> usize {
    count_walk_items(list.selectors.iter().map(WalkItem::Complex).collect())
}

fn spend_budget(remaining: &mut usize, cost: usize, offset: usize) -> Result<(), ParseError> {
    if *remaining < cost {
        return Err(ParseError::new(
            "nested selector expansion exceeds maximum node budget",
            offset,
        ));
    }
    *remaining -= cost;
    Ok(())
}

fn count_complex_nodes(sel: &ComplexSelector) -> usize {
    count_walk_items(vec![WalkItem::Complex(sel)])
}

fn count_walk_items(mut stack: Vec<WalkItem<'_>>) -> usize {
    let mut n = 0usize;
    while let Some(item) = stack.pop() {
        match item {
            WalkItem::Complex(sel) => {
                n = n.saturating_add(1);
                stack.push(WalkItem::Compound(&sel.head));
                for (_, comp) in &sel.tail {
                    stack.push(WalkItem::Compound(comp));
                }
            }
            WalkItem::Compound(comp) => {
                n = n.saturating_add(1usize.saturating_add(usize::from(comp.element.is_some())));
                if let Some(pe) = &comp.pseudo_element {
                    stack.push(WalkItem::PseudoElem(pe));
                }
                for s in &comp.simples {
                    n = n.saturating_add(1);
                    match s {
                        SimpleSelector::PseudoClass(pc) => {
                            push_pseudo_class_children(pc, &mut stack);
                        }
                        SimpleSelector::Nesting
                        | SimpleSelector::Class(_)
                        | SimpleSelector::Id(_)
                        | SimpleSelector::Attribute(_) => {}
                    }
                }
            }
            WalkItem::PseudoElem(pe) => {
                n = n.saturating_add(1);
                match pe {
                    PseudoElement::Slotted(inner) => stack.push(WalkItem::Compound(inner)),
                    PseudoElement::Chained(first, second) => {
                        stack.push(WalkItem::PseudoElem(second));
                        stack.push(WalkItem::PseudoElem(first));
                    }
                    PseudoElement::Before
                    | PseudoElement::After
                    | PseudoElement::Placeholder
                    | PseudoElement::Selection
                    | PseudoElement::Other(_) => {}
                }
            }
        }
    }
    n
}

/// 按 CSS Nesting Level 1 将顶层选择器中的 `&` 展开为 `:where(:scope)`（匹配 `:scope` 且特异性为
/// `(0, 0, 0)`，与 Chrome 一致），保证 `ParsedSheet` 产出的最终规则不含未解析的 `SimpleSelector::Nesting`。
pub(crate) fn desugar_top_level_nesting(
    list: SelectorList,
    sheet_remaining: &mut usize,
    offset: usize,
) -> Result<SelectorList, ParseError> {
    if !list_has_nesting(&list) {
        return Ok(list);
    }
    let scope_parent = SelectorList {
        selectors: vec![ComplexSelector {
            head: CompoundSelector {
                element: None,
                simples: vec![SimpleSelector::PseudoClass(PseudoClass::Scope)],
                pseudo_element: None,
            },
            tail: Vec::new(),
        }],
    };
    let scope_cost = count_complex_nodes(&scope_parent.selectors[0]);
    let start_remaining = MAX_DESUGARED_SELECTOR_NODES.min(*sheet_remaining);
    let mut remaining = start_remaining;
    let mut selectors = Vec::with_capacity(list.selectors.len());
    for sel in &list.selectors {
        let mut replaced = false;
        selectors.push(replace_nesting_in_complex(
            sel,
            &scope_parent,
            scope_cost,
            true,
            &mut replaced,
            &mut remaining,
            offset,
        )?);
    }
    *sheet_remaining = sheet_remaining.saturating_sub(start_remaining - remaining);
    Ok(SelectorList { selectors })
}

/// 对独立下沉的单条顶层选择器执行 CSS Nesting Level 1 脱糖与死分支裁剪：
/// 将顶层 `&` 展开为 `:where(:scope)`（特异性 `(0, 0, 0)`），并过滤全部不可匹配的空 `:is()` 分支。
///
/// # Errors
///
/// 展开节点数超出 `MAX_DESUGARED_SELECTOR_NODES` 预算时返回 [`ParseError`]。
pub fn desugar_top_level_selector(list: SelectorList) -> Result<Option<SelectorList>, ParseError> {
    let mut remaining = MAX_DESUGARED_SELECTOR_NODES;
    let desugared = desugar_top_level_nesting(list, &mut remaining, 0)?;
    Ok(filter_live_selector_list(desugared))
}

/// 按 CSS Nesting Level 1 把嵌套相对选择器列表相对父选择器展开：
/// - 按 `:is()` 宽容列表语义过滤掉含伪元素的父选择器（伪元素不能出现在 `:is(...)` 中）；
/// - 即使所有父选择器均含伪元素（`effective_parent` 为空列表 `:is()`），仍保留展开后的
///   中间选择器（如 `:is() #id1`、`:is():is(.mid)`、`:is() > .child`），使更深层的
///   `:not(&)` / `:is(&, …)` 继承准确的中间特异性；不可匹配的顶层分支仅在规则产出与
///   hook 收集阶段由 [`live_selector_list`] 裁剪；
/// - 若分支带前导组合符（`>` / `+` / `~`），先替换内部 `&`，再总是前置 `:is(<parent>) <comb>`；
/// - 否则若分支含 `&`，每处 `&` 替换为 `:is(<parent>)`（保留最大特异性）；
/// - 否则作为隐式后代选择器前置 `:is(<parent>) `。
pub(crate) fn desugar_nested_selector_list(
    parent: &SelectorList,
    nested: &[RelativeSelector],
    sheet_remaining: &mut usize,
    offset: usize,
) -> Result<Option<SelectorList>, ParseError> {
    let effective_selectors: Vec<ComplexSelector> = parent
        .selectors
        .iter()
        .filter(|sel| !selector_contains_pseudo_element(sel))
        .cloned()
        .collect();
    let effective_parent = SelectorList {
        selectors: effective_selectors,
    };
    let parent_cost = count_selector_list_nodes(&effective_parent);
    let start_remaining = MAX_DESUGARED_SELECTOR_NODES.min(*sheet_remaining);
    let mut remaining = start_remaining;
    let mut selectors = Vec::with_capacity(nested.len());
    for rel in nested {
        let mut replaced = false;
        let mut desugared = replace_nesting_in_complex(
            &rel.selector,
            &effective_parent,
            parent_cost,
            false,
            &mut replaced,
            &mut remaining,
            offset,
        )?;
        let empty_comp = || CompoundSelector {
            element: None,
            simples: Vec::new(),
            pseudo_element: None,
        };
        if let Some(leading_comb) = rel.leading {
            spend_budget(&mut remaining, parent_cost.max(1), offset)?;
            let mut tail = Vec::with_capacity(desugared.tail.len() + 1);
            tail.push((
                leading_comb,
                std::mem::replace(&mut desugared.head, empty_comp()),
            ));
            tail.append(&mut desugared.tail);
            selectors.push(ComplexSelector {
                head: CompoundSelector {
                    element: None,
                    simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(
                        effective_parent.selectors.clone(),
                    ))],
                    pseudo_element: None,
                },
                tail,
            });
        } else if replaced {
            selectors.push(desugared);
        } else {
            spend_budget(&mut remaining, parent_cost.max(1), offset)?;
            let mut tail = Vec::with_capacity(desugared.tail.len() + 1);
            tail.push((
                Combinator::Descendant,
                std::mem::replace(&mut desugared.head, empty_comp()),
            ));
            tail.append(&mut desugared.tail);
            selectors.push(ComplexSelector {
                head: CompoundSelector {
                    element: None,
                    simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(
                        effective_parent.selectors.clone(),
                    ))],
                    pseudo_element: None,
                },
                tail,
            });
        }
    }
    *sheet_remaining = sheet_remaining.saturating_sub(start_remaining - remaining);
    if selectors.is_empty() {
        Ok(None)
    } else {
        Ok(Some(SelectorList { selectors }))
    }
}

/// 判定单个复杂选择器是否因顶层含不可匹配的空 `:is()`/`:where()`（含嵌套空列表）而恒不匹配。
///
/// `:not(:is() #id1)` 等处于否定内的空列表结果恒为活分支，返回 `false`；
/// 使用显式堆帧后序求值，保证深层手工构造 AST 不溢出调用栈。
pub(crate) fn is_dead_complex_selector(sel: &ComplexSelector) -> bool {
    enum DeadStep<'a> {
        EvalComplex(&'a ComplexSelector),
        EvalCompound(&'a CompoundSelector),
        ReduceAny(usize),
        ReduceAll(usize),
    }

    let mut steps = vec![DeadStep::EvalComplex(sel)];
    let mut results: Vec<bool> = Vec::new();
    while let Some(step) = steps.pop() {
        match step {
            DeadStep::EvalComplex(c) => {
                steps.push(DeadStep::ReduceAny(1 + c.tail.len()));
                steps.push(DeadStep::EvalCompound(&c.head));
                for (_, comp) in &c.tail {
                    steps.push(DeadStep::EvalCompound(comp));
                }
            }
            DeadStep::EvalCompound(comp) => {
                let mut empty_dead = false;
                let mut group_count = 0usize;
                for s in &comp.simples {
                    match s {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list)
                            | PseudoClass::Where(list)
                            | PseudoClass::NthChildOf(_, list)
                            | PseudoClass::NthLastChildOf(_, list),
                        ) => {
                            if list.is_empty() {
                                empty_dead = true;
                                break;
                            }
                            group_count += 1;
                        }
                        SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                            if rels.is_empty() {
                                empty_dead = true;
                                break;
                            }
                            group_count += 1;
                        }
                        _ => {}
                    }
                }
                if empty_dead {
                    results.push(true);
                    continue;
                }
                if group_count == 0 {
                    results.push(false);
                    continue;
                }
                steps.push(DeadStep::ReduceAny(group_count));
                for s in &comp.simples {
                    match s {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list)
                            | PseudoClass::Where(list)
                            | PseudoClass::NthChildOf(_, list)
                            | PseudoClass::NthLastChildOf(_, list),
                        ) => {
                            steps.push(DeadStep::ReduceAll(list.len()));
                            for sub in list {
                                steps.push(DeadStep::EvalComplex(sub));
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                            steps.push(DeadStep::ReduceAll(rels.len()));
                            for rel in rels {
                                steps.push(DeadStep::EvalComplex(&rel.selector));
                            }
                        }
                        _ => {}
                    }
                }
            }
            DeadStep::ReduceAny(n) => {
                let start = results.len() - n;
                let val = results.drain(start..).any(|b| b);
                results.push(val);
            }
            DeadStep::ReduceAll(n) => {
                let start = results.len() - n;
                let val = results.drain(start..).all(|b| b);
                results.push(val);
            }
        }
    }
    results.pop().unwrap_or(false)
}

fn filter_live_selector_list(list: SelectorList) -> Option<SelectorList> {
    let selectors: Vec<ComplexSelector> = list
        .selectors
        .into_iter()
        .filter(|sel| !is_dead_complex_selector(sel))
        .collect();
    if selectors.is_empty() {
        None
    } else {
        Some(SelectorList { selectors })
    }
}

/// 过滤掉选择器列表中因空 `:is()`/`:where()` 而恒不匹配的分支；若全为空则返回 `None`。
pub(crate) fn live_selector_list(list: &SelectorList) -> Option<SelectorList> {
    let selectors: Vec<ComplexSelector> = list
        .selectors
        .iter()
        .filter(|sel| !is_dead_complex_selector(sel))
        .cloned()
        .collect();
    if selectors.is_empty() {
        None
    } else {
        Some(SelectorList { selectors })
    }
}

#[derive(Clone, Copy)]
enum PseudoListKind {
    Is,
    Where,
    Not,
    NthChildOf(AnPlusB),
    NthLastChildOf(AnPlusB),
}

enum ReplaceFrame<'a> {
    EnterComplex(&'a ComplexSelector),
    FinishComplex {
        tail_combs: Vec<Combinator>,
    },
    EnterCompound(&'a CompoundSelector),
    FinishCompound {
        element: Option<ElementSelector>,
        simple_count: usize,
        has_pseudo_element: bool,
    },
    EnterSimple(&'a SimpleSelector),
    FinishPseudoList {
        kind: PseudoListKind,
        len: usize,
    },
    FinishHas {
        leadings: Vec<Option<Combinator>>,
    },
    FinishHost {
        context: bool,
    },
    EnterPseudoElem(&'a PseudoElement),
    FinishSlotted,
    FinishChained,
}

fn replace_nesting_in_complex(
    sel: &ComplexSelector,
    parent: &SelectorList,
    parent_cost: usize,
    use_where: bool,
    replaced: &mut bool,
    remaining: &mut usize,
    offset: usize,
) -> Result<ComplexSelector, ParseError> {
    let mut frames = vec![ReplaceFrame::EnterComplex(sel)];
    let mut complex_vals: Vec<ComplexSelector> = Vec::new();
    let mut compound_vals: Vec<CompoundSelector> = Vec::new();
    let mut simple_vals: Vec<SimpleSelector> = Vec::new();
    let mut pe_vals: Vec<PseudoElement> = Vec::new();

    while let Some(frame) = frames.pop() {
        match frame {
            ReplaceFrame::EnterComplex(c) => {
                let tail_combs = c.tail.iter().map(|(comb, _)| *comb).collect();
                frames.push(ReplaceFrame::FinishComplex { tail_combs });
                for (_, comp) in c.tail.iter().rev() {
                    frames.push(ReplaceFrame::EnterCompound(comp));
                }
                frames.push(ReplaceFrame::EnterCompound(&c.head));
            }
            ReplaceFrame::FinishComplex { tail_combs } => {
                let start = compound_vals.len() - (1 + tail_combs.len());
                let mut drained = compound_vals.drain(start..);
                let head = drained.next().expect("complex head compound pushed");
                let tail = tail_combs.into_iter().zip(drained).collect();
                complex_vals.push(ComplexSelector { head, tail });
            }
            ReplaceFrame::EnterCompound(comp) => {
                spend_budget(
                    remaining,
                    1usize.saturating_add(usize::from(comp.element.is_some())),
                    offset,
                )?;
                frames.push(ReplaceFrame::FinishCompound {
                    element: comp.element.clone(),
                    simple_count: comp.simples.len(),
                    has_pseudo_element: comp.pseudo_element.is_some(),
                });
                if let Some(pe) = &comp.pseudo_element {
                    frames.push(ReplaceFrame::EnterPseudoElem(pe));
                }
                for s in comp.simples.iter().rev() {
                    frames.push(ReplaceFrame::EnterSimple(s));
                }
            }
            ReplaceFrame::FinishCompound {
                element,
                simple_count,
                has_pseudo_element,
            } => {
                let start = simple_vals.len() - simple_count;
                let simples = simple_vals.drain(start..).collect();
                let pseudo_element = if has_pseudo_element {
                    Some(pe_vals.pop().expect("compound pseudo-element pushed"))
                } else {
                    None
                };
                compound_vals.push(CompoundSelector {
                    element,
                    simples,
                    pseudo_element,
                });
            }
            ReplaceFrame::EnterSimple(s) => {
                if !matches!(s, SimpleSelector::Nesting) {
                    spend_budget(remaining, 1, offset)?;
                }
                match s {
                    SimpleSelector::Nesting => {
                        spend_budget(remaining, parent_cost.max(1), offset)?;
                        *replaced = true;
                        let pc = if use_where {
                            PseudoClass::Where(parent.selectors.clone())
                        } else {
                            PseudoClass::Is(parent.selectors.clone())
                        };
                        simple_vals.push(SimpleSelector::PseudoClass(pc));
                    }
                    SimpleSelector::PseudoClass(PseudoClass::Is(list)) => {
                        frames.push(ReplaceFrame::FinishPseudoList {
                            kind: PseudoListKind::Is,
                            len: list.len(),
                        });
                        for c in list.iter().rev() {
                            frames.push(ReplaceFrame::EnterComplex(c));
                        }
                    }
                    SimpleSelector::PseudoClass(PseudoClass::Where(list)) => {
                        frames.push(ReplaceFrame::FinishPseudoList {
                            kind: PseudoListKind::Where,
                            len: list.len(),
                        });
                        for c in list.iter().rev() {
                            frames.push(ReplaceFrame::EnterComplex(c));
                        }
                    }
                    SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                        frames.push(ReplaceFrame::FinishPseudoList {
                            kind: PseudoListKind::Not,
                            len: list.len(),
                        });
                        for c in list.iter().rev() {
                            frames.push(ReplaceFrame::EnterComplex(c));
                        }
                    }
                    SimpleSelector::PseudoClass(PseudoClass::NthChildOf(ab, list)) => {
                        frames.push(ReplaceFrame::FinishPseudoList {
                            kind: PseudoListKind::NthChildOf(*ab),
                            len: list.len(),
                        });
                        for c in list.iter().rev() {
                            frames.push(ReplaceFrame::EnterComplex(c));
                        }
                    }
                    SimpleSelector::PseudoClass(PseudoClass::NthLastChildOf(ab, list)) => {
                        frames.push(ReplaceFrame::FinishPseudoList {
                            kind: PseudoListKind::NthLastChildOf(*ab),
                            len: list.len(),
                        });
                        for c in list.iter().rev() {
                            frames.push(ReplaceFrame::EnterComplex(c));
                        }
                    }
                    SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                        let leadings = rels.iter().map(|r| r.leading).collect();
                        frames.push(ReplaceFrame::FinishHas { leadings });
                        for rel in rels.iter().rev() {
                            frames.push(ReplaceFrame::EnterComplex(&rel.selector));
                        }
                    }
                    SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                        frames.push(ReplaceFrame::FinishHost { context: false });
                        frames.push(ReplaceFrame::EnterCompound(inner));
                    }
                    SimpleSelector::PseudoClass(PseudoClass::HostContext(inner)) => {
                        frames.push(ReplaceFrame::FinishHost { context: true });
                        frames.push(ReplaceFrame::EnterCompound(inner));
                    }
                    other => simple_vals.push(other.clone()),
                }
            }
            ReplaceFrame::FinishPseudoList { kind, len } => {
                let start = complex_vals.len() - len;
                let list: Vec<ComplexSelector> = complex_vals.drain(start..).collect();
                let pc = match kind {
                    PseudoListKind::Is => PseudoClass::Is(list),
                    PseudoListKind::Where => PseudoClass::Where(list),
                    PseudoListKind::Not => PseudoClass::Not(list),
                    PseudoListKind::NthChildOf(ab) => PseudoClass::NthChildOf(ab, list),
                    PseudoListKind::NthLastChildOf(ab) => PseudoClass::NthLastChildOf(ab, list),
                };
                simple_vals.push(SimpleSelector::PseudoClass(pc));
            }
            ReplaceFrame::FinishHas { leadings } => {
                let start = complex_vals.len() - leadings.len();
                let rels = leadings
                    .into_iter()
                    .zip(complex_vals.drain(start..))
                    .map(|(leading, selector)| RelativeSelector { leading, selector })
                    .collect();
                simple_vals.push(SimpleSelector::PseudoClass(PseudoClass::Has(rels)));
            }
            ReplaceFrame::FinishHost { context } => {
                let inner = Box::new(compound_vals.pop().expect("host inner compound pushed"));
                let pc = if context {
                    PseudoClass::HostContext(inner)
                } else {
                    PseudoClass::HostSelector(inner)
                };
                simple_vals.push(SimpleSelector::PseudoClass(pc));
            }
            ReplaceFrame::EnterPseudoElem(pe) => {
                spend_budget(remaining, 1, offset)?;
                match pe {
                    PseudoElement::Slotted(inner) => {
                        frames.push(ReplaceFrame::FinishSlotted);
                        frames.push(ReplaceFrame::EnterCompound(inner));
                    }
                    PseudoElement::Chained(first, second) => {
                        frames.push(ReplaceFrame::FinishChained);
                        frames.push(ReplaceFrame::EnterPseudoElem(second));
                        frames.push(ReplaceFrame::EnterPseudoElem(first));
                    }
                    other => pe_vals.push(other.clone()),
                }
            }
            ReplaceFrame::FinishSlotted => {
                let inner = Box::new(compound_vals.pop().expect("slotted inner compound pushed"));
                pe_vals.push(PseudoElement::Slotted(inner));
            }
            ReplaceFrame::FinishChained => {
                let second = Box::new(pe_vals.pop().expect("chained second pseudo-element pushed"));
                let first = Box::new(pe_vals.pop().expect("chained first pseudo-element pushed"));
                pe_vals.push(PseudoElement::Chained(first, second));
            }
        }
    }
    Ok(complex_vals.pop().expect("root complex selector produced"))
}

#[cfg(test)]
mod tests {
    use crate::parser::{ParsedRule, parse_stylesheet};
    use crate::selector::{
        ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SelectorProfile,
        SimpleSelector, selector_contains_pseudo_element,
    };

    fn is_clause_has_pseudo_element(list: &[ComplexSelector]) -> bool {
        list.iter()
            .any(|sel| selector_contains_pseudo_element(sel) || complex_has_nested_pe_in_is(sel))
    }

    fn pseudo_element_has_nested_pe_in_is(pe: &crate::selector::PseudoElement) -> bool {
        match pe {
            crate::selector::PseudoElement::Slotted(inner) => compound_has_nested_pe_in_is(inner),
            crate::selector::PseudoElement::Chained(first, second) => {
                pseudo_element_has_nested_pe_in_is(first)
                    || pseudo_element_has_nested_pe_in_is(second)
            }
            _ => false,
        }
    }

    fn compound_has_nested_pe_in_is(comp: &CompoundSelector) -> bool {
        if comp
            .pseudo_element
            .as_ref()
            .is_some_and(pseudo_element_has_nested_pe_in_is)
        {
            return true;
        }
        comp.simples.iter().any(|s| match s {
            SimpleSelector::PseudoClass(
                PseudoClass::Is(list)
                | PseudoClass::Where(list)
                | PseudoClass::Not(list)
                | PseudoClass::NthChildOf(_, list)
                | PseudoClass::NthLastChildOf(_, list),
            ) => is_clause_has_pseudo_element(list),
            SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => rels.iter().any(|r| {
                selector_contains_pseudo_element(&r.selector)
                    || complex_has_nested_pe_in_is(&r.selector)
            }),
            SimpleSelector::PseudoClass(
                PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner),
            ) => compound_has_nested_pe_in_is(inner),
            _ => false,
        })
    }

    fn complex_has_nested_pe_in_is(sel: &ComplexSelector) -> bool {
        compound_has_nested_pe_in_is(&sel.head)
            || sel
                .tail
                .iter()
                .any(|(_, c)| compound_has_nested_pe_in_is(c))
    }

    fn list_has_invalid_is_pseudo_element(list: &SelectorList) -> bool {
        list.selectors.iter().any(complex_has_nested_pe_in_is)
    }

    #[test]
    fn pseudo_element_parents_filter_forgivingly_and_drop_dead_nested_style_rules() {
        // 1. 纯伪元素父选择器下的嵌套样式规则不产出无效 `:is(.a::before)` 规则，也不收集死规则 hooks。
        for css in [
            ".a::before { color: blue; .b { color: red; } }",
            ".a::before { color: blue; &.b { color: red; } }",
            ".a::before { color: blue; > .b { color: red; } }",
        ] {
            let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
                .unwrap_or_else(|e| panic!("`{css}` should parse: {e}"));
            assert_eq!(
                sheet.rules.len(),
                1,
                "dead nested rule in `{css}` must be ignored"
            );
            assert_eq!(sheet.hooks, vec!["a"]);
            let ParsedRule::Style {
                selector,
                declarations,
                ..
            } = &sheet.rules[0]
            else {
                panic!("expected parent style rule");
            };
            assert!(!list_has_invalid_is_pseudo_element(selector));
            assert_eq!(declarations.len(), 1);
            assert_eq!(declarations[0].property, "color");
        }

        // 2. 混合父选择器列表 `.a, .b::after { .c { color: red; } }` 按 `:is()` 宽容语义保留 `.a`，
        //    过滤掉 `.b::after`，使产出的 `:is(.a) .c` 不含非法伪元素且与 Chrome 158 匹配行为一致。
        let mixed = parse_stylesheet(
            ".a, .b::after { .c { color: red; } }",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert_eq!(mixed.rules.len(), 1);
        let ParsedRule::Style { selector, .. } = &mixed.rules[0] else {
            panic!("expected style rule");
        };
        assert!(!list_has_invalid_is_pseudo_element(selector));
        let SimpleSelector::PseudoClass(PseudoClass::Is(inner)) =
            &selector.selectors[0].head.simples[0]
        else {
            panic!("expected desugared `:is(...)` head");
        };
        assert_eq!(inner.len(), 1);
        assert_eq!(
            inner[0].head.simples,
            vec![SimpleSelector::Class("a".to_owned())]
        );

        // 3. 伪元素父选择器下的嵌套条件规则声明（`@media`）保留父伪元素，而其中的嵌套样式规则仍按宽容规则过滤。
        let pe_media = parse_stylesheet(
            ".a::before { content: \"hi\"; @media (width >= 1px) { color: red; .b { color: blue; } } }",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert_eq!(pe_media.rules.len(), 2);
        assert_eq!(pe_media.hooks, vec!["a"]);
        for rule in &pe_media.rules {
            let ParsedRule::Style { selector, .. } = rule else {
                panic!("expected style rule");
            };
            assert!(!list_has_invalid_is_pseudo_element(selector));
            assert!(selector_contains_pseudo_element(&selector.selectors[0]));
        }
    }

    #[test]
    fn top_level_non_nesting_selector_lists_bypass_expansion_budget() {
        // 含 600 个顶层类选择器但不含 `&` 的列表走快速路径，不触发嵌套节点预算上限。
        let many = (0..600)
            .map(|i| format!(".c{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let css = format!("{many} {{ color: red; }}");
        let sheet = parse_stylesheet(&css, SelectorProfile::FullCascade).unwrap();
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.hooks.len(), 600);
    }

    #[test]
    fn top_level_and_nested_scoping_selectors_desugar_and_enforce_node_budget() {
        for css in [
            ":host(&) { color: red; }",
            ":host-context(&) { color: red; }",
            "::slotted(&) { color: red; }",
            "::slotted(&)::before { color: red; }",
        ] {
            let sheet = parse_stylesheet(css, SelectorProfile::FullCascade)
                .unwrap_or_else(|e| panic!("`{css}` should parse: {e}"));
            assert_eq!(sheet.rules.len(), 1, "`{css}` should emit one rule");
            let ParsedRule::Style { selector, .. } = &sheet.rules[0] else {
                panic!("expected style rule for `{css}`");
            };
            assert!(
                !super::list_has_nesting(selector),
                "`{css}` must not leak unresolved `&`"
            );
        }

        // 嵌套 `:host(&&&&)` / `:host-context(&&&&)` 及叶节点 `::slotted(&&&&)` 指数级展开受 `MAX_DESUGARED_SELECTOR_NODES` 硬预算截断，防止 OOM。
        let host_bomb = ".a { :host(&&&&) { :host(&&&&) { :host(&&&&) { :host(&&&&) { :host(&&&&) { color: red; } } } } } }";
        let host_ctx_bomb = ".a { :host-context(&&&&) { :host-context(&&&&) { :host-context(&&&&) { :host-context(&&&&) { :host-context(&&&&) { color: red; } } } } } }";
        let slotted_leaf_bomb = ".a { :host(&&&&) { :host(&&&&) { :host(&&&&) { :host(&&&&) { ::slotted(&&&&) { color: red; } } } } } }";
        let wide_parent = ".a".repeat(10_000);
        let wide_parent_bomb = format!("{wide_parent} {{ {} {{ color: red; }} }}", "&".repeat(500));
        for bomb in [
            host_bomb,
            host_ctx_bomb,
            slotted_leaf_bomb,
            wide_parent_bomb.as_str(),
        ] {
            let err = parse_stylesheet(bomb, SelectorProfile::FullCascade)
                .expect_err("exponential or wide-parent nesting must hit node budget");
            assert!(
                err.message().contains("maximum node budget"),
                "unexpected error for `{bomb}`: {}",
                err.message()
            );
        }
    }

    #[test]
    fn stylesheet_wide_nesting_budget_caps_sibling_conditional_and_interleaved_cloning() {
        let wide_parent = ".a".repeat(1_000);

        // 1. 同一宽父规则下的大量兄弟嵌套子规则共用整表预算，避免重复克隆放大。
        let mut sibling_css = format!("{wide_parent} {{\n");
        for i in 0..200 {
            sibling_css.push_str(&format!("  .b{i} {{ color: red; }}\n"));
        }
        sibling_css.push('}');

        // 2. 宽父规则下的大量嵌套 `@media` 条件块同样消耗整表预算。
        let mut media_css = format!("{wide_parent} {{\n");
        for _ in 0..200 {
            media_css.push_str("  @media all { color: red; }\n");
        }
        media_css.push('}');

        // 3. 宽父规则内声明与嵌套规则交替切分多次刷新父声明同样受整表预算约束。
        let mut interleaved_css = format!("{wide_parent} {{\n");
        for i in 0..200 {
            interleaved_css.push_str(&format!("  color: red; .c{i} {{ opacity: 1; }}\n"));
        }
        interleaved_css.push('}');

        for (label, css) in [
            ("sibling nested rules", sibling_css.as_str()),
            ("nested media rules", media_css.as_str()),
            ("interleaved declarations", interleaved_css.as_str()),
        ] {
            let err = parse_stylesheet(css, SelectorProfile::FullCascade)
                .expect_err(&format!("{label} must hit stylesheet-wide node budget"));
            assert!(
                err.message().contains("maximum node budget"),
                "unexpected error for {label}: {}",
                err.message()
            );
        }

        // 4. 非嵌套顶层规则不消耗嵌套展开预算。
        let mut flat_css = String::new();
        for i in 0..80 {
            flat_css.push_str(&format!("{wide_parent}.f{i} {{ color: red; }}\n"));
        }
        let flat_sheet = parse_stylesheet(&flat_css, SelectorProfile::FullCascade)
            .expect("flat top-level rules must not consume nesting budget");
        assert_eq!(flat_sheet.rules.len(), 80);

        // 5. 纯伪元素父规则下的 `:is(&, .b)` 与 `:not(&)` 按 CSS Nesting 1 保留（`&` 化为空 `:is()`），
        //    而隐式后代 `.b`、裸 `&.b` 与前导组合符 `> .b` 仍按死规则丢弃。
        let pe_nested = parse_stylesheet(
            ".a::before { :is(&, .b) { color: red; } :not(&) { opacity: 0.5; } .dead { z-index: 1; } &.dead2 { z-index: 2; } > .dead3 { z-index: 3; } }",
            SelectorProfile::FullCascade,
        )
        .expect("parse pseudo-element parent with :is(&, .b) and :not(&)");
        assert_eq!(
            pe_nested.rules.len(),
            2,
            "only `:is(&, .b)` and `:not(&)` survive under pseudo-element-only parent"
        );
        for rule in &pe_nested.rules {
            let ParsedRule::Style { selector, .. } = rule else {
                panic!("expected style rule");
            };
            assert!(!super::list_has_nesting(selector));
        }
    }
}
