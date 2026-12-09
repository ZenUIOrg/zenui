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

/// 按 CSS Nesting Level 1 把嵌套选择器相对父选择器展开：
/// - 若子选择器含 `&`，每处 `&` 替换为 `:is(<parent>)`（保留最大特异性）；
/// - 若子选择器不含 `&`，作为隐式后代选择器前置 `:is(<parent>) `。
pub(crate) fn desugar_nested_selector_list(
    parent: &SelectorList,
    nested: &SelectorList,
    offset: usize,
) -> Result<SelectorList, ParseError> {
    let parent_cost: usize = parent
        .selectors
        .iter()
        .map(count_complex_nodes)
        .fold(0usize, usize::saturating_add);
    let mut remaining = MAX_DESUGARED_SELECTOR_NODES;
    let mut selectors = Vec::with_capacity(nested.selectors.len());
    for sel in &nested.selectors {
        let mut replaced = false;
        let desugared = replace_nesting_in_complex(
            sel,
            parent,
            parent_cost,
            &mut replaced,
            &mut remaining,
            offset,
        )?;
        if replaced {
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
    replaced: &mut bool,
    remaining: &mut usize,
    offset: usize,
) -> Result<ComplexSelector, ParseError> {
    let head =
        replace_nesting_in_compound(&sel.head, parent, parent_cost, replaced, remaining, offset)?;
    let mut tail = Vec::with_capacity(sel.tail.len());
    for (comb, comp) in &sel.tail {
        tail.push((
            *comb,
            replace_nesting_in_compound(comp, parent, parent_cost, replaced, remaining, offset)?,
        ));
    }
    Ok(ComplexSelector { head, tail })
}

fn replace_nesting_in_compound(
    comp: &CompoundSelector,
    parent: &SelectorList,
    parent_cost: usize,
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
                SimpleSelector::PseudoClass(PseudoClass::Is(parent.selectors.clone()))
            }
            SimpleSelector::PseudoClass(PseudoClass::Is(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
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
