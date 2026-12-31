//! 互递归选择器 AST（[`ComplexSelector`]、[`CompoundSelector`]、[`PseudoClass`]、[`PseudoElement`]）的
//! 迭代式标准 trait 实现、特异性计算与 class hook 收集。
//!
//! 选择器 AST 在 `:is()`/`:not()`/`:where()`/`:has()`/`:nth-child(... of S)`/`:host(...)`/
//! `::slotted(...)`/`::a::b` 上相互递归；统一改用显式堆工作栈，避免手工构造深树触发调用栈溢出。

use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};

use crate::selector::{
    AnPlusB, Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass,
    PseudoElement, RelativeSelector, SimpleSelector, Specificity,
};

enum DropSel {
    Complex(ComplexSelector),
    Compound(CompoundSelector),
    Pseudo(PseudoClass),
    Elem(PseudoElement),
}

fn push_drop_complex(stack: &mut Vec<DropSel>, sel: &mut ComplexSelector) {
    let head = std::mem::replace(&mut sel.head, empty_compound());
    stack.push(DropSel::Compound(head));
    for (_, compound) in sel.tail.drain(..) {
        stack.push(DropSel::Compound(compound));
    }
}

fn push_drop_compound(stack: &mut Vec<DropSel>, comp: &mut CompoundSelector) {
    for simple in comp.simples.drain(..) {
        if let SimpleSelector::PseudoClass(p) = simple {
            stack.push(DropSel::Pseudo(p));
        }
    }
    if let Some(pe) = comp.pseudo_element.take() {
        stack.push(DropSel::Elem(pe));
    }
}

fn push_drop_pseudo(stack: &mut Vec<DropSel>, pseudo: &mut PseudoClass) {
    match pseudo {
        PseudoClass::NthChildOf(_, list)
        | PseudoClass::NthLastChildOf(_, list)
        | PseudoClass::Not(list)
        | PseudoClass::Is(list)
        | PseudoClass::Where(list) => {
            for s in list.drain(..) {
                stack.push(DropSel::Complex(s));
            }
        }
        PseudoClass::Has(list) => {
            for rel in list.drain(..) {
                stack.push(DropSel::Complex(rel.selector));
            }
        }
        PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
            let owned = std::mem::replace(inner.as_mut(), empty_compound());
            stack.push(DropSel::Compound(owned));
        }
        _ => {}
    }
}

fn push_drop_elem(stack: &mut Vec<DropSel>, pe: &mut PseudoElement) {
    match pe {
        PseudoElement::Slotted(inner) => {
            let owned = std::mem::replace(inner.as_mut(), empty_compound());
            stack.push(DropSel::Compound(owned));
        }
        PseudoElement::Chained(a, b) => {
            let oa = std::mem::replace(a.as_mut(), PseudoElement::Before);
            let ob = std::mem::replace(b.as_mut(), PseudoElement::Before);
            stack.push(DropSel::Elem(oa));
            stack.push(DropSel::Elem(ob));
        }
        _ => {}
    }
}

fn empty_compound() -> CompoundSelector {
    CompoundSelector {
        element: None,
        simples: Vec::new(),
        pseudo_element: None,
    }
}

fn drain_drop_sel(mut stack: Vec<DropSel>) {
    while let Some(mut item) = stack.pop() {
        match &mut item {
            DropSel::Complex(s) => push_drop_complex(&mut stack, s),
            DropSel::Compound(c) => push_drop_compound(&mut stack, c),
            DropSel::Pseudo(p) => push_drop_pseudo(&mut stack, p),
            DropSel::Elem(e) => push_drop_elem(&mut stack, e),
        }
    }
}

impl Drop for ComplexSelector {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        push_drop_complex(&mut stack, self);
        drain_drop_sel(stack);
    }
}

impl Drop for CompoundSelector {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        push_drop_compound(&mut stack, self);
        drain_drop_sel(stack);
    }
}

impl Drop for PseudoClass {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        push_drop_pseudo(&mut stack, self);
        drain_drop_sel(stack);
    }
}

impl Drop for PseudoElement {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        push_drop_elem(&mut stack, self);
        drain_drop_sel(stack);
    }
}

