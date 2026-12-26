//! ZCS1 / ZCI1 二进制载荷的选择器 AST 显式迭代定界解码子模块。
//!
//! - 选择器全程采用堆上显式工作栈，零调用栈递归，覆盖 `FULL_CASCADE` 去糖 CSS Nesting
//!   最深 682 层及全部 `zenui-css` 合法语法；
//! - 每个盒装节点与集合项均向 [`BlobReader::charge_bytes`] 精确记账，阻断零计费树 OOM 炸弹。

use zenui_css::selector::{
    AnPlusB, AttrMatcher, AttributeSelector, Combinator, ComplexSelector, CompoundSelector,
    ElementSelector, PseudoClass, PseudoElement, RelativeSelector, SelectorList, SimpleSelector,
};

use super::super::blob_codec::{
    BlobReader, MAX_BLOB_COLLECTION_LEN, MAX_PSEUDO_ELEMENT_CHAIN, MAX_SELECTOR_STACK_FRAMES,
    StringTable, check_bounded_depth, u8_to_attr_case, u8_to_attr_ns, u8_to_combinator,
    u8_to_text_dir,
};
use super::super::sheet::SheetParseError;
use super::bad;

#[derive(Clone, Copy)]
pub(super) struct SelectorDecodePolicy {
    pub(super) max_nesting_depth: usize,
    pub(super) max_combinator_chain: usize,
    pub(super) enforce_no_nested_has: bool,
}

#[derive(Clone, Copy)]
struct SelScope {
    nesting_depth: usize,
    in_functional_pseudo: bool,
    disallow_has: bool,
}

#[derive(Clone, Copy)]
enum SelWant {
    Complex,
    Compound,
    Simple,
    PseudoElement {
        chain_depth: usize,
        allow_chained: bool,
    },
}

enum SelVal {
    Complex(ComplexSelector),
    Compound(CompoundSelector),
    Simple(SimpleSelector),
    PseudoElement(PseudoElement),
}

enum ComplexListPseudoKind {
    NthChildOf(AnPlusB),
    NthLastChildOf(AnPlusB),
    Not,
    Is,
    Where,
}

enum SelFrame {
    RootList {
        selectors: Vec<ComplexSelector>,
        remaining: usize,
    },
    ComplexHead,
    ComplexTail {
        head: CompoundSelector,
        tail: Vec<(Combinator, CompoundSelector)>,
        pending_comb: Combinator,
        remaining: usize,
    },
    CompoundSimples {
        element: Option<ElementSelector>,
        simples: Vec<SimpleSelector>,
        remaining: usize,
    },
    CompoundPseudoElem {
        element: Option<ElementSelector>,
        simples: Vec<SimpleSelector>,
    },
    ComplexListPseudo {
        kind: ComplexListPseudoKind,
        prev_scope: SelScope,
        list: Vec<ComplexSelector>,
        remaining: usize,
    },
    HasPseudo {
        prev_scope: SelScope,
        rels: Vec<RelativeSelector>,
        pending_leading: Option<Combinator>,
        remaining: usize,
    },
    HostPseudo {
        is_context: bool,
        prev_scope: SelScope,
    },
    SlottedPseudoElem {
        prev_scope: SelScope,
    },
    ChainedPseudoElem {
        left: Option<Box<PseudoElement>>,
        chain_depth: usize,
    },
}

fn push_sel_frame(frames: &mut Vec<SelFrame>, frame: SelFrame) -> Result<(), SheetParseError> {
    if frames.len() >= MAX_SELECTOR_STACK_FRAMES {
        return Err(bad("compiled style blob nesting depth exceeds limit"));
    }
    frames.push(frame);
    Ok(())
}

fn read_opt_leading_combinator(
    r: &mut BlobReader<'_>,
) -> Result<Option<Combinator>, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(None),
        tag => Ok(Some(u8_to_combinator(tag - 1).ok_or_else(|| {
            bad("invalid RelativeSelector leading combinator")
        })?)),
    }
}

fn read_non_empty_str(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    err_msg: &'static str,
) -> Result<String, SheetParseError> {
    let s = r.read_owned_str(strings)?;
    if s.is_empty() {
        return Err(bad(err_msg));
    }
    Ok(s)
}

