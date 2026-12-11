//! CSS Nesting Level 1 嵌套选择器展开与预算控制。

use crate::lexer::ParseError;
use crate::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, RelativeSelector, SelectorList,
    SimpleSelector, selector_contains_pseudo_element,
};

fn compound_has_nesting(comp: &CompoundSelector) -> bool {
    comp.simples.iter().any(|s| match s {
        SimpleSelector::Nesting => true,
        SimpleSelector::PseudoClass(
            PseudoClass::Is(list)
            | PseudoClass::Where(list)
            | PseudoClass::Not(list)
            | PseudoClass::NthChildOf(_, list)
            | PseudoClass::NthLastChildOf(_, list),
        ) => list.iter().any(complex_has_nesting),
        SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
            rels.iter().any(|r| complex_has_nesting(&r.selector))
        }
        _ => false,
    })
}

fn complex_has_nesting(sel: &ComplexSelector) -> bool {
    compound_has_nesting(&sel.head) || sel.tail.iter().any(|(_, c)| compound_has_nesting(c))
}

fn list_has_nesting(list: &SelectorList) -> bool {
    list.selectors.iter().any(complex_has_nesting)
}

/// CSS 嵌套选择器展开后允许的最大复合选择器节点总数，防止 `& &` 指数膨胀。
const MAX_DESUGARED_SELECTOR_NODES: usize = 1024;

fn count_complex_nodes(sel: &ComplexSelector) -> usize {
    let mut n = 1usize;
    n = n.saturating_add(count_compound_nodes(&sel.head));
    for (_, comp) in &sel.tail {
        n = n.saturating_add(count_compound_nodes(comp));
    }
    n
}