enum CloneFrame<'a> {
    Complex(&'a ComplexSelector),
    Compound(&'a CompoundSelector),
    Pseudo(&'a PseudoClass),
    Elem(&'a PseudoElement),
    BuildComplex(Vec<Combinator>),
    BuildCompound {
        element: Option<ElementSelector>,
        slots: Vec<Option<SimpleSelector>>,
        has_pe: bool,
    },
    BuildPseudoList {
        kind: u8,
        ab: Option<AnPlusB>,
        len: usize,
    },
    BuildPseudoHas(Vec<Option<Combinator>>),
    BuildPseudoHost(bool),
    BuildElemSlotted,
    BuildElemChained,
}

fn clone_non_recursive_pseudo(p: &PseudoClass) -> Option<PseudoClass> {
    Some(match p {
        PseudoClass::Hover => PseudoClass::Hover,
        PseudoClass::Focus => PseudoClass::Focus,
        PseudoClass::FocusVisible => PseudoClass::FocusVisible,
        PseudoClass::FocusWithin => PseudoClass::FocusWithin,
        PseudoClass::Active => PseudoClass::Active,
        PseudoClass::Disabled => PseudoClass::Disabled,
        PseudoClass::Enabled => PseudoClass::Enabled,
        PseudoClass::Checked => PseudoClass::Checked,
        PseudoClass::Indeterminate => PseudoClass::Indeterminate,
        PseudoClass::PlaceholderShown => PseudoClass::PlaceholderShown,
        PseudoClass::Autofill => PseudoClass::Autofill,
        PseudoClass::Optional => PseudoClass::Optional,
        PseudoClass::Required => PseudoClass::Required,
        PseudoClass::Valid => PseudoClass::Valid,
        PseudoClass::Invalid => PseudoClass::Invalid,
        PseudoClass::UserValid => PseudoClass::UserValid,
        PseudoClass::UserInvalid => PseudoClass::UserInvalid,
        PseudoClass::InRange => PseudoClass::InRange,
        PseudoClass::OutOfRange => PseudoClass::OutOfRange,
        PseudoClass::ReadOnly => PseudoClass::ReadOnly,
        PseudoClass::ReadWrite => PseudoClass::ReadWrite,
        PseudoClass::Empty => PseudoClass::Empty,
        PseudoClass::Target => PseudoClass::Target,
        PseudoClass::AnyLink => PseudoClass::AnyLink,
        PseudoClass::Link => PseudoClass::Link,
        PseudoClass::Visited => PseudoClass::Visited,
        PseudoClass::Inert => PseudoClass::Inert,
        PseudoClass::Open => PseudoClass::Open,
        PseudoClass::PopoverOpen => PseudoClass::PopoverOpen,
        PseudoClass::Defined => PseudoClass::Defined,
        PseudoClass::Modal => PseudoClass::Modal,
        PseudoClass::Fullscreen => PseudoClass::Fullscreen,
        PseudoClass::Vendor(s) => PseudoClass::Vendor(s.clone()),
        PseudoClass::Default => PseudoClass::Default,
        PseudoClass::Scope => PseudoClass::Scope,
        PseudoClass::Root => PseudoClass::Root,
        PseudoClass::Host => PseudoClass::Host,
        PseudoClass::FirstChild => PseudoClass::FirstChild,
        PseudoClass::LastChild => PseudoClass::LastChild,
        PseudoClass::OnlyChild => PseudoClass::OnlyChild,
        PseudoClass::FirstOfType => PseudoClass::FirstOfType,
        PseudoClass::LastOfType => PseudoClass::LastOfType,
        PseudoClass::OnlyOfType => PseudoClass::OnlyOfType,
        PseudoClass::NthChild(ab) => PseudoClass::NthChild(*ab),
        PseudoClass::NthLastChild(ab) => PseudoClass::NthLastChild(*ab),
        PseudoClass::NthOfType(ab) => PseudoClass::NthOfType(*ab),
        PseudoClass::NthLastOfType(ab) => PseudoClass::NthLastOfType(*ab),
        PseudoClass::Dir(d) => PseudoClass::Dir(*d),
        PseudoClass::Lang(v) => PseudoClass::Lang(v.clone()),
        _ => return None,
    })
}

fn run_clone_sel(
    initial: CloneFrame<'_>,
) -> (
    Vec<ComplexSelector>,
    Vec<CompoundSelector>,
    Vec<PseudoClass>,
    Vec<PseudoElement>,
) {
    let mut frames = vec![initial];
    let mut complexes = Vec::new();
    let mut compounds = Vec::new();
    let mut pseudos = Vec::new();
    let mut elems = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            CloneFrame::Complex(sel) => {
                let combs: Vec<Combinator> = sel.tail.iter().map(|(c, _)| *c).collect();
                frames.push(CloneFrame::BuildComplex(combs));
                for (_, comp) in sel.tail.iter().rev() {
                    frames.push(CloneFrame::Compound(comp));
                }
                frames.push(CloneFrame::Compound(&sel.head));
            }
            CloneFrame::Compound(comp) => {
                let mut slots = Vec::with_capacity(comp.simples.len());
                for simple in &comp.simples {
                    match simple {
                        SimpleSelector::PseudoClass(_) => slots.push(None),
                        SimpleSelector::Nesting => slots.push(Some(SimpleSelector::Nesting)),
                        SimpleSelector::Class(s) => {
                            slots.push(Some(SimpleSelector::Class(s.clone())));
                        }
                        SimpleSelector::Id(s) => slots.push(Some(SimpleSelector::Id(s.clone()))),
                        SimpleSelector::Attribute(a) => {
                            slots.push(Some(SimpleSelector::Attribute(a.clone())));
                        }
                    }
                }
                frames.push(CloneFrame::BuildCompound {
                    element: comp.element.clone(),
                    slots,
                    has_pe: comp.pseudo_element.is_some(),
                });
                if let Some(pe) = &comp.pseudo_element {
                    frames.push(CloneFrame::Elem(pe));
                }
                for simple in comp.simples.iter().rev() {
                    if let SimpleSelector::PseudoClass(p) = simple {
                        frames.push(CloneFrame::Pseudo(p));
                    }
                }
            }
            CloneFrame::Pseudo(p) => {
                if let Some(cloned) = clone_non_recursive_pseudo(p) {
                    pseudos.push(cloned);
                    continue;
                }
                match p {
                    PseudoClass::NthChildOf(ab, list) => {
                        frames.push(CloneFrame::BuildPseudoList {
                            kind: 0,
                            ab: Some(*ab),
                            len: list.len(),
                        });
                        for s in list.iter().rev() {
                            frames.push(CloneFrame::Complex(s));
                        }
                    }
                    PseudoClass::NthLastChildOf(ab, list) => {
                        frames.push(CloneFrame::BuildPseudoList {
                            kind: 1,
                            ab: Some(*ab),
                            len: list.len(),
                        });
                        for s in list.iter().rev() {
                            frames.push(CloneFrame::Complex(s));
                        }
                    }
                    PseudoClass::Not(list) => {
                        frames.push(CloneFrame::BuildPseudoList {
                            kind: 2,
                            ab: None,
                            len: list.len(),
                        });
                        for s in list.iter().rev() {
                            frames.push(CloneFrame::Complex(s));
                        }
                    }
                    PseudoClass::Is(list) => {
                        frames.push(CloneFrame::BuildPseudoList {
                            kind: 3,
                            ab: None,
                            len: list.len(),
                        });
                        for s in list.iter().rev() {
                            frames.push(CloneFrame::Complex(s));
                        }
                    }
                    PseudoClass::Where(list) => {
                        frames.push(CloneFrame::BuildPseudoList {
                            kind: 4,
                            ab: None,
                            len: list.len(),
                        });
                        for s in list.iter().rev() {
                            frames.push(CloneFrame::Complex(s));
                        }
                    }
                    PseudoClass::Has(list) => {
                        let leadings: Vec<Option<Combinator>> =
                            list.iter().map(|r| r.leading).collect();
                        frames.push(CloneFrame::BuildPseudoHas(leadings));
                        for r in list.iter().rev() {
                            frames.push(CloneFrame::Complex(&r.selector));
                        }
                    }
                    PseudoClass::HostSelector(inner) => {
                        frames.push(CloneFrame::BuildPseudoHost(false));
                        frames.push(CloneFrame::Compound(inner));
                    }
                    PseudoClass::HostContext(inner) => {
                        frames.push(CloneFrame::BuildPseudoHost(true));
                        frames.push(CloneFrame::Compound(inner));
                    }
                    _ => unreachable!(),
                }
            }
            CloneFrame::Elem(pe) => match pe {
                PseudoElement::Before => elems.push(PseudoElement::Before),
                PseudoElement::After => elems.push(PseudoElement::After),
                PseudoElement::Placeholder => elems.push(PseudoElement::Placeholder),
                PseudoElement::Selection => elems.push(PseudoElement::Selection),
                PseudoElement::Other(s) => elems.push(PseudoElement::Other(s.clone())),
                PseudoElement::Slotted(inner) => {
                    frames.push(CloneFrame::BuildElemSlotted);
                    frames.push(CloneFrame::Compound(inner));
                }
                PseudoElement::Chained(a, b) => {
                    frames.push(CloneFrame::BuildElemChained);
                    frames.push(CloneFrame::Elem(b));
                    frames.push(CloneFrame::Elem(a));
                }
            },
            CloneFrame::BuildComplex(combs) => {
                let start = compounds.len().saturating_sub(combs.len() + 1);
                let mut iter = compounds.split_off(start).into_iter();
                let head = iter.next().unwrap_or_else(empty_compound);
                let tail = combs.into_iter().zip(iter).collect();
                complexes.push(ComplexSelector { head, tail });
            }
            CloneFrame::BuildCompound {
                element,
                slots,
                has_pe,
            } => {
                let pseudo_element = has_pe.then(|| elems.pop().unwrap_or(PseudoElement::Before));
                let p_count = slots.iter().filter(|s| s.is_none()).count();
                let start = pseudos.len().saturating_sub(p_count);
                let mut p_iter = pseudos.split_off(start).into_iter();
                let simples = slots
                    .into_iter()
                    .map(|slot| match slot {
                        Some(s) => s,
                        None => {
                            SimpleSelector::PseudoClass(p_iter.next().unwrap_or(PseudoClass::Hover))
                        }
                    })
                    .collect();
                compounds.push(CompoundSelector {
                    element,
                    simples,
                    pseudo_element,
                });
            }
            CloneFrame::BuildPseudoList { kind, ab, len } => {
                let start = complexes.len().saturating_sub(len);
                let list = complexes.split_off(start);
                let default_ab = AnPlusB { a: 0, b: 0 };
                pseudos.push(match kind {
                    0 => PseudoClass::NthChildOf(ab.unwrap_or(default_ab), list),
                    1 => PseudoClass::NthLastChildOf(ab.unwrap_or(default_ab), list),
                    2 => PseudoClass::Not(list),
                    3 => PseudoClass::Is(list),
                    _ => PseudoClass::Where(list),
                });
            }
            CloneFrame::BuildPseudoHas(leadings) => {
                let start = complexes.len().saturating_sub(leadings.len());
                let rels = leadings
                    .into_iter()
                    .zip(complexes.split_off(start))
                    .map(|(leading, selector)| RelativeSelector { leading, selector })
                    .collect();
                pseudos.push(PseudoClass::Has(rels));
            }
            CloneFrame::BuildPseudoHost(is_ctx) => {
                let inner = compounds.pop().unwrap_or_else(empty_compound);
                pseudos.push(if is_ctx {
                    PseudoClass::HostContext(Box::new(inner))
                } else {
                    PseudoClass::HostSelector(Box::new(inner))
                });
            }
            CloneFrame::BuildElemSlotted => {
                let inner = compounds.pop().unwrap_or_else(empty_compound);
                elems.push(PseudoElement::Slotted(Box::new(inner)));
            }
            CloneFrame::BuildElemChained => {
                let b = elems.pop().unwrap_or(PseudoElement::Before);
                let a = elems.pop().unwrap_or(PseudoElement::Before);
                elems.push(PseudoElement::Chained(Box::new(a), Box::new(b)));
            }
        }
    }
    (complexes, compounds, pseudos, elems)
}

impl Clone for ComplexSelector {
    fn clone(&self) -> Self {
        run_clone_sel(CloneFrame::Complex(self))
            .0
            .pop()
            .unwrap_or_else(|| ComplexSelector {
                head: empty_compound(),
                tail: Vec::new(),
            })
    }
}

impl Clone for CompoundSelector {
    fn clone(&self) -> Self {
        run_clone_sel(CloneFrame::Compound(self))
            .1
            .pop()
            .unwrap_or_else(empty_compound)
    }
}

impl Clone for PseudoClass {
    fn clone(&self) -> Self {
        run_clone_sel(CloneFrame::Pseudo(self))
            .2
            .pop()
            .unwrap_or(PseudoClass::Hover)
    }
}

impl Clone for PseudoElement {
    fn clone(&self) -> Self {
        run_clone_sel(CloneFrame::Elem(self))
            .3
            .pop()
            .unwrap_or(PseudoElement::Before)
    }
}

enum EqSel<'a> {
    Complex(&'a ComplexSelector, &'a ComplexSelector),
    Compound(&'a CompoundSelector, &'a CompoundSelector),
    Pseudo(&'a PseudoClass, &'a PseudoClass),
    Elem(&'a PseudoElement, &'a PseudoElement),
}

