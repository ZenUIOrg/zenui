//! S01 `CURRENT` 能力矩阵的迭代选择器结构校验（零调用栈递归，覆盖 `Strict`/`Lowered`/`StrictWithNesting`）。

use zenui_css_value_parse::selector::{
    AttrCaseSensitivity, AttrMatcher, AttrNamespace, Combinator, ComplexSelector, CompoundSelector,
    ElementSelector, MAX_COMBINATOR_CHAIN, PseudoClass, PseudoElement, SelectorList,
    SimpleSelector, TextDirection, ZENUI_ELEMENTS,
};

use super::capability::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus, SelectorCheckMode,
};

struct ComplexCheckItem<'a> {
    sel: &'a ComplexSelector,
    in_has: bool,
    in_not: bool,
    allow_subject_pe: bool,
}

/// 按指定 [`SelectorCheckMode`] 迭代校验选择器列表的全部结构、组合符链上限、元素、属性、伪元素与伪类约束。
pub(super) fn check_selector_list_with_mode(
    matrix: CapabilityMatrix,
    list: &SelectorList,
    mode: SelectorCheckMode,
) -> Result<(), CapabilityError> {
    if matches!(matrix.profile(), CapabilityProfile::FullCascade) {
        return Ok(());
    }
    if list.selectors.is_empty() {
        return Err(CapabilityError::new(
            "(empty selector list)",
            CapabilityStatus::Unsupported {
                reason: crate::cascade::capability::cap_reason!(
                    "empty or forgiving-pruned selector lists are outside ZenUI's restricted selector profile"
                ),
                suggestion: crate::cascade::capability::cap_hint!(
                    "provide at least one valid ZenUI selector"
                ),
            },
        ));
    }
    let mut stack: Vec<ComplexCheckItem<'_>> = list
        .selectors
        .iter()
        .rev()
        .map(|sel| ComplexCheckItem {
            sel,
            in_has: false,
            in_not: false,
            allow_subject_pe: true,
        })
        .collect();

    while let Some(item) = stack.pop() {
        let sel = item.sel;
        if sel.tail.len() > MAX_COMBINATOR_CHAIN {
            return Err(CapabilityError::new(
                "(combinator chain)",
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "combinator chain exceeds ZenUI's restricted selector profile bound"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "simplify selector combinator chains to at most 64 combinators"
                    ),
                },
            ));
        }
        let head_is_subject = sel.tail.is_empty();
        check_compound_selector(
            matrix,
            &sel.head,
            mode,
            item.in_has,
            item.in_not,
            item.allow_subject_pe && head_is_subject,
            &mut stack,
        )?;
        let last_idx = sel.tail.len().saturating_sub(1);
        for (idx, (_, compound)) in sel.tail.iter().enumerate() {
            check_compound_selector(
                matrix,
                compound,
                mode,
                item.in_has,
                item.in_not,
                item.allow_subject_pe && idx == last_idx,
                &mut stack,
            )?;
        }
    }
    Ok(())
}

