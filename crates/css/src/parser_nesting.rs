//! CSS Nesting Level 1 嵌套选择器展开与预算控制。

use crate::lexer::ParseError;
use crate::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, RelativeSelector, SelectorList,
    SimpleSelector,
};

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
                PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list),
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
/// - 若分支带前导组合符（`>` / `+` / `~`），先替换内部 `&`，再总是前置 `:is(<parent>) <comb>`；
/// - 否则若分支含 `&`，每处 `&` 替换为 `:is(<parent>)`（保留最大特异性）；
/// - 否则作为隐式后代选择器前置 `:is(<parent>) `。
pub(crate) fn desugar_nested_selector_list(
    parent: &SelectorList,
    nested: &[RelativeSelector],
    offset: usize,
) -> Result<SelectorList, ParseError> {
    let parent_cost: usize = parent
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
            parent,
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
                        parent.selectors.clone(),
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
                        parent.selectors.clone(),
                    ))],
                    pseudo_element: None,
                },
                tail,
            });
        }
    }
    Ok(SelectorList { selectors })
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
            other => other.clone(),
        };
        simples.push(next);
    }
    Ok(CompoundSelector {
        element: comp.element.clone(),
        simples,
        pseudo_element: comp.pseudo_element.clone(),
    })
}