fn count_compound_nodes(comp: &CompoundSelector) -> usize {
    let mut n = 1usize;
    for s in &comp.simples {
        match s {
            SimpleSelector::PseudoClass(
                PseudoClass::Is(list)
                | PseudoClass::Where(list)
                | PseudoClass::Not(list)
                | PseudoClass::NthChildOf(_, list)
                | PseudoClass::NthLastChildOf(_, list),
            ) => {
                for c in list {
                    n = n.saturating_add(count_complex_nodes(c));
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                for r in rels {
                    n = n.saturating_add(count_complex_nodes(&r.selector));
                }
            }
            _ => {}
        }
    }
    n
}

/// 按 CSS Nesting Level 1 将顶层选择器中的 `&` 展开为 `:where(:scope)`（匹配 `:scope` 且特异性为
/// `(0, 0, 0)`，与 Chrome 一致），保证 `ParsedSheet` 产出的最终规则不含未解析的 `SimpleSelector::Nesting`。
pub(crate) fn desugar_top_level_nesting(
    list: SelectorList,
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
    let mut remaining = MAX_DESUGARED_SELECTOR_NODES;
    let mut selectors = Vec::with_capacity(list.selectors.len());
    for sel in &list.selectors {
        let mut replaced = false;
        selectors.push(replace_nesting_in_complex(
            sel,
            &scope_parent,
            1,
            true,
            &mut replaced,
            &mut remaining,
            offset,
        )?);
    }
    Ok(SelectorList { selectors })
}

/// 按 CSS Nesting Level 1 把嵌套相对选择器列表相对父选择器展开：
/// - 按 `:is()` 宽容列表语义过滤掉含伪元素的父选择器（伪元素不能出现在 `:is(...)` 中，
///   全为伪元素父选择器时返回 `Ok(None)`，保持 [`SelectorList`] 始终非空的不变量；
///   对于 `.a::before { .b {} }` / `&.b` / `> .b` 与 Chrome 一致不匹配，
///   伪元素父级下的 `:not(&)` / `:is(&, .b)` 当前按死规则保守丢弃）；
/// - 若分支带前导组合符（`>` / `+` / `~`），先替换内部 `&`，再总是前置 `:is(<parent>) <comb>`；
/// - 否则若分支含 `&`，每处 `&` 替换为 `:is(<parent>)`（保留最大特异性）；
/// - 否则作为隐式后代选择器前置 `:is(<parent>) `。
pub(crate) fn desugar_nested_selector_list(
    parent: &SelectorList,
    nested: &[RelativeSelector],
    offset: usize,
) -> Result<Option<SelectorList>, ParseError> {
    let effective_selectors: Vec<ComplexSelector> = parent
        .selectors
        .iter()
        .filter(|sel| !selector_contains_pseudo_element(sel))
        .cloned()
        .collect();
    if effective_selectors.is_empty() {
        return Ok(None);
    }
    let effective_parent = SelectorList {
        selectors: effective_selectors,
    };
    let parent_cost: usize = effective_parent
        .selectors
        .iter()
        .map(count_complex_nodes)
        .fold(0usize, usize::saturating_add);
    let mut remaining = MAX_DESUGARED_SELECTOR_NODES;
    let mut selectors = Vec::with_capacity(nested.len());
    for rel in nested {
        let mut replaced = false;
        let desugared = replace_nesting_in_complex(
            &rel.selector,
            &effective_parent,
            parent_cost,
            false,
            &mut replaced,
            &mut remaining,
            offset,
        )?;
        if let Some(leading_comb) = rel.leading {
            if remaining < parent_cost.max(1) {
                return Err(ParseError::new(
                    "nested selector expansion exceeds maximum node budget",
                    offset,
                ));
            }
            remaining -= parent_cost.max(1);
            let mut tail = Vec::with_capacity(desugared.tail.len() + 1);
            tail.push((leading_comb, desugared.head));
            tail.extend(desugared.tail);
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
            if remaining < parent_cost.max(1) {
                return Err(ParseError::new(
                    "nested selector expansion exceeds maximum node budget",
                    offset,
                ));
            }
            remaining -= parent_cost.max(1);
            let mut tail = Vec::with_capacity(desugared.tail.len() + 1);
            tail.push((Combinator::Descendant, desugared.head));
            tail.extend(desugared.tail);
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
    Ok(Some(SelectorList { selectors }))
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
    let head = replace_nesting_in_compound(
        &sel.head,
        parent,
        parent_cost,
        use_where,
        replaced,
        remaining,
        offset,
    )?;
    let mut tail = Vec::with_capacity(sel.tail.len());
    for (comb, comp) in &sel.tail {
        tail.push((
            *comb,
            replace_nesting_in_compound(
                comp,
                parent,
                parent_cost,
                use_where,
                replaced,
                remaining,
                offset,
            )?,
        ));
    }
    Ok(ComplexSelector { head, tail })
}

fn replace_nesting_in_compound(
    comp: &CompoundSelector,
    parent: &SelectorList,
    parent_cost: usize,
    use_where: bool,
    replaced: &mut bool,
    remaining: &mut usize,
    offset: usize,
) -> Result<CompoundSelector, ParseError> {
    if *remaining == 0 {
        return Err(ParseError::new(
            "nested selector expansion exceeds maximum node budget",
            offset,
        ));
    }
    *remaining -= 1;
    let mut simples = Vec::with_capacity(comp.simples.len());
    for s in &comp.simples {
        let next = match s {
            SimpleSelector::Nesting => {
                let cost = parent_cost.max(1);
                if *remaining < cost {
                    return Err(ParseError::new(
                        "nested selector expansion exceeds maximum node budget",
                        offset,
                    ));
                }
                *remaining -= cost;
                *replaced = true;
                if use_where {
                    SimpleSelector::PseudoClass(PseudoClass::Where(parent.selectors.clone()))
                } else {
                    SimpleSelector::PseudoClass(PseudoClass::Is(parent.selectors.clone()))
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::Is(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::Is(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::Where(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::Where(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::Not(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::NthChildOf(ab, list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::NthChildOf(*ab, out))
            }
            SimpleSelector::PseudoClass(PseudoClass::NthLastChildOf(ab, list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::NthLastChildOf(*ab, out))
            }
            SimpleSelector::PseudoClass(PseudoClass::Has(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for rel in list {
                    out.push(RelativeSelector {
                        leading: rel.leading,
                        selector: replace_nesting_in_complex(
                            &rel.selector,
                            parent,
                            parent_cost,
                            use_where,
                            replaced,
                            remaining,
                            offset,
                        )?,
                    });
                }
                SimpleSelector::PseudoClass(PseudoClass::Has(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                SimpleSelector::PseudoClass(PseudoClass::HostSelector(Box::new(
                    replace_nesting_in_compound(
                        inner,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?,
                )))
            }
            SimpleSelector::PseudoClass(PseudoClass::HostContext(inner)) => {
                SimpleSelector::PseudoClass(PseudoClass::HostContext(Box::new(
                    replace_nesting_in_compound(
                        inner,
                        parent,
                        parent_cost,
                        use_where,
                        replaced,
                        remaining,
                        offset,
                    )?,
                )))
            }
            other => other.clone(),
        };
        simples.push(next);
    }
    let pseudo_element = match &comp.pseudo_element {
        Some(pe) => Some(replace_nesting_in_pseudo_element(
            pe,
            parent,
            parent_cost,
            use_where,
            replaced,
            remaining,
            offset,
        )?),
        None => None,
    };
    Ok(CompoundSelector {
        element: comp.element.clone(),
        simples,
        pseudo_element,
    })
}

fn replace_nesting_in_pseudo_element(
    pe: &crate::selector::PseudoElement,
    parent: &SelectorList,
    parent_cost: usize,
    use_where: bool,
    replaced: &mut bool,
    remaining: &mut usize,
    offset: usize,
) -> Result<crate::selector::PseudoElement, ParseError> {
    use crate::selector::PseudoElement;
    match pe {
        PseudoElement::Slotted(inner) => Ok(PseudoElement::Slotted(Box::new(
            replace_nesting_in_compound(
                inner,
                parent,
                parent_cost,
                use_where,
                replaced,
                remaining,
                offset,
            )?,
        ))),
        PseudoElement::Chained(first, second) => Ok(PseudoElement::Chained(
            Box::new(replace_nesting_in_pseudo_element(
                first,
                parent,
                parent_cost,
                use_where,
                replaced,
                remaining,
                offset,
            )?),
            Box::new(replace_nesting_in_pseudo_element(
                second,
                parent,
                parent_cost,
                use_where,
                replaced,
                remaining,
                offset,
            )?),
        )),
        other => Ok(other.clone()),
    }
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

    fn compound_has_nested_pe_in_is(comp: &CompoundSelector) -> bool {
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
}