fn run_eq_sel(initial: EqSel<'_>) -> bool {
    let mut stack = vec![initial];
    while let Some(pair) = stack.pop() {
        match pair {
            EqSel::Complex(a, b) => {
                if a.tail.len() != b.tail.len() {
                    return false;
                }
                for ((ca, comp_a), (cb, comp_b)) in a.tail.iter().zip(b.tail.iter()).rev() {
                    if ca != cb {
                        return false;
                    }
                    stack.push(EqSel::Compound(comp_a, comp_b));
                }
                stack.push(EqSel::Compound(&a.head, &b.head));
            }
            EqSel::Compound(a, b) => {
                if a.element != b.element || a.simples.len() != b.simples.len() {
                    return false;
                }
                match (&a.pseudo_element, &b.pseudo_element) {
                    (Some(pa), Some(pb)) => stack.push(EqSel::Elem(pa, pb)),
                    (None, None) => {}
                    _ => return false,
                }
                for (sa, sb) in a.simples.iter().zip(b.simples.iter()).rev() {
                    match (sa, sb) {
                        (SimpleSelector::Nesting, SimpleSelector::Nesting) => {}
                        (SimpleSelector::Class(xa), SimpleSelector::Class(xb))
                        | (SimpleSelector::Id(xa), SimpleSelector::Id(xb)) => {
                            if xa != xb {
                                return false;
                            }
                        }
                        (SimpleSelector::Attribute(xa), SimpleSelector::Attribute(xb)) => {
                            if xa != xb {
                                return false;
                            }
                        }
                        (SimpleSelector::PseudoClass(pa), SimpleSelector::PseudoClass(pb)) => {
                            stack.push(EqSel::Pseudo(pa, pb));
                        }
                        _ => return false,
                    }
                }
            }
            EqSel::Pseudo(a, b) => {
                if std::mem::discriminant(a) != std::mem::discriminant(b) {
                    return false;
                }
                match (a, b) {
                    (PseudoClass::Vendor(sa), PseudoClass::Vendor(sb)) => {
                        if sa != sb {
                            return false;
                        }
                    }
                    (PseudoClass::NthChild(aa), PseudoClass::NthChild(ab))
                    | (PseudoClass::NthLastChild(aa), PseudoClass::NthLastChild(ab))
                    | (PseudoClass::NthOfType(aa), PseudoClass::NthOfType(ab))
                    | (PseudoClass::NthLastOfType(aa), PseudoClass::NthLastOfType(ab)) => {
                        if aa != ab {
                            return false;
                        }
                    }
                    (PseudoClass::Dir(da), PseudoClass::Dir(db)) => {
                        if da != db {
                            return false;
                        }
                    }
                    (PseudoClass::Lang(la), PseudoClass::Lang(lb)) => {
                        if la != lb {
                            return false;
                        }
                    }
                    (PseudoClass::NthChildOf(aa, la), PseudoClass::NthChildOf(ab, lb))
                    | (PseudoClass::NthLastChildOf(aa, la), PseudoClass::NthLastChildOf(ab, lb)) => {
                        if aa != ab || la.len() != lb.len() {
                            return false;
                        }
                        for (sa, sb) in la.iter().zip(lb.iter()).rev() {
                            stack.push(EqSel::Complex(sa, sb));
                        }
                    }
                    (PseudoClass::Not(la), PseudoClass::Not(lb))
                    | (PseudoClass::Is(la), PseudoClass::Is(lb))
                    | (PseudoClass::Where(la), PseudoClass::Where(lb)) => {
                        if la.len() != lb.len() {
                            return false;
                        }
                        for (sa, sb) in la.iter().zip(lb.iter()).rev() {
                            stack.push(EqSel::Complex(sa, sb));
                        }
                    }
                    (PseudoClass::Has(la), PseudoClass::Has(lb)) => {
                        if la.len() != lb.len() {
                            return false;
                        }
                        for (ra, rb) in la.iter().zip(lb.iter()).rev() {
                            if ra.leading != rb.leading {
                                return false;
                            }
                            stack.push(EqSel::Complex(&ra.selector, &rb.selector));
                        }
                    }
                    (PseudoClass::HostSelector(ca), PseudoClass::HostSelector(cb))
                    | (PseudoClass::HostContext(ca), PseudoClass::HostContext(cb)) => {
                        stack.push(EqSel::Compound(ca, cb));
                    }
                    _ => {}
                }
            }
            EqSel::Elem(a, b) => match (a, b) {
                (PseudoElement::Before, PseudoElement::Before)
                | (PseudoElement::After, PseudoElement::After)
                | (PseudoElement::Placeholder, PseudoElement::Placeholder)
                | (PseudoElement::Selection, PseudoElement::Selection) => {}
                (PseudoElement::Other(sa), PseudoElement::Other(sb)) => {
                    if sa != sb {
                        return false;
                    }
                }
                (PseudoElement::Slotted(ca), PseudoElement::Slotted(cb)) => {
                    stack.push(EqSel::Compound(ca, cb));
                }
                (PseudoElement::Chained(a1, a2), PseudoElement::Chained(b1, b2)) => {
                    stack.push(EqSel::Elem(a2, b2));
                    stack.push(EqSel::Elem(a1, b1));
                }
                _ => return false,
            },
        }
    }
    true
}