fn read_attr_selector(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<AttributeSelector, SheetParseError> {
    let namespace = u8_to_attr_ns(r.read_u8()?).ok_or_else(|| bad("invalid AttrNamespace tag"))?;
    let case_sensitivity =
        u8_to_attr_case(r.read_u8()?).ok_or_else(|| bad("invalid AttrCaseSensitivity tag"))?;
    let name = read_non_empty_str(
        r,
        strings,
        "empty attribute selector name in compiled style blob",
    )?;
    let matcher = match r.read_u8()? {
        0 => None,
        1 => Some(AttrMatcher::Exact(r.read_owned_str(strings)?)),
        2 => Some(AttrMatcher::Includes(r.read_owned_str(strings)?)),
        3 => Some(AttrMatcher::Prefix(r.read_owned_str(strings)?)),
        4 => Some(AttrMatcher::Suffix(r.read_owned_str(strings)?)),
        5 => Some(AttrMatcher::Substring(r.read_owned_str(strings)?)),
        6 => Some(AttrMatcher::DashMatch(r.read_owned_str(strings)?)),
        _ => return Err(bad("invalid AttrMatcher tag in compiled style blob")),
    };
    Ok(AttributeSelector {
        namespace,
        name,
        matcher,
        case_sensitivity,
    })
}

pub(super) fn read_selector_list(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    policy: SelectorDecodePolicy,
) -> Result<SelectorList, SheetParseError> {
    let root_count = r.read_count::<ComplexSelector>(MAX_BLOB_COLLECTION_LEN)?;
    if root_count == 0 {
        return Err(bad("empty SelectorList in compiled style blob"));
    }
    let mut frames: Vec<SelFrame> = Vec::new();
    push_sel_frame(
        &mut frames,
        SelFrame::RootList {
            selectors: Vec::with_capacity(root_count),
            remaining: root_count,
        },
    )?;
    let mut scope = SelScope {
        nesting_depth: 0,
        in_functional_pseudo: false,
        disallow_has: false,
    };
    let mut want = SelWant::Complex;

    loop {
        let mut completed: SelVal = match want {
            SelWant::Complex => {
                push_sel_frame(&mut frames, SelFrame::ComplexHead)?;
                want = SelWant::Compound;
                continue;
            }
            SelWant::Compound => {
                let element = match r.read_u8()? {
                    0 => None,
                    1 => Some(ElementSelector::Universal),
                    2 => Some(ElementSelector::Tag(read_non_empty_str(
                        r,
                        strings,
                        "empty ElementSelector::Tag in compiled style blob",
                    )?)),
                    3 => Some(ElementSelector::AnyNamespaceUniversal),
                    4 => Some(ElementSelector::AnyNamespaceTag(read_non_empty_str(
                        r,
                        strings,
                        "empty ElementSelector::AnyNamespaceTag in compiled style blob",
                    )?)),
                    5 => Some(ElementSelector::NoNamespaceUniversal),
                    6 => Some(ElementSelector::NoNamespaceTag(read_non_empty_str(
                        r,
                        strings,
                        "empty ElementSelector::NoNamespaceTag in compiled style blob",
                    )?)),
                    _ => return Err(bad("invalid ElementSelector tag in compiled style blob")),
                };
                let simple_count = r.read_count::<SimpleSelector>(MAX_BLOB_COLLECTION_LEN)?;
                if simple_count > 0 {
                    push_sel_frame(
                        &mut frames,
                        SelFrame::CompoundSimples {
                            element,
                            simples: Vec::with_capacity(simple_count),
                            remaining: simple_count,
                        },
                    )?;
                    want = SelWant::Simple;
                    continue;
                }
                if r.read_bool()? {
                    if scope.in_functional_pseudo {
                        return Err(bad(
                            "pseudo-element is not allowed inside functional pseudo in compiled style blob",
                        ));
                    }
                    push_sel_frame(
                        &mut frames,
                        SelFrame::CompoundPseudoElem {
                            element,
                            simples: Vec::new(),
                        },
                    )?;
                    want = SelWant::PseudoElement {
                        chain_depth: 0,
                        allow_chained: true,
                    };
                    continue;
                }
                if element.is_none() {
                    return Err(bad("empty CompoundSelector in compiled style blob"));
                }
                SelVal::Compound(CompoundSelector {
                    element,
                    simples: Vec::new(),
                    pseudo_element: None,
                })
            }
            SelWant::Simple => match r.read_u8()? {
                0 => {
                    return Err(bad(
                        "SimpleSelector::Nesting is forbidden in compiled style blob",
                    ));
                }
                1 => SelVal::Simple(SimpleSelector::Class(read_non_empty_str(
                    r,
                    strings,
                    "empty class selector name in compiled style blob",
                )?)),
                2 => SelVal::Simple(SimpleSelector::Id(read_non_empty_str(
                    r,
                    strings,
                    "empty id selector name in compiled style blob",
                )?)),
                3 => SelVal::Simple(SimpleSelector::Attribute(read_attr_selector(r, strings)?)),
                4 => match read_pseudo_class_step(r, strings, policy, &mut scope, &mut frames)? {
                    Ok(pc) => SelVal::Simple(SimpleSelector::PseudoClass(pc)),
                    Err(next_want) => {
                        want = next_want;
                        continue;
                    }
                },
                _ => return Err(bad("invalid SimpleSelector tag in compiled style blob")),
            },
            SelWant::PseudoElement {
                chain_depth,
                allow_chained,
            } => match r.read_u8()? {
                0 => {
                    r.charge_bytes(24)?;
                    SelVal::PseudoElement(PseudoElement::Before)
                }
                1 => {
                    r.charge_bytes(24)?;
                    SelVal::PseudoElement(PseudoElement::After)
                }
                2 => {
                    r.charge_bytes(24)?;
                    SelVal::PseudoElement(PseudoElement::Placeholder)
                }
                3 => {
                    r.charge_bytes(24)?;
                    SelVal::PseudoElement(PseudoElement::Selection)
                }
                4 => {
                    r.charge_bytes(24)?;
                    let s = read_non_empty_str(
                        r,
                        strings,
                        "empty PseudoElement::Other in compiled style blob",
                    )?;
                    SelVal::PseudoElement(PseudoElement::Other(s))
                }
                5 => {
                    let next_depth =
                        check_bounded_depth(scope.nesting_depth, policy.max_nesting_depth)?;
                    r.charge_bytes(std::mem::size_of::<CompoundSelector>())?;
                    let prev_scope = scope;
                    scope = SelScope {
                        nesting_depth: next_depth,
                        in_functional_pseudo: true,
                        disallow_has: true,
                    };
                    push_sel_frame(&mut frames, SelFrame::SlottedPseudoElem { prev_scope })?;
                    want = SelWant::Compound;
                    continue;
                }
                6 => {
                    if !allow_chained {
                        return Err(bad(
                            "PseudoElement::Chained must be left-associative in compiled style blob",
                        ));
                    }
                    let next_chain = check_bounded_depth(chain_depth, MAX_PSEUDO_ELEMENT_CHAIN)?;
                    r.charge_bytes(std::mem::size_of::<PseudoElement>().saturating_mul(2))?;
                    push_sel_frame(
                        &mut frames,
                        SelFrame::ChainedPseudoElem {
                            left: None,
                            chain_depth: next_chain,
                        },
                    )?;
                    want = SelWant::PseudoElement {
                        chain_depth: next_chain,
                        allow_chained: true,
                    };
                    continue;
                }
                _ => return Err(bad("invalid PseudoElement tag in compiled style blob")),
            },
        };

        loop {
            let Some(frame) = frames.pop() else {
                return Err(bad("internal selector decoder stack underflow"));
            };
            match (frame, completed) {
                (
                    SelFrame::RootList {
                        mut selectors,
                        mut remaining,
                    },
                    SelVal::Complex(sel),
                ) => {
                    selectors.push(sel);
                    remaining -= 1;
                    if remaining == 0 {
                        return Ok(SelectorList { selectors });
                    }
                    push_sel_frame(
                        &mut frames,
                        SelFrame::RootList {
                            selectors,
                            remaining,
                        },
                    )?;
                    want = SelWant::Complex;
                    break;
                }
                (SelFrame::ComplexHead, SelVal::Compound(head)) => {
                    let tail_len = r.read_count::<(Combinator, CompoundSelector)>(
                        policy.max_combinator_chain,
                    )?;
                    if tail_len == 0 {
                        completed = SelVal::Complex(ComplexSelector {
                            head,
                            tail: Vec::new(),
                        });
                    } else {
                        if head.pseudo_element.is_some() {
                            return Err(bad(
                                "pseudo-element is only allowed on subject compound in compiled style blob",
                            ));
                        }
                        let comb = u8_to_combinator(r.read_u8()?)
                            .ok_or_else(|| bad("invalid Combinator tag in compiled style blob"))?;
                        push_sel_frame(
                            &mut frames,
                            SelFrame::ComplexTail {
                                head,
                                tail: Vec::with_capacity(tail_len),
                                pending_comb: comb,
                                remaining: tail_len,
                            },
                        )?;
                        want = SelWant::Compound;
                        break;
                    }
                }
                (
                    SelFrame::ComplexTail {
                        head,
                        mut tail,
                        pending_comb,
                        mut remaining,
                    },
                    SelVal::Compound(comp),
                ) => {
                    if remaining > 1 && comp.pseudo_element.is_some() {
                        return Err(bad(
                            "pseudo-element is only allowed on subject compound in compiled style blob",
                        ));
                    }
                    tail.push((pending_comb, comp));
                    remaining -= 1;
                    if remaining == 0 {
                        completed = SelVal::Complex(ComplexSelector { head, tail });
                    } else {
                        let comb = u8_to_combinator(r.read_u8()?)
                            .ok_or_else(|| bad("invalid Combinator tag in compiled style blob"))?;
                        push_sel_frame(
                            &mut frames,
                            SelFrame::ComplexTail {
                                head,
                                tail,
                                pending_comb: comb,
                                remaining,
                            },
                        )?;
                        want = SelWant::Compound;
                        break;
                    }
                }
                (
                    SelFrame::CompoundSimples {
                        element,
                        mut simples,
                        mut remaining,
                    },
                    SelVal::Simple(s),
                ) => {
                    simples.push(s);
                    remaining -= 1;
                    if remaining > 0 {
                        push_sel_frame(
                            &mut frames,
                            SelFrame::CompoundSimples {
                                element,
                                simples,
                                remaining,
                            },
                        )?;
                        want = SelWant::Simple;
                        break;
                    }
                    if r.read_bool()? {
                        if scope.in_functional_pseudo {
                            return Err(bad(
                                "pseudo-element is not allowed inside functional pseudo in compiled style blob",
                            ));
                        }
                        push_sel_frame(
                            &mut frames,
                            SelFrame::CompoundPseudoElem { element, simples },
                        )?;
                        want = SelWant::PseudoElement {
                            chain_depth: 0,
                            allow_chained: true,
                        };
                        break;
                    }
                    completed = SelVal::Compound(CompoundSelector {
                        element,
                        simples,
                        pseudo_element: None,
                    });
                }
                (SelFrame::CompoundPseudoElem { element, simples }, SelVal::PseudoElement(pe)) => {
                    completed = SelVal::Compound(CompoundSelector {
                        element,
                        simples,
                        pseudo_element: Some(pe),
                    });
                }
                (
                    SelFrame::ComplexListPseudo {
                        kind,
                        prev_scope,
                        mut list,
                        mut remaining,
                    },
                    SelVal::Complex(sel),
                ) => {
                    list.push(sel);
                    remaining -= 1;
                    if remaining > 0 {
                        push_sel_frame(
                            &mut frames,
                            SelFrame::ComplexListPseudo {
                                kind,
                                prev_scope,
                                list,
                                remaining,
                            },
                        )?;
                        want = SelWant::Complex;
                        break;
                    }
                    scope = prev_scope;
                    let pc = match kind {
                        ComplexListPseudoKind::NthChildOf(ab) => PseudoClass::NthChildOf(ab, list),
                        ComplexListPseudoKind::NthLastChildOf(ab) => {
                            PseudoClass::NthLastChildOf(ab, list)
                        }
                        ComplexListPseudoKind::Not => PseudoClass::Not(list),
                        ComplexListPseudoKind::Is => PseudoClass::Is(list),
                        ComplexListPseudoKind::Where => PseudoClass::Where(list),
                    };
                    completed = SelVal::Simple(SimpleSelector::PseudoClass(pc));
                }
                (
                    SelFrame::HasPseudo {
                        prev_scope,
                        mut rels,
                        pending_leading,
                        mut remaining,
                    },
                    SelVal::Complex(selector),
                ) => {
                    rels.push(RelativeSelector {
                        leading: pending_leading,
                        selector,
                    });
                    remaining -= 1;
                    if remaining > 0 {
                        let next_leading = read_opt_leading_combinator(r)?;
                        push_sel_frame(
                            &mut frames,
                            SelFrame::HasPseudo {
                                prev_scope,
                                rels,
                                pending_leading: next_leading,
                                remaining,
                            },
                        )?;
                        want = SelWant::Complex;
                        break;
                    }
                    scope = prev_scope;
                    completed = SelVal::Simple(SimpleSelector::PseudoClass(PseudoClass::Has(rels)));
                }
                (
                    SelFrame::HostPseudo {
                        is_context,
                        prev_scope,
                    },
                    SelVal::Compound(comp),
                ) => {
                    scope = prev_scope;
                    let pc = if is_context {
                        PseudoClass::HostContext(Box::new(comp))
                    } else {
                        PseudoClass::HostSelector(Box::new(comp))
                    };
                    completed = SelVal::Simple(SimpleSelector::PseudoClass(pc));
                }
                (SelFrame::SlottedPseudoElem { prev_scope }, SelVal::Compound(comp)) => {
                    scope = prev_scope;
                    completed = SelVal::PseudoElement(PseudoElement::Slotted(Box::new(comp)));
                }
                (SelFrame::ChainedPseudoElem { left, chain_depth }, SelVal::PseudoElement(pe)) => {
                    match left {
                        None => {
                            push_sel_frame(
                                &mut frames,
                                SelFrame::ChainedPseudoElem {
                                    left: Some(Box::new(pe)),
                                    chain_depth,
                                },
                            )?;
                            want = SelWant::PseudoElement {
                                chain_depth,
                                allow_chained: false,
                            };
                            break;
                        }
                        Some(first) => {
                            completed =
                                SelVal::PseudoElement(PseudoElement::Chained(first, Box::new(pe)));
                        }
                    }
                }
                _ => {
                    return Err(bad(
                        "internal selector decoder state mismatch in compiled style blob",
                    ));
                }
            }
        }
    }
}

fn read_pseudo_class_step(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    policy: SelectorDecodePolicy,
    scope: &mut SelScope,
    frames: &mut Vec<SelFrame>,
) -> Result<Result<PseudoClass, SelWant>, SheetParseError> {
    let tag = r.read_u8()?;
    let leaf = match tag {
        0 => PseudoClass::Hover,
        1 => PseudoClass::Focus,
        2 => PseudoClass::FocusVisible,
        3 => PseudoClass::FocusWithin,
        4 => PseudoClass::Active,
        5 => PseudoClass::Disabled,
        6 => PseudoClass::Enabled,
        7 => PseudoClass::Checked,
        8 => PseudoClass::Indeterminate,
        9 => PseudoClass::PlaceholderShown,
        10 => PseudoClass::Autofill,
        11 => PseudoClass::Optional,
        12 => PseudoClass::Required,
        13 => PseudoClass::Valid,
        14 => PseudoClass::Invalid,
        15 => PseudoClass::UserValid,
        16 => PseudoClass::UserInvalid,
        17 => PseudoClass::InRange,
        18 => PseudoClass::OutOfRange,
        19 => PseudoClass::ReadOnly,
        20 => PseudoClass::ReadWrite,
        21 => PseudoClass::Empty,
        22 => PseudoClass::Target,
        23 => PseudoClass::AnyLink,
        24 => PseudoClass::Link,
        25 => PseudoClass::Visited,
        26 => PseudoClass::Inert,
        27 => PseudoClass::Open,
        28 => PseudoClass::PopoverOpen,
        29 => PseudoClass::Defined,
        30 => PseudoClass::Modal,
        31 => PseudoClass::Fullscreen,
        32 => PseudoClass::Vendor(read_non_empty_str(
            r,
            strings,
            "empty PseudoClass::Vendor in compiled style blob",
        )?),
        33 => PseudoClass::Default,
        34 => PseudoClass::Scope,
        35 => PseudoClass::Root,
        36 => PseudoClass::Host,
        37 => PseudoClass::FirstChild,
        38 => PseudoClass::LastChild,
        39 => PseudoClass::OnlyChild,
        40 => PseudoClass::FirstOfType,
        41 => PseudoClass::LastOfType,
        42 => PseudoClass::OnlyOfType,
        43 => PseudoClass::NthChild(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        }),
        44 | 46 | 51 | 52 | 53 => {
            let next_depth = check_bounded_depth(scope.nesting_depth, policy.max_nesting_depth)?;
            let kind = match tag {
                44 => ComplexListPseudoKind::NthChildOf(AnPlusB {
                    a: r.read_i32()?,
                    b: r.read_i32()?,
                }),
                46 => ComplexListPseudoKind::NthLastChildOf(AnPlusB {
                    a: r.read_i32()?,
                    b: r.read_i32()?,
                }),
                51 => ComplexListPseudoKind::Not,
                52 => ComplexListPseudoKind::Is,
                _ => ComplexListPseudoKind::Where,
            };
            let n = r.read_count::<ComplexSelector>(MAX_BLOB_COLLECTION_LEN)?;
            if n == 0 {
                return match kind {
                    ComplexListPseudoKind::Is => Ok(Ok(PseudoClass::Is(Vec::new()))),
                    ComplexListPseudoKind::Where => Ok(Ok(PseudoClass::Where(Vec::new()))),
                    _ => Err(bad(
                        "empty selector list in functional pseudo-class in compiled style blob",
                    )),
                };
            }
            let prev_scope = *scope;
            *scope = SelScope {
                nesting_depth: next_depth,
                in_functional_pseudo: true,
                disallow_has: prev_scope.disallow_has,
            };
            push_sel_frame(
                frames,
                SelFrame::ComplexListPseudo {
                    kind,
                    prev_scope,
                    list: Vec::with_capacity(n),
                    remaining: n,
                },
            )?;
            return Ok(Err(SelWant::Complex));
        }
        45 => PseudoClass::NthLastChild(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        }),
        47 => PseudoClass::NthOfType(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        }),
        48 => PseudoClass::NthLastOfType(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        }),
        49 => PseudoClass::Dir(
            u8_to_text_dir(r.read_u8()?).ok_or_else(|| bad("invalid TextDirection tag"))?,
        ),
        50 => {
            let n = r.read_count::<String>(MAX_BLOB_COLLECTION_LEN)?;
            if n == 0 {
                return Err(bad("empty :lang() tag list in compiled style blob"));
            }
            let mut langs = Vec::with_capacity(n);
            for _ in 0..n {
                langs.push(read_non_empty_str(
                    r,
                    strings,
                    "empty :lang() tag in compiled style blob",
                )?);
            }
            PseudoClass::Lang(langs)
        }
        54 => {
            // `FULL_CASCADE` 去糖 CSS Nesting 允许在 `:has(&)`/`:host(&)`/`:host-context(&)`/`::slotted(&)`
            // 中由父选择器替换带入含 `:has()` 的 `:is(...)`；仅在 `CURRENT` 严格策略下拒绝。
            if policy.enforce_no_nested_has && scope.disallow_has {
                return Err(bad("nested :has() is not allowed in compiled style blob"));
            }
            let next_depth = check_bounded_depth(scope.nesting_depth, policy.max_nesting_depth)?;
            let n = r.read_count::<RelativeSelector>(MAX_BLOB_COLLECTION_LEN)?;
            if n == 0 {
                return Err(bad("empty :has() selector list in compiled style blob"));
            }
            let first_leading = read_opt_leading_combinator(r)?;
            let prev_scope = *scope;
            *scope = SelScope {
                nesting_depth: next_depth,
                in_functional_pseudo: true,
                disallow_has: true,
            };
            push_sel_frame(
                frames,
                SelFrame::HasPseudo {
                    prev_scope,
                    rels: Vec::with_capacity(n),
                    pending_leading: first_leading,
                    remaining: n,
                },
            )?;
            return Ok(Err(SelWant::Complex));
        }
        55 | 56 => {
            let next_depth = check_bounded_depth(scope.nesting_depth, policy.max_nesting_depth)?;
            r.charge_bytes(std::mem::size_of::<CompoundSelector>())?;
            let prev_scope = *scope;
            *scope = SelScope {
                nesting_depth: next_depth,
                in_functional_pseudo: true,
                disallow_has: true,
            };
            push_sel_frame(
                frames,
                SelFrame::HostPseudo {
                    is_context: tag == 56,
                    prev_scope,
                },
            )?;
            return Ok(Err(SelWant::Compound));
        }
        _ => return Err(bad("invalid PseudoClass tag in compiled style blob")),
    };
    Ok(Ok(leaf))
}