fn check_compound_selector<'a>(
    matrix: CapabilityMatrix,
    compound: &'a CompoundSelector,
    mode: SelectorCheckMode,
    in_has: bool,
    in_not: bool,
    allow_pseudo_element: bool,
    stack: &mut Vec<ComplexCheckItem<'a>>,
) -> Result<(), CapabilityError> {
    if let Some(el) = &compound.element {
        match el {
            ElementSelector::Universal => {}
            ElementSelector::Tag(tag) => {
                // 零分配按 ASCII 大小写无关比对受支持元件名，并在诊断截断超长标签，
                // 避免伪造载荷借 40 MiB 标签名触发额外小写复制或错误串拷贝。
                if !ZENUI_ELEMENTS
                    .iter()
                    .any(|known| tag.eq_ignore_ascii_case(known))
                {
                    let diag_tag = if tag.len() <= 128 {
                        tag.as_str()
                    } else {
                        "(oversized element tag)"
                    };
                    return Err(CapabilityError::new(
                        diag_tag,
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "HTML or unknown element tags are outside ZenUI's widget vocabulary"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use a ZenUI widget element name (e.g. `view`, `text`, `button`) or a class selector"
                            ),
                        },
                    ));
                }
            }
            ElementSelector::AnyNamespaceUniversal
            | ElementSelector::AnyNamespaceTag(_)
            | ElementSelector::NoNamespaceUniversal
            | ElementSelector::NoNamespaceTag(_) => {
                return Err(CapabilityError::new(
                    "namespace selector",
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "XML namespace selectors are outside ZenUI's selector model"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "use plain ZenUI element or class selectors without namespace prefixes"
                        ),
                    },
                ));
            }
        }
    }
    if let Some(pe) = &compound.pseudo_element {
        let name = match pe {
            PseudoElement::Before => "::before".to_owned(),
            PseudoElement::After => "::after".to_owned(),
            PseudoElement::Placeholder => "::placeholder".to_owned(),
            PseudoElement::Selection => "::selection".to_owned(),
            PseudoElement::Other(other) => {
                if other.len() <= 128 {
                    format!("::{other}")
                } else {
                    "::(oversized pseudo-element)".to_owned()
                }
            }
            PseudoElement::Slotted(_) => "::slotted(...)".to_owned(),
            PseudoElement::Chained(_, _) => "::chained-pseudo-element".to_owned(),
        };
        let status = matrix.pseudo_element_status(pe);
        if !status.is_supported() {
            return Err(CapabilityError::new(name, status));
        }
        if !allow_pseudo_element {
            return Err(CapabilityError::new(
                name,
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "pseudo-elements are only allowed on the rightmost top-level subject compound (not inside `:is()`/`:where()`/`:not()`/`:has()` or non-subject compounds)"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "place `::before`, `::after`, `::placeholder`, or `::selection` on the final selector subject"
                    ),
                },
            ));
        }
    }
    for simple in &compound.simples {
        if matches!(simple, SimpleSelector::Nesting) && mode != SelectorCheckMode::StrictWithNesting
        {
            return Err(CapabilityError::new(
                "&",
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "unresolved nesting selector `&` is not allowed in top-level or lowered `CURRENT` selectors"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "resolve `&` to a concrete ZenUI selector or use nesting inside a CSS rule block"
                    ),
                },
            ));
        }
        if let SimpleSelector::Attribute(attr) = simple {
            let attr_name = if attr.name.len() <= 128 {
                attr.name.as_str()
            } else {
                "(oversized attribute)"
            };
            if attr.namespace != AttrNamespace::Default {
                return Err(CapabilityError::new(
                    format!("[{attr_name}]"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "XML namespace attribute selectors are outside ZenUI's selector model"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "use plain attribute selectors such as `[data-state=open]`"
                        ),
                    },
                ));
            }
            if matches!(attr.matcher, Some(AttrMatcher::DashMatch(_))) {
                return Err(CapabilityError::new(
                    format!("[{attr_name}|=...]"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "attribute dash-match `|=` is outside ZenUI's restricted selector profile"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "use `=`, `^=`, `~=`, `$=`, or `*=` attribute matchers"
                        ),
                    },
                ));
            }
        }
        if let SimpleSelector::PseudoClass(pc) = simple {
            match pc {
                PseudoClass::Not(list) => {
                    if list.is_empty() {
                        return Err(CapabilityError::new(
                            ":not()",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "empty `:not()` selector list is outside ZenUI's restricted selector profile"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "provide at least one valid compound selector inside `:not(...)`"
                                ),
                            },
                        ));
                    }
                    for inner in list.iter().rev() {
                        if !inner.tail.is_empty() {
                            return Err(CapabilityError::new(
                                ":not(...)",
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`:not(...)` only accepts compound selectors in ZenUI's restricted selector profile"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "negate a single compound selector without combinators inside `:not(...)`"
                                    ),
                                },
                            ));
                        }
                        stack.push(ComplexCheckItem {
                            sel: inner,
                            in_has,
                            in_not: true,
                            allow_subject_pe: false,
                        });
                    }
                }
                PseudoClass::Is(list) | PseudoClass::Where(list) => {
                    let fn_name = if matches!(pc, PseudoClass::Is(_)) {
                        ":is()"
                    } else {
                        ":where()"
                    };
                    if list.is_empty() {
                        return Err(CapabilityError::new(
                            fn_name,
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "empty or forgiving-pruned `:is()`/`:where()` is outside ZenUI's restricted selector profile"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "provide at least one valid ZenUI selector branch"
                                ),
                            },
                        ));
                    }
                    let allow_combinators = mode == SelectorCheckMode::Lowered
                        && ((!in_has && !in_not) || is_lowered_inherited_state_primitive(pc));
                    for inner in list.iter().rev() {
                        if !allow_combinators && !inner.tail.is_empty() {
                            return Err(CapabilityError::new(
                                fn_name,
                                CapabilityStatus::Unsupported {
                                    reason: if in_has || in_not {
                                        "`:is()`/`:where()` with combinators cannot be nested inside `:has(...)` or `:not(...)` in ZenUI's restricted selector profile"
                                    } else {
                                        "`:is()`/`:where()` only accepts compound selectors in ZenUI's restricted selector profile"
                                    },
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "avoid combinators inside `:is()`/`:where()` or keep them outside `:has(...)`/`:not(...)`"
                                    ),
                                },
                            ));
                        }
                        stack.push(ComplexCheckItem {
                            sel: inner,
                            in_has,
                            in_not,
                            allow_subject_pe: false,
                        });
                    }
                }
                PseudoClass::NthChildOf(_, _) | PseudoClass::NthLastChildOf(_, _) => {
                    return Err(CapabilityError::new(
                        ":nth-child(... of ...)",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "`:nth-child(... of S)` selector filtering is outside ZenUI's restricted selector profile"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use plain `:nth-child(An+B)` or class-based styling"
                            ),
                        },
                    ));
                }
                PseudoClass::Dir(TextDirection::Other) => {
                    return Err(CapabilityError::new(
                        ":dir(...)",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "`:dir(...)` only accepts `ltr` or `rtl` in ZenUI"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use `:dir(ltr)` or `:dir(rtl)`"
                            ),
                        },
                    ));
                }
                PseudoClass::Has(list) => {
                    if in_has {
                        return Err(CapabilityError::new(
                            ":has(:has(...))",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "nested `:has()` inside `:has()` is forbidden"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "remove nested `:has()` selectors"
                                ),
                            },
                        ));
                    }
                    if list.is_empty() {
                        return Err(CapabilityError::new(
                            ":has()",
                            CapabilityStatus::Unsupported {
                                reason: crate::cascade::capability::cap_reason!(
                                    "empty `:has()` selector list is outside ZenUI's restricted selector profile"
                                ),
                                suggestion: crate::cascade::capability::cap_hint!(
                                    "provide at least one bounded relative selector inside `:has(...)`"
                                ),
                            },
                        ));
                    }
                    for rel in list.iter().rev() {
                        if rel.leading == Some(Combinator::SubsequentSibling)
                            || !rel.selector.tail.is_empty()
                        {
                            return Err(CapabilityError::new(
                                ":has(...)",
                                CapabilityStatus::Unsupported {
                                    reason: crate::cascade::capability::cap_reason!(
                                        "`:has()` in ZenUI's restricted selector profile only allows a single compound selector with optional `>` or `+` combinator"
                                    ),
                                    suggestion: crate::cascade::capability::cap_hint!(
                                        "use `:has(.a)`, `:has(> .a)`, or `:has(+ .a)` without `~` or chained combinators"
                                    ),
                                },
                            ));
                        }
                        stack.push(ComplexCheckItem {
                            sel: &rel.selector,
                            in_has: true,
                            in_not,
                            allow_subject_pe: false,
                        });
                    }
                }
                PseudoClass::Visited
                | PseudoClass::Target
                | PseudoClass::Autofill
                | PseudoClass::AnyLink
                | PseudoClass::Link => {
                    let css_name = match pc {
                        PseudoClass::Visited => ":visited",
                        PseudoClass::Target => ":target",
                        PseudoClass::Autofill => ":autofill",
                        PseudoClass::AnyLink => ":any-link",
                        _ => ":link",
                    };
                    return Err(CapabilityError::new(
                        css_name,
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "browser navigation/autofill pseudo-classes do not apply to native desktop widgets"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "express widget state with `data-*` attributes or supported state pseudo-classes"
                            ),
                        },
                    ));
                }
                PseudoClass::PopoverOpen => {
                    return Err(CapabilityError::new(
                        ":popover-open",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "HTML `:popover-open` is outside ZenUI's selector model"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use `data-[state=open]` on overlay/popover roots"
                            ),
                        },
                    ));
                }
                PseudoClass::Defined | PseudoClass::Modal | PseudoClass::Fullscreen => {
                    let css_name = match pc {
                        PseudoClass::Defined => ":defined",
                        PseudoClass::Modal => ":modal",
                        _ => ":fullscreen",
                    };
                    return Err(CapabilityError::new(
                        css_name,
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "HTML document/custom-element/top-layer pseudo-classes are outside ZenUI's selector model"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "express widget or dialog state with `data-*` attributes or supported state pseudo-classes"
                            ),
                        },
                    ));
                }
                PseudoClass::Vendor(name) => {
                    let reason = if name.starts_with('-') {
                        "browser vendor pseudo-classes do not apply to native desktop widgets"
                    } else {
                        "HTML media/cue/window runtime pseudo-classes do not apply to native desktop widgets"
                    };
                    let diag_name = if name.len() <= 128 {
                        format!(":{name}")
                    } else {
                        ":(oversized pseudo-class)".to_owned()
                    };
                    return Err(CapabilityError::new(
                        diag_name,
                        CapabilityStatus::Unsupported {
                            reason,
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use standard supported pseudo-classes or `data-*` attributes"
                            ),
                        },
                    ));
                }
                PseudoClass::Lang(_) => {
                    return Err(CapabilityError::new(
                        ":lang(...)",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "`:lang(...)` selector matching is outside ZenUI's restricted selector profile"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use explicit `data-*` attributes or `[lang=...]`"
                            ),
                        },
                    ));
                }
                PseudoClass::Default
                | PseudoClass::UserValid
                | PseudoClass::UserInvalid
                | PseudoClass::Inert => {
                    let name = match pc {
                        PseudoClass::Default => ":default",
                        PseudoClass::UserValid => ":user-valid",
                        PseudoClass::UserInvalid => ":user-invalid",
                        PseudoClass::Inert => ":inert",
                        _ => unreachable!(),
                    };
                    return Err(CapabilityError::new(
                        name,
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "this pseudo-class has no committed semantic fact in ZenUI's S01 snapshot"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "use explicit `data-*` attributes or supported interactive/form pseudo-classes"
                            ),
                        },
                    ));
                }
                PseudoClass::Host | PseudoClass::HostSelector(_) | PseudoClass::HostContext(_) => {
                    return Err(CapabilityError::new(
                        ":host",
                        CapabilityStatus::Unsupported {
                            reason: crate::cascade::capability::cap_reason!(
                                "Shadow DOM `:host` does not apply in ZenUI's native widget tree"
                            ),
                            suggestion: crate::cascade::capability::cap_hint!(
                                "target the component root with a `css!` class hook or `:scope`"
                            ),
                        },
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// 精确识别前端在 `:has()`/`:not()` 内下沉继承状态时允许放行的 3 个封闭 AST 原语：
/// `:is([inert], [inert] *)`、`:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)` 与
/// `:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)`。
fn is_lowered_inherited_state_primitive(pc: &PseudoClass) -> bool {
    match pc {
        PseudoClass::Is(list) => {
            matches!(
                list.as_slice(),
                [first, second]
                    if first.tail.is_empty()
                        && is_inert_attr_compound(&first.head)
                        && is_inert_attr_compound(&second.head)
                        && is_descendant_universal_tail(&second.tail)
            )
        }
        PseudoClass::Where(list) => {
            let [first, second, third] = list.as_slice() else {
                return false;
            };
            let Some(dir) = dir_pseudo_direction(&first.head) else {
                return false;
            };
            first.tail.is_empty()
                && second.tail.is_empty()
                && is_dir_attr_compound(&second.head, dir)
                && is_dir_attr_compound(&third.head, dir)
                && is_descendant_universal_tail(&third.tail)
        }
        _ => false,
    }
}

fn is_inert_attr_compound(c: &CompoundSelector) -> bool {
    c.element.is_none()
        && c.pseudo_element.is_none()
        && matches!(
            c.simples.as_slice(),
            [SimpleSelector::Attribute(attr)]
                if attr.namespace == AttrNamespace::Default
                    && attr.name == "inert"
                    && attr.matcher.is_none()
                    && attr.case_sensitivity == AttrCaseSensitivity::Default
        )
}

fn dir_pseudo_direction(c: &CompoundSelector) -> Option<&'static str> {
    if c.element.is_some() || c.pseudo_element.is_some() {
        return None;
    }
    match c.simples.as_slice() {
        [SimpleSelector::PseudoClass(PseudoClass::Dir(TextDirection::Ltr))] => Some("ltr"),
        [SimpleSelector::PseudoClass(PseudoClass::Dir(TextDirection::Rtl))] => Some("rtl"),
        _ => None,
    }
}

fn is_dir_attr_compound(c: &CompoundSelector, expected: &str) -> bool {
    c.element.is_none()
        && c.pseudo_element.is_none()
        && matches!(
            c.simples.as_slice(),
            [SimpleSelector::Attribute(attr)]
                if attr.namespace == AttrNamespace::Default
                    && attr.name == "dir"
                    && matches!(&attr.matcher, Some(AttrMatcher::Exact(val)) if val == expected)
                    && attr.case_sensitivity == AttrCaseSensitivity::Default
        )
}

fn is_descendant_universal_tail(tail: &[(Combinator, CompoundSelector)]) -> bool {
    matches!(
        tail,
        [(Combinator::Descendant, c)]
            if c.element == Some(ElementSelector::Universal)
                && c.simples.is_empty()
                && c.pseudo_element.is_none()
    )
}