impl PartialEq for ComplexSelector {
    fn eq(&self, other: &Self) -> bool {
        run_eq_sel(EqSel::Complex(self, other))
    }
}
impl Eq for ComplexSelector {}

impl PartialEq for CompoundSelector {
    fn eq(&self, other: &Self) -> bool {
        run_eq_sel(EqSel::Compound(self, other))
    }
}
impl Eq for CompoundSelector {}

impl PartialEq for PseudoClass {
    fn eq(&self, other: &Self) -> bool {
        run_eq_sel(EqSel::Pseudo(self, other))
    }
}
impl Eq for PseudoClass {}

impl PartialEq for PseudoElement {
    fn eq(&self, other: &Self) -> bool {
        run_eq_sel(EqSel::Elem(self, other))
    }
}
impl Eq for PseudoElement {}

enum HashSel<'a> {
    Complex(&'a ComplexSelector),
    Compound(&'a CompoundSelector),
    Pseudo(&'a PseudoClass),
    Elem(&'a PseudoElement),
}

fn run_hash_sel<H: Hasher>(initial: HashSel<'_>, state: &mut H) {
    let mut stack = vec![initial];
    while let Some(item) = stack.pop() {
        match item {
            HashSel::Complex(s) => {
                s.tail.len().hash(state);
                for (comb, comp) in s.tail.iter().rev() {
                    comb.hash(state);
                    stack.push(HashSel::Compound(comp));
                }
                stack.push(HashSel::Compound(&s.head));
            }
            HashSel::Compound(c) => {
                c.element.hash(state);
                c.simples.len().hash(state);
                c.pseudo_element.is_some().hash(state);
                if let Some(pe) = &c.pseudo_element {
                    stack.push(HashSel::Elem(pe));
                }
                for simple in c.simples.iter().rev() {
                    std::mem::discriminant(simple).hash(state);
                    match simple {
                        SimpleSelector::Nesting => {}
                        SimpleSelector::Class(s) | SimpleSelector::Id(s) => s.hash(state),
                        SimpleSelector::Attribute(a) => a.hash(state),
                        SimpleSelector::PseudoClass(p) => stack.push(HashSel::Pseudo(p)),
                    }
                }
            }
            HashSel::Pseudo(p) => {
                std::mem::discriminant(p).hash(state);
                match p {
                    PseudoClass::Vendor(s) => s.hash(state),
                    PseudoClass::NthChild(ab)
                    | PseudoClass::NthLastChild(ab)
                    | PseudoClass::NthOfType(ab)
                    | PseudoClass::NthLastOfType(ab) => ab.hash(state),
                    PseudoClass::Dir(d) => d.hash(state),
                    PseudoClass::Lang(v) => v.hash(state),
                    PseudoClass::NthChildOf(ab, list) | PseudoClass::NthLastChildOf(ab, list) => {
                        ab.hash(state);
                        list.len().hash(state);
                        for s in list.iter().rev() {
                            stack.push(HashSel::Complex(s));
                        }
                    }
                    PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                        list.len().hash(state);
                        for s in list.iter().rev() {
                            stack.push(HashSel::Complex(s));
                        }
                    }
                    PseudoClass::Has(list) => {
                        list.len().hash(state);
                        for rel in list.iter().rev() {
                            rel.leading.hash(state);
                            stack.push(HashSel::Complex(&rel.selector));
                        }
                    }
                    PseudoClass::HostSelector(c) | PseudoClass::HostContext(c) => {
                        stack.push(HashSel::Compound(c));
                    }
                    _ => {}
                }
            }
            HashSel::Elem(pe) => {
                std::mem::discriminant(pe).hash(state);
                match pe {
                    PseudoElement::Other(s) => s.hash(state),
                    PseudoElement::Slotted(c) => stack.push(HashSel::Compound(c)),
                    PseudoElement::Chained(a, b) => {
                        stack.push(HashSel::Elem(b));
                        stack.push(HashSel::Elem(a));
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Hash for ComplexSelector {
    fn hash<H: Hasher>(&self, state: &mut H) {
        run_hash_sel(HashSel::Complex(self), state);
    }
}

impl Hash for CompoundSelector {
    fn hash<H: Hasher>(&self, state: &mut H) {
        run_hash_sel(HashSel::Compound(self), state);
    }
}

impl Hash for PseudoClass {
    fn hash<H: Hasher>(&self, state: &mut H) {
        run_hash_sel(HashSel::Pseudo(self), state);
    }
}

impl Hash for PseudoElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        run_hash_sel(HashSel::Elem(self), state);
    }
}

enum DbgSel<'a> {
    Complex(&'a ComplexSelector),
    Compound(&'a CompoundSelector),
    Pseudo(&'a PseudoClass),
    Elem(&'a PseudoElement),
    Text(&'static str),
    Owned(String),
}

fn run_dbg_sel(initial: DbgSel<'_>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut stack = vec![initial];
    while let Some(op) = stack.pop() {
        match op {
            DbgSel::Text(s) => f.write_str(s)?,
            DbgSel::Owned(s) => f.write_str(&s)?,
            DbgSel::Complex(s) => {
                f.write_str("ComplexSelector { head: ")?;
                stack.push(DbgSel::Text("] }"));
                for (idx, (comb, comp)) in s.tail.iter().enumerate().rev() {
                    stack.push(DbgSel::Text(")"));
                    stack.push(DbgSel::Compound(comp));
                    stack.push(DbgSel::Owned(format!("({comb:?}, ")));
                    if idx > 0 {
                        stack.push(DbgSel::Text(", "));
                    }
                }
                stack.push(DbgSel::Text(", tail: ["));
                stack.push(DbgSel::Compound(&s.head));
            }
            DbgSel::Compound(c) => {
                write!(
                    f,
                    "CompoundSelector {{ element: {:?}, simples: [",
                    c.element
                )?;
                stack.push(DbgSel::Text(" }"));
                if let Some(pe) = &c.pseudo_element {
                    stack.push(DbgSel::Text(")"));
                    stack.push(DbgSel::Elem(pe));
                    stack.push(DbgSel::Text("], pseudo_element: Some("));
                } else {
                    stack.push(DbgSel::Text("], pseudo_element: None"));
                }
                for (idx, simple) in c.simples.iter().enumerate().rev() {
                    match simple {
                        SimpleSelector::PseudoClass(p) => {
                            stack.push(DbgSel::Text(")"));
                            stack.push(DbgSel::Pseudo(p));
                            stack.push(DbgSel::Text("PseudoClass("));
                        }
                        SimpleSelector::Nesting => stack.push(DbgSel::Text("Nesting")),
                        SimpleSelector::Class(n) => {
                            stack.push(DbgSel::Owned(format!("Class({n:?})")));
                        }
                        SimpleSelector::Id(n) => stack.push(DbgSel::Owned(format!("Id({n:?})"))),
                        SimpleSelector::Attribute(a) => {
                            stack.push(DbgSel::Owned(format!("Attribute({a:?})")));
                        }
                    }
                    if idx > 0 {
                        stack.push(DbgSel::Text(", "));
                    }
                }
            }
            DbgSel::Pseudo(p) => match p {
                PseudoClass::Hover => f.write_str("Hover")?,
                PseudoClass::Focus => f.write_str("Focus")?,
                PseudoClass::FocusVisible => f.write_str("FocusVisible")?,
                PseudoClass::FocusWithin => f.write_str("FocusWithin")?,
                PseudoClass::Active => f.write_str("Active")?,
                PseudoClass::Disabled => f.write_str("Disabled")?,
                PseudoClass::Enabled => f.write_str("Enabled")?,
                PseudoClass::Checked => f.write_str("Checked")?,
                PseudoClass::Indeterminate => f.write_str("Indeterminate")?,
                PseudoClass::PlaceholderShown => f.write_str("PlaceholderShown")?,
                PseudoClass::Autofill => f.write_str("Autofill")?,
                PseudoClass::Optional => f.write_str("Optional")?,
                PseudoClass::Required => f.write_str("Required")?,
                PseudoClass::Valid => f.write_str("Valid")?,
                PseudoClass::Invalid => f.write_str("Invalid")?,
                PseudoClass::UserValid => f.write_str("UserValid")?,
                PseudoClass::UserInvalid => f.write_str("UserInvalid")?,
                PseudoClass::InRange => f.write_str("InRange")?,
                PseudoClass::OutOfRange => f.write_str("OutOfRange")?,
                PseudoClass::ReadOnly => f.write_str("ReadOnly")?,
                PseudoClass::ReadWrite => f.write_str("ReadWrite")?,
                PseudoClass::Empty => f.write_str("Empty")?,
                PseudoClass::Target => f.write_str("Target")?,
                PseudoClass::AnyLink => f.write_str("AnyLink")?,
                PseudoClass::Link => f.write_str("Link")?,
                PseudoClass::Visited => f.write_str("Visited")?,
                PseudoClass::Inert => f.write_str("Inert")?,
                PseudoClass::Open => f.write_str("Open")?,
                PseudoClass::PopoverOpen => f.write_str("PopoverOpen")?,
                PseudoClass::Defined => f.write_str("Defined")?,
                PseudoClass::Modal => f.write_str("Modal")?,
                PseudoClass::Fullscreen => f.write_str("Fullscreen")?,
                PseudoClass::Vendor(s) => write!(f, "Vendor({s:?})")?,
                PseudoClass::Default => f.write_str("Default")?,
                PseudoClass::Scope => f.write_str("Scope")?,
                PseudoClass::Root => f.write_str("Root")?,
                PseudoClass::Host => f.write_str("Host")?,
                PseudoClass::FirstChild => f.write_str("FirstChild")?,
                PseudoClass::LastChild => f.write_str("LastChild")?,
                PseudoClass::OnlyChild => f.write_str("OnlyChild")?,
                PseudoClass::FirstOfType => f.write_str("FirstOfType")?,
                PseudoClass::LastOfType => f.write_str("LastOfType")?,
                PseudoClass::OnlyOfType => f.write_str("OnlyOfType")?,
                PseudoClass::NthChild(ab) => write!(f, "NthChild({ab:?})")?,
                PseudoClass::NthLastChild(ab) => write!(f, "NthLastChild({ab:?})")?,
                PseudoClass::NthOfType(ab) => write!(f, "NthOfType({ab:?})")?,
                PseudoClass::NthLastOfType(ab) => write!(f, "NthLastOfType({ab:?})")?,
                PseudoClass::Dir(d) => write!(f, "Dir({d:?})")?,
                PseudoClass::Lang(v) => write!(f, "Lang({v:?})")?,
                PseudoClass::NthChildOf(ab, list) => {
                    write!(f, "NthChildOf({ab:?}, [")?;
                    stack.push(DbgSel::Text("])"));
                    for (idx, s) in list.iter().enumerate().rev() {
                        stack.push(DbgSel::Complex(s));
                        if idx > 0 {
                            stack.push(DbgSel::Text(", "));
                        }
                    }
                }
                PseudoClass::NthLastChildOf(ab, list) => {
                    write!(f, "NthLastChildOf({ab:?}, [")?;
                    stack.push(DbgSel::Text("])"));
                    for (idx, s) in list.iter().enumerate().rev() {
                        stack.push(DbgSel::Complex(s));
                        if idx > 0 {
                            stack.push(DbgSel::Text(", "));
                        }
                    }
                }
                PseudoClass::Not(list) => {
                    f.write_str("Not([")?;
                    stack.push(DbgSel::Text("])"));
                    for (idx, s) in list.iter().enumerate().rev() {
                        stack.push(DbgSel::Complex(s));
                        if idx > 0 {
                            stack.push(DbgSel::Text(", "));
                        }
                    }
                }
                PseudoClass::Is(list) => {
                    f.write_str("Is([")?;
                    stack.push(DbgSel::Text("])"));
                    for (idx, s) in list.iter().enumerate().rev() {
                        stack.push(DbgSel::Complex(s));
                        if idx > 0 {
                            stack.push(DbgSel::Text(", "));
                        }
                    }
                }
                PseudoClass::Where(list) => {
                    f.write_str("Where([")?;
                    stack.push(DbgSel::Text("])"));
                    for (idx, s) in list.iter().enumerate().rev() {
                        stack.push(DbgSel::Complex(s));
                        if idx > 0 {
                            stack.push(DbgSel::Text(", "));
                        }
                    }
                }
                PseudoClass::Has(list) => {
                    f.write_str("Has([")?;
                    stack.push(DbgSel::Text("])"));
                    for (idx, rel) in list.iter().enumerate().rev() {
                        stack.push(DbgSel::Text(" }"));
                        stack.push(DbgSel::Complex(&rel.selector));
                        stack.push(DbgSel::Owned(format!(
                            "RelativeSelector {{ leading: {:?}, selector: ",
                            rel.leading
                        )));
                        if idx > 0 {
                            stack.push(DbgSel::Text(", "));
                        }
                    }
                }
                PseudoClass::HostSelector(c) => {
                    f.write_str("HostSelector(")?;
                    stack.push(DbgSel::Text(")"));
                    stack.push(DbgSel::Compound(c));
                }
                PseudoClass::HostContext(c) => {
                    f.write_str("HostContext(")?;
                    stack.push(DbgSel::Text(")"));
                    stack.push(DbgSel::Compound(c));
                }
            },
            DbgSel::Elem(pe) => match pe {
                PseudoElement::Before => f.write_str("Before")?,
                PseudoElement::After => f.write_str("After")?,
                PseudoElement::Placeholder => f.write_str("Placeholder")?,
                PseudoElement::Selection => f.write_str("Selection")?,
                PseudoElement::Other(s) => write!(f, "Other({s:?})")?,
                PseudoElement::Slotted(c) => {
                    f.write_str("Slotted(")?;
                    stack.push(DbgSel::Text(")"));
                    stack.push(DbgSel::Compound(c));
                }
                PseudoElement::Chained(a, b) => {
                    f.write_str("Chained(")?;
                    stack.push(DbgSel::Text(")"));
                    stack.push(DbgSel::Elem(b));
                    stack.push(DbgSel::Text(", "));
                    stack.push(DbgSel::Elem(a));
                }
            },
        }
    }
    Ok(())
}

impl fmt::Debug for ComplexSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg_sel(DbgSel::Complex(self), f)
    }
}

impl fmt::Debug for CompoundSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg_sel(DbgSel::Compound(self), f)
    }
}

impl fmt::Debug for PseudoClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg_sel(DbgSel::Pseudo(self), f)
    }
}

impl fmt::Debug for PseudoElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        run_dbg_sel(DbgSel::Elem(self), f)
    }
}

enum SpecFrame<'a> {
    Complex(&'a ComplexSelector),
    Compound(&'a CompoundSelector),
    Pseudo(&'a PseudoClass),
    Elem(&'a PseudoElement),
    Sum { base: Specificity, count: usize },
    Max { base: Specificity, count: usize },
}

fn eval_specificity(initial: SpecFrame<'_>) -> Specificity {
    let mut frames = vec![initial];
    let mut vals: Vec<Specificity> = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            SpecFrame::Complex(sel) => {
                frames.push(SpecFrame::Sum {
                    base: Specificity::ZERO,
                    count: 1 + sel.tail.len(),
                });
                for (_, comp) in sel.tail.iter().rev() {
                    frames.push(SpecFrame::Compound(comp));
                }
                frames.push(SpecFrame::Compound(&sel.head));
            }
            SpecFrame::Compound(comp) => {
                let mut base = match &comp.element {
                    Some(
                        ElementSelector::Tag(_)
                        | ElementSelector::AnyNamespaceTag(_)
                        | ElementSelector::NoNamespaceTag(_),
                    ) => Specificity::ELEMENT,
                    Some(
                        ElementSelector::Universal
                        | ElementSelector::AnyNamespaceUniversal
                        | ElementSelector::NoNamespaceUniversal,
                    )
                    | None => Specificity::ZERO,
                };
                let mut child_count = 0usize;
                for simple in &comp.simples {
                    match simple {
                        SimpleSelector::Nesting => {}
                        SimpleSelector::Id(_) => base = base + Specificity::ID,
                        SimpleSelector::Class(_) | SimpleSelector::Attribute(_) => {
                            base = base + Specificity::CLASS;
                        }
                        SimpleSelector::PseudoClass(_) => child_count += 1,
                    }
                }
                if comp.pseudo_element.is_some() {
                    child_count += 1;
                }
                if child_count == 0 {
                    vals.push(base);
                } else {
                    frames.push(SpecFrame::Sum {
                        base,
                        count: child_count,
                    });
                    if let Some(pe) = &comp.pseudo_element {
                        frames.push(SpecFrame::Elem(pe));
                    }
                    for simple in comp.simples.iter().rev() {
                        if let SimpleSelector::PseudoClass(p) = simple {
                            frames.push(SpecFrame::Pseudo(p));
                        }
                    }
                }
            }
            SpecFrame::Pseudo(p) => match p {
                PseudoClass::Where(_) => vals.push(Specificity::ZERO),
                PseudoClass::Not(list) | PseudoClass::Is(list) => {
                    frames.push(SpecFrame::Max {
                        base: Specificity::ZERO,
                        count: list.len(),
                    });
                    for s in list.iter().rev() {
                        frames.push(SpecFrame::Complex(s));
                    }
                }
                PseudoClass::NthChildOf(_, list) | PseudoClass::NthLastChildOf(_, list) => {
                    frames.push(SpecFrame::Max {
                        base: Specificity::CLASS,
                        count: list.len(),
                    });
                    for s in list.iter().rev() {
                        frames.push(SpecFrame::Complex(s));
                    }
                }
                PseudoClass::Has(list) => {
                    frames.push(SpecFrame::Max {
                        base: Specificity::ZERO,
                        count: list.len(),
                    });
                    for rel in list.iter().rev() {
                        frames.push(SpecFrame::Complex(&rel.selector));
                    }
                }
                PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner) => {
                    frames.push(SpecFrame::Sum {
                        base: Specificity::CLASS,
                        count: 1,
                    });
                    frames.push(SpecFrame::Compound(inner));
                }
                _ => vals.push(Specificity::CLASS),
            },
            SpecFrame::Elem(pe) => match pe {
                PseudoElement::Before
                | PseudoElement::After
                | PseudoElement::Placeholder
                | PseudoElement::Selection
                | PseudoElement::Other(_) => vals.push(Specificity::ELEMENT),
                PseudoElement::Slotted(inner) => {
                    frames.push(SpecFrame::Sum {
                        base: Specificity::ELEMENT,
                        count: 1,
                    });
                    frames.push(SpecFrame::Compound(inner));
                }
                PseudoElement::Chained(a, b) => {
                    frames.push(SpecFrame::Sum {
                        base: Specificity::ZERO,
                        count: 2,
                    });
                    frames.push(SpecFrame::Elem(b));
                    frames.push(SpecFrame::Elem(a));
                }
            },
            SpecFrame::Sum { base, count } => {
                let start = vals.len().saturating_sub(count);
                let mut total = base;
                for v in vals.drain(start..) {
                    total = total + v;
                }
                vals.push(total);
            }
            SpecFrame::Max { base, count } => {
                let start = vals.len().saturating_sub(count);
                let best = vals.drain(start..).max().unwrap_or(Specificity::ZERO);
                vals.push(base + best);
            }
        }
    }
    vals.pop().unwrap_or(Specificity::ZERO)
}

enum HookItem<'a> {
    Complex(&'a ComplexSelector),
    Compound(&'a CompoundSelector),
    Class(&'a str),
    Elem(&'a PseudoElement),
}

fn collect_hooks_iter(initial: HookItem<'_>, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    let mut stack = vec![initial];
    while let Some(item) = stack.pop() {
        match item {
            HookItem::Complex(sel) => {
                for (_, comp) in sel.tail.iter().rev() {
                    stack.push(HookItem::Compound(comp));
                }
                stack.push(HookItem::Compound(&sel.head));
            }
            HookItem::Compound(comp) => {
                if let Some(pe) = &comp.pseudo_element {
                    stack.push(HookItem::Elem(pe));
                }
                // 逆序压栈以保证严格的前序首次出现顺序（例如 `.a:not(.b).c` 输出 `a, b, c`）。
                for simple in comp.simples.iter().rev() {
                    match simple {
                        SimpleSelector::Class(name) => stack.push(HookItem::Class(name)),
                        SimpleSelector::PseudoClass(
                            PseudoClass::Not(list)
                            | PseudoClass::Is(list)
                            | PseudoClass::Where(list)
                            | PseudoClass::NthChildOf(_, list)
                            | PseudoClass::NthLastChildOf(_, list),
                        ) => {
                            for s in list.iter().rev() {
                                stack.push(HookItem::Complex(s));
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::Has(list)) => {
                            for rel in list.iter().rev() {
                                stack.push(HookItem::Complex(&rel.selector));
                            }
                        }
                        SimpleSelector::PseudoClass(
                            PseudoClass::HostSelector(inner) | PseudoClass::HostContext(inner),
                        ) => {
                            stack.push(HookItem::Compound(inner));
                        }
                        _ => {}
                    }
                }
            }
            HookItem::Class(name) => {
                if seen.insert(name.to_owned()) {
                    out.push(name.to_owned());
                }
            }
            HookItem::Elem(pe) => match pe {
                PseudoElement::Slotted(inner) => stack.push(HookItem::Compound(inner)),
                PseudoElement::Chained(a, b) => {
                    stack.push(HookItem::Elem(b));
                    stack.push(HookItem::Elem(a));
                }
                _ => {}
            },
        }
    }
}

/// 零堆分配快路径：计算不含嵌套选择器列表的复合选择器特异性；若遇到 `:is()`/`:not()`/`:has()`/
/// `:nth-child(... of ...)`/`:host(...)`/`::slotted(...)`/`::a::b` 则返回 `None` 回落迭代栈。
#[inline]
fn try_compound_specificity_fast(comp: &CompoundSelector) -> Option<Specificity> {
    let mut total = match &comp.element {
        Some(
            ElementSelector::Tag(_)
            | ElementSelector::AnyNamespaceTag(_)
            | ElementSelector::NoNamespaceTag(_),
        ) => Specificity::ELEMENT,
        Some(
            ElementSelector::Universal
            | ElementSelector::AnyNamespaceUniversal
            | ElementSelector::NoNamespaceUniversal,
        )
        | None => Specificity::ZERO,
    };
    for simple in &comp.simples {
        match simple {
            SimpleSelector::Nesting => {}
            SimpleSelector::Id(_) => total = total + Specificity::ID,
            SimpleSelector::Class(_) | SimpleSelector::Attribute(_) => {
                total = total + Specificity::CLASS;
            }
            SimpleSelector::PseudoClass(p) => match p {
                PseudoClass::Where(_) => {}
                PseudoClass::Not(_)
                | PseudoClass::Is(_)
                | PseudoClass::NthChildOf(_, _)
                | PseudoClass::NthLastChildOf(_, _)
                | PseudoClass::Has(_)
                | PseudoClass::HostSelector(_)
                | PseudoClass::HostContext(_) => return None,
                _ => total = total + Specificity::CLASS,
            },
        }
    }
    if let Some(pe) = &comp.pseudo_element {
        match pe {
            PseudoElement::Before
            | PseudoElement::After
            | PseudoElement::Placeholder
            | PseudoElement::Selection
            | PseudoElement::Other(_) => total = total + Specificity::ELEMENT,
            PseudoElement::Slotted(_) | PseudoElement::Chained(_, _) => return None,
        }
    }
    Some(total)
}

impl ComplexSelector {
    /// 按 W3C Selectors Level 4 / ADR-0074 规则计算特异性（常规选择器零分配，深树自动回落迭代栈）。
    pub fn specificity(&self) -> Specificity {
        if let Some(mut total) = try_compound_specificity_fast(&self.head) {
            let mut all_fast = true;
            for (_, comp) in &self.tail {
                if let Some(s) = try_compound_specificity_fast(comp) {
                    total = total + s;
                } else {
                    all_fast = false;
                    break;
                }
            }
            if all_fast {
                return total;
            }
        }
        eval_specificity(SpecFrame::Complex(self))
    }

    /// 复用去重集合将所有 `.class` hook 追加至 `out`。
    #[doc(hidden)]
    pub fn collect_class_hooks_into(&self, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        collect_hooks_iter(HookItem::Complex(self), out, seen);
    }
}

impl CompoundSelector {
    /// 计算复合选择器的特异性（常规选择器零分配，深树自动回落迭代栈）。
    pub fn specificity(&self) -> Specificity {
        try_compound_specificity_fast(self)
            .unwrap_or_else(|| eval_specificity(SpecFrame::Compound(self)))
    }

    /// 复用去重集合将所有 `.class` hook 追加至 `out`。
    #[doc(hidden)]
    pub fn collect_class_hooks_into(&self, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        collect_hooks_iter(HookItem::Compound(self), out, seen);
    }
}

impl PseudoClass {
    /// 伪类的特异性（迭代实现，免疫深树栈溢出）。
    pub fn specificity(&self) -> Specificity {
        eval_specificity(SpecFrame::Pseudo(self))
    }
}

impl PseudoElement {
    /// 伪元素（含 `::slotted(...)` 参数与级联伪元素链）的特异性（迭代实现）。
    pub fn specificity(&self) -> Specificity {
        eval_specificity(SpecFrame::Elem(self))
    }
}
